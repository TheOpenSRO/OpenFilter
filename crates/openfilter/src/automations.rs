//! Carries out automations (`openfilter_core::automation`): every event the
//! filter records is put to the rules, and what a rule that fires asks for
//! is done here, signed `automation: <name>`. Kicks, mutes and bans are the
//! filter's own; a notice, a message, silk and items go to the game server's
//! control API, each with a `request_id` made from the rule and the event, so
//! the server gives a grant once however often it is asked.
//!
//! The rules are kept in `automations.json` in the state directory. What
//! they are counting is not: a restart starts every count again.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use openfilter_core::accounts::account_key;
use openfilter_core::automation::{Automations, Do, Entry, Outcome, Rule, Subject, BY_PREFIX};
use openfilter_core::chat::MuteKind;
use openfilter_core::event::Event;
use openfilter_core::net::{any_contains, Cidr};
use openfilter_proxy::{Hub, Stamped};
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

use crate::alerts::KNOWN_EVENTS;
use crate::control::Control;

/// The file the rules are kept in, in the state directory.
pub const FILE: &str = "automations.json";

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The rules, their file, and what they act through.
pub struct Automator {
    rules: Mutex<Automations>,
    path: Option<PathBuf>,
    hub: Arc<Hub>,
    control: Option<Control>,
}

impl Automator {
    /// The rules kept at `path`, or none when there is no file yet. A file
    /// that cannot be read stops the filter rather than being replaced.
    pub fn load(
        path: Option<PathBuf>,
        hub: Arc<Hub>,
        control: Option<Control>,
    ) -> Result<Arc<Automator>, String> {
        let rules = match &path {
            Some(path) => openfilter_proxy::load_value::<Automations>(path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .unwrap_or_default(),
            None => Automations::default(),
        };
        Ok(Arc::new(Automator {
            rules: Mutex::new(rules),
            path,
            hub,
            control,
        }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Automations> {
        self.rules.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, rules: &Automations) {
        if let Some(path) = &self.path {
            if let Err(e) = openfilter_proxy::save_value(path, Some(rules)) {
                tracing::error!(error = %e, "the automations could not be written to disk; a restart will not keep them");
            }
        }
    }

    /// Every rule.
    pub fn list(&self) -> Vec<Entry> {
        self.lock().entries().to_vec()
    }

    /// Whether the game server's control API is there to send notices
    /// through.
    pub fn has_control(&self) -> bool {
        self.control.is_some()
    }

    fn check(&self, rule: &Rule) -> Result<(), String> {
        if let Some(action) = rule.then.iter().find(|d| d.needs_control()) {
            if self.control.is_none() {
                return Err(format!(
                    "{} goes through the game server's control API, which is not set up ([control])",
                    action.kind()
                ));
            }
        }
        Ok(())
    }

    fn changed(&self, by: &str, change: &'static str, entry: &Entry) {
        self.hub.emit(Event::AutomationChanged {
            by: by.to_string(),
            change,
            id: entry.id,
            name: entry.rule.name.clone(),
        });
    }

    /// Adds a rule for `by`.
    pub fn add(&self, rule: Rule, by: &str) -> Result<Entry, String> {
        self.check(&rule)?;
        let entry = {
            let mut rules = self.lock();
            let entry = rules.add(rule, by, &KNOWN_EVENTS, now_unix())?;
            self.save(&rules);
            entry
        };
        self.changed(by, "added", &entry);
        Ok(entry)
    }

    /// Puts `rule` in the place of rule `id`, for `by`. `Ok(None)` when
    /// there is no such rule.
    pub fn replace(&self, id: u64, rule: Rule, by: &str) -> Result<Option<Entry>, String> {
        self.check(&rule)?;
        let entry = {
            let mut rules = self.lock();
            let Some(entry) = rules.replace(id, rule, by, &KNOWN_EVENTS)? else {
                return Ok(None);
            };
            self.save(&rules);
            entry
        };
        self.changed(by, "changed", &entry);
        Ok(Some(entry))
    }

    /// Takes rule `id` out, for `by`.
    pub fn remove(&self, id: u64, by: &str) -> Option<Entry> {
        let entry = {
            let mut rules = self.lock();
            let entry = rules.remove(id)?;
            self.save(&rules);
            entry
        };
        self.changed(by, "removed", &entry);
        Some(entry)
    }

    /// Puts one event to the rules and does what they ask.
    pub async fn handle(&self, stamped: &Stamped) {
        let Ok(event) = serde_json::to_value(stamped) else {
            return;
        };
        let accounts = self.hub.accounts_config();
        let allow = self.hub.gate_config().allow;
        let staff = |s: &Subject| {
            s.account.as_deref().is_some_and(|a| {
                accounts
                    .maintenance_accounts
                    .iter()
                    .any(|m| account_key(m) == account_key(a))
            }) || s
                .ip
                .as_deref()
                .and_then(|ip| ip.parse::<IpAddr>().ok())
                .is_some_and(|ip| any_contains(&allow, ip))
        };
        let outcomes = {
            let mut rules = self.lock();
            let outcomes = rules.on_event(&event, &staff, stamped.unix);
            if !outcomes.is_empty() {
                self.save(&rules);
            }
            outcomes
        };
        for outcome in outcomes {
            self.carry_out(outcome, stamped.seq).await;
        }
    }

    async fn carry_out(&self, outcome: Outcome, seq: u64) {
        let (id, name, subject, count, actions) = match outcome {
            Outcome::Held { id, name } => {
                self.hub.emit(Event::Automation {
                    id,
                    name,
                    step: "held",
                    ip: None,
                    account: None,
                    character: None,
                    count: 0,
                    did: Vec::new(),
                    failed: vec![
                        "all automations together have fired as often as they may this minute"
                            .to_string(),
                    ],
                    text: None,
                });
                return;
            }
            Outcome::Fire {
                id,
                name,
                subject,
                count,
                actions,
            } => (id, name, subject, count, actions),
        };
        let by = format!("{BY_PREFIX}{name}");
        let (mut did, mut failed, mut text) = (Vec::new(), Vec::new(), None);
        for (n, action) in actions.into_iter().enumerate() {
            // The same rule, event and action ask the server once.
            let request_id = format!("of-auto-{id}-{seq}-{n}");
            match self.act(&action, &subject, &by, &request_id).await {
                Ok(done) if done.is_empty() => {}
                Ok(done) => did.push(done),
                Err(why) => failed.push(format!("{}: {why}", action.kind())),
            }
            if let Do::Alert { text: t } = action {
                text = Some(t);
            }
        }
        self.hub.emit(Event::Automation {
            id,
            name,
            step: "fired",
            ip: subject.ip,
            account: subject.account,
            character: subject.character,
            count,
            did,
            failed,
            text,
        });
    }

    async fn grant(&self, by: &str, what: &'static str, body: Value) -> Result<Value, String> {
        crate::control::request(
            &self.hub,
            self.control.as_ref(),
            by,
            what,
            "POST",
            what,
            Some(body),
        )
        .await
    }

    async fn act(
        &self,
        action: &Do,
        s: &Subject,
        by: &str,
        request_id: &str,
    ) -> Result<String, String> {
        let secs = |m: &Option<u64>| m.map(|m| m.saturating_mul(60));
        match action {
            Do::Message { text, shown } => {
                let (field, name) = match (&s.character, &s.account) {
                    (Some(c), _) => ("character", c),
                    (None, Some(a)) => ("account", a),
                    (None, None) => return Err("the event names no character or account".into()),
                };
                let mut body =
                    json!({ "text": text, "as": shown.as_str(), "request_id": request_id });
                body[field] = json!(name);
                self.grant(by, "message", body).await?;
                Ok(format!("sent {name} a message"))
            }
            Do::Silk {
                amount,
                balance,
                reason,
            } => {
                let (field, name) = match (&s.account, &s.character) {
                    (Some(a), _) => ("account", a),
                    (None, Some(c)) => ("character", c),
                    (None, None) => return Err("the event names no account or character".into()),
                };
                let mut body = json!({
                    "amount": amount,
                    "kind": balance.as_str(),
                    "reason": reason,
                    "request_id": request_id,
                });
                body[field] = json!(name);
                let answer = self.grant(by, "silk", body).await?;
                if answer["duplicate"] == true {
                    return Ok(format!("{name} already had this silk"));
                }
                let changed = answer["changed"].as_i64().unwrap_or(*amount);
                Ok(if changed < 0 {
                    format!("took {} {} from {name}", -changed, balance.as_str())
                } else {
                    format!("gave {name} {changed} {}", balance.as_str())
                })
            }
            Do::Item { item, count, plus } => {
                let character = s
                    .character
                    .as_deref()
                    .ok_or("the event names no character")?;
                let mut body = json!({
                    "character": character,
                    "item": item,
                    "count": count,
                    "request_id": request_id,
                });
                if *plus > 0 {
                    body["plus"] = json!(plus);
                }
                let answer = self.grant(by, "items", body).await?;
                if answer["duplicate"] == true {
                    return Ok(format!("{character} already had this item"));
                }
                Ok(format!("gave {character} {count} x {item}"))
            }
            // Its text is the event's own.
            Do::Alert { .. } => Ok(String::new()),
            Do::Notice { text } => {
                self.grant(by, "notice", json!({ "text": text })).await?;
                Ok("sent a notice".to_string())
            }
            Do::Kick => {
                if let Some(id) = s.session {
                    if self.hub.kick(id, by) {
                        return Ok(format!("kicked connection #{id}"));
                    }
                }
                let ended = match (&s.account, &s.character) {
                    (Some(account), _) => self.hub.kick_account(account, by),
                    (None, Some(character)) => self.hub.kick_character(character, by),
                    (None, None) => {
                        return Err("the event names no connection, account or character".into())
                    }
                };
                Ok(match ended {
                    0 => "nobody to kick: not connected".to_string(),
                    n => format!("kicked {n} connection{}", if n == 1 { "" } else { "s" }),
                })
            }
            Do::Mute { minutes, reason } => {
                let (kind, name) = match (&s.character, &s.account) {
                    (Some(c), _) => (MuteKind::Character, c),
                    (None, Some(a)) => (MuteKind::Account, a),
                    (None, None) => return Err("the event names no character or account".into()),
                };
                self.hub.mute(kind, name, reason, by, secs(minutes))?;
                Ok(format!("muted {name}"))
            }
            Do::BanAccount { minutes, reason } => {
                let account = s.account.as_deref().ok_or("the event names no account")?;
                self.hub.ban_account(account, reason, by, secs(minutes));
                Ok(format!("banned account {account}"))
            }
            Do::BanAddress { minutes, reason } => {
                let ip: IpAddr =
                    s.ip.as_deref()
                        .and_then(|ip| ip.parse().ok())
                        .ok_or("the event names no address")?;
                self.hub.ban(Cidr::host(ip), reason, by, secs(minutes));
                Ok(format!("banned {ip}"))
            }
        }
    }
}

/// Puts every event to the rules until `until` completes. Events missed
/// because the rules fell behind are skipped, and said so in the log.
pub async fn run(
    automator: Arc<Automator>,
    mut events: Receiver<Stamped>,
    until: impl std::future::Future<Output = ()>,
) {
    tokio::pin!(until);
    loop {
        tokio::select! {
            () = &mut until => return,
            got = events.recv() => match got {
                Ok(stamped) => automator.handle(&stamped).await,
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "automations fell behind; some events were not put to them");
                }
                Err(RecvError::Closed) => return,
            },
        }
    }
}

/// The rules as `GET /automations` answers them.
pub fn listed(automator: &Automator) -> Value {
    json!({ "control": automator.has_control(), "automations": automator.list() })
}
