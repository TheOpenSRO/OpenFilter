//! Shows the filter's windows inside the game (`openfilter_core::ingame`)
//! through the game server's UI hook (OpenSRO round 949, its
//! `docs/CONTROL_API.md`, "The UI hook"): keeps the filter's entries in the
//! game's menu, and answers a player's pick or press with a window.
//!
//! Nothing is sent to a client from here. The filter asks the game server,
//! over its control API, and the server draws; a server without the hook
//! answers 404 and nothing is shown.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use openfilter_core::event::Event;
use openfilter_core::ingame::{self, Ask, Coming, InGame, Show};
use openfilter_proxy::Stamped;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

use crate::chatgames;
use crate::control::{ui_id, wire_path, Control, ControlError};
use crate::rankings::Ranker;
use crate::schedule::Scheduler;

/// How often the menu the server has is compared with the one wanted, in
/// seconds. The server keeps its menu in memory, so one it lost in a restart
/// is back within this. DECIDED, not measured.
const MENU_EVERY: u64 = 60;

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The file the titles' bookkeeping is kept in, in the state directory.
pub const FILE: &str = "ingame.json";

/// What outlives a restart: the title each character had before it put one
/// of the filter's on, so that taking it off gives that one back.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
struct Kept {
    before: BTreeMap<String, u8>,
}

/// What the windows are built from, and what they are sent through.
pub struct Host {
    config: InGame,
    control: Control,
    ranker: Arc<Ranker>,
    scheduler: Arc<Scheduler>,
    games: Arc<chatgames::Host>,
    kept: Mutex<Kept>,
    path: Option<PathBuf>,
}

impl Host {
    /// A host for `config`, acting through `control`, with its bookkeeping
    /// at `path`. A file that cannot be read stops the filter rather than
    /// being replaced.
    pub fn load(
        path: Option<PathBuf>,
        config: InGame,
        control: Control,
        ranker: Arc<Ranker>,
        scheduler: Arc<Scheduler>,
        games: Arc<chatgames::Host>,
    ) -> Result<Arc<Host>, String> {
        let kept = match &path {
            Some(path) => openfilter_proxy::load_value::<Kept>(path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .unwrap_or_default(),
            None => Kept::default(),
        };
        Ok(Arc::new(Host {
            config,
            control,
            ranker,
            scheduler,
            games,
            kept: Mutex::new(kept),
            path,
        }))
    }

    /// Changes the bookkeeping and writes it.
    fn keep<R>(&self, change: impl FnOnce(&mut Kept) -> R) -> R {
        let mut kept = self.kept.lock().unwrap_or_else(|e| e.into_inner());
        let out = change(&mut kept);
        if let Some(path) = &self.path {
            if let Err(e) = openfilter_proxy::save_value(path, Some(&*kept)) {
                tracing::warn!(error = %e, "the titles' bookkeeping could not be written to disk");
            }
        }
        out
    }

    /// What is planned or running: the schedule's plans and the chat game
    /// being played.
    fn coming(&self) -> Vec<Coming> {
        let mut coming: Vec<Coming> = self
            .scheduler
            .list()
            .iter()
            .filter_map(|e| {
                let at_unix = e.running.as_ref().map(|r| r.started_unix).or(e.next_unix)?;
                Some(Coming {
                    name: e.plan.name.clone(),
                    at_unix,
                    running: e.running.is_some(),
                    ends_unix: e.running.as_ref().map(|r| r.ends_unix),
                })
            })
            .collect();
        if let Some(name) = self.games.live_name() {
            coming.push(Coming {
                name: format!("{name} (a chat game)"),
                at_unix: 0,
                running: true,
                ends_unix: None,
            });
        }
        coming
    }

    fn window(&self, show: Show, character: &str, account: Option<&str>, note: &str) -> Value {
        match show {
            Show::Status => {
                let coming = self.coming();
                self.ranker
                    .read(|r| ingame::status_window(&r.uniques(), &coming, now_unix()))
            }
            Show::History(page) => self
                .ranker
                .read(|r| ingame::history_window(r, now_unix(), page)),
            Show::Events => {
                let starts = self
                    .scheduler
                    .list()
                    .into_iter()
                    .filter_map(|e| {
                        if let openfilter_core::schedule::Action::ChatGame { game } = e.plan.action
                        {
                            Some((e.next_unix?, game))
                        } else {
                            None
                        }
                    })
                    .collect::<Vec<_>>();
                self.games.register_window(&starts, account, note)
            }
            Show::Rankings => self.ranker.read(|r| ingame::rankings_window(r, character)),
            Show::Titles => self
                .ranker
                .read(|r| self.config.titles_window(r, character, note)),
            Show::Rename => self.config.rename_window(note),
        }
    }

    /// One request to the control API: its JSON answer, or why it was not
    /// taken, in the server's words where it gave any.
    async fn ask(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let body = body.map(Value::to_string);
        match self
            .control
            .call(method, path, body.as_ref().map(String::as_bytes))
            .await
        {
            Ok(answer) if (200..300).contains(&answer.status) => {
                Ok(serde_json::from_slice(&answer.body).unwrap_or(Value::Null))
            }
            Ok(answer) => Err(crate::api::control_message(&answer.body)
                .unwrap_or_else(|| format!("the game server answered {}", answer.status))),
            Err(e) => Err(trouble(&e)),
        }
    }

    /// Puts the title at `row` on `character`; what to tell the player.
    async fn wear(&self, character: &str, row: usize) -> String {
        let Some(title) = self.config.titles.get(row) else {
            return String::new();
        };
        if !self.ranker.read(|r| self.config.earned(row, r, character)) {
            return format!("You have not earned {} yet.", title.text);
        }
        let path = wire_path(&format!("characters/{character}"));
        let before = match self.ask("GET", &path, None).await {
            Ok(c) => match c["hwan_level"].as_u64() {
                Some(level) => level,
                None => return "This server keeps no titles.".to_string(),
            },
            Err(why) => return format!("The title could not be put on: {why}"),
        };
        match self
            .ask("PATCH", &path, Some(&json!({ "custom_title": title.text })))
            .await
        {
            Ok(_) => {
                // The game's own title, to give back when this one comes
                // off; a custom one that was there is not kept.
                if let Ok(level) = u8::try_from(before) {
                    if level != 255 {
                        self.keep(|k| k.before.insert(character.to_string(), level));
                    }
                }
                format!("You now wear {}.", title.text)
            }
            Err(why) => format!("The title could not be put on: {why}"),
        }
    }

    /// Takes one of the filter's titles off `character`, and gives back the
    /// title it had before; what to tell the player.
    async fn take_off(&self, character: &str) -> String {
        let path = wire_path(&format!("characters/{character}"));
        let wears = match self.ask("GET", &path, None).await {
            Ok(c) => {
                c["hwan_level"] == 255
                    && c["custom_title"]
                        .as_str()
                        .is_some_and(|t| self.config.is_title(t))
            }
            Err(why) => return format!("The title could not be taken off: {why}"),
        };
        if !wears {
            return "You are not wearing one of these titles.".to_string();
        }
        let back = self
            .kept
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .before
            .get(character)
            .copied()
            .unwrap_or(0);
        match self
            .ask(
                "PATCH",
                &path,
                Some(&json!({ "hwan_level": { "set": back } })),
            )
            .await
        {
            Ok(_) => {
                self.keep(|k| k.before.remove(character));
                "Your title is off.".to_string()
            }
            Err(why) => format!("The title could not be taken off: {why}"),
        }
    }

    /// Changes `character`'s name to `name` for the price: the price is
    /// taken first and given back when the name is not changed. `None` when
    /// it is done (the game server then disconnects the player); otherwise
    /// what to tell the player.
    async fn rename(&self, character: &str, name: &str) -> Option<String> {
        let price = i64::from(self.config.rename.price);
        let kind = self.config.rename.balance.as_str();
        if !(2..=12).contains(&name.len()) || name.chars().any(|c| c.is_whitespace() || c == '/') {
            return Some("A name is 2 to 12 letters and digits, without spaces.".to_string());
        }
        if name.eq_ignore_ascii_case(character) {
            return Some("That is your name already.".to_string());
        }
        // One id for the same wish in the same minute, so a second press
        // takes nothing more.
        let id = format!("of-rename-{character}-{name}-{}", now_unix() / 60);
        let take = json!({ "character": character, "amount": -price, "kind": kind,
            "reason": format!("name change to {name}"), "request_id": format!("{id}-pay") });
        let moved = match self.ask("POST", "silk", Some(&take)).await {
            Ok(answer) => answer["changed"].as_i64().unwrap_or(0).abs(),
            Err(why) => return Some(format!("The price could not be taken: {why}")),
        };
        let give_back = |amount: i64, tag: &'static str| {
            json!({ "character": character, "amount": amount, "kind": kind,
                "reason": format!("name change to {name} not made"),
                "request_id": format!("{id}-{tag}") })
        };
        if moved < price {
            if moved > 0 {
                if let Err(why) = self
                    .ask("POST", "silk", Some(&give_back(moved, "short")))
                    .await
                {
                    tracing::error!(character, amount = moved, why = %why, "silk taken for a name change could not be given back");
                }
            }
            return Some("You do not have enough for a new name.".to_string());
        }
        let path = wire_path(&format!("characters/{character}"));
        let change = json!({ "name": name, "request_id": format!("{id}-name") });
        match self.ask("PATCH", &path, Some(&change)).await {
            Ok(_) => {
                self.keep(|k| {
                    if let Some(level) = k.before.remove(character) {
                        k.before.insert(name.to_string(), level);
                    }
                });
                None
            }
            Err(why) => {
                match self
                    .ask("POST", "silk", Some(&give_back(price, "back")))
                    .await
                {
                    Ok(_) => Some(format!("{why} Nothing was taken.")),
                    Err(back) => {
                        tracing::error!(character, amount = price, why = %back, "silk taken for a name change could not be given back");
                        Some(format!(
                            "{why} The price could not be given back: tell the staff."
                        ))
                    }
                }
            }
        }
    }

    /// Dresses `character` through the game server and tells the player.
    /// With `upgrade`, after a teleport, only gear the button gave is
    /// changed, and nothing is said when there is nothing better.
    async fn auto_equip(&self, character: &str, upgrade: bool) {
        let gear = &self.config.auto_equip;
        let path = wire_path(&format!("characters/{character}/autoequip"));
        let body = gear.request(upgrade).to_string();
        let answer = match self
            .control
            .call("POST", &path, Some(body.as_bytes()))
            .await
        {
            Ok(answer) => answer,
            Err(e) => {
                tracing::warn!(error = %trouble(&e), "auto-equip could not be asked for");
                return;
            }
        };
        let said: Value = serde_json::from_slice(&answer.body).unwrap_or(Value::Null);
        let text = if (200..300).contains(&answer.status) {
            gear.done(upgrade, &said)
        } else {
            let code = said["error"]["code"].as_str().unwrap_or_default();
            if answer.status != 409 {
                tracing::warn!(
                    status = answer.status,
                    code,
                    why = crate::api::control_message(&answer.body).unwrap_or_default(),
                    "the game server did not auto-equip"
                );
            }
            // A teleport is not a wish: only a press is answered with why.
            (!upgrade).then(|| gear.refused(code))
        };
        let Some(text) = text else { return };
        let line = json!({ "character": character, "text": text, "as": "system" });
        if let Err(why) = self.ask("POST", "message", Some(&line)).await {
            tracing::debug!(why = %why, "a player could not be told about auto-equip");
        }
    }

    /// Answers a player's pick or press, when it asks something of one of
    /// the filter's windows.
    pub async fn handle(&self, event: &Event) {
        let Event::Ui {
            kind,
            character,
            account,
            entry,
            window,
            button,
            inputs,
            picks,
            ..
        } = event
        else {
            return;
        };
        let asked = match kind.as_str() {
            "ui_menu" => entry.as_deref().and_then(|e| self.config.asked(e)),
            // Only gear the button gave is looked at, so a player who never
            // pressed it keeps what it wears.
            "teleported" => {
                let gear = &self.config.auto_equip;
                if self.config.enabled
                    && gear.enabled
                    && gear.on_teleport
                    && !character.contains('/')
                {
                    self.auto_equip(character, true).await;
                }
                return;
            }
            "ui_action" => match (window, button) {
                (Some(window), Some(button)) => self.config.pressed(window, button, inputs, picks),
                _ => None,
            },
            _ => None,
        };
        let Some(asked) = asked else { return };
        // A name that could not be one segment of a path is nobody's.
        if character.contains('/') {
            return;
        }
        let (show, note) = match asked {
            Ask::AutoEquip => return self.auto_equip(character, false).await,
            Ask::Show(show) => (show, String::new()),
            Ask::Enter(run) => (
                Show::Events,
                self.games
                    .enter(run, character, account.as_deref())
                    .to_owned(),
            ),
            Ask::Wear(row) => (Show::Titles, self.wear(character, row).await),
            Ask::TakeOff => (Show::Titles, self.take_off(character).await),
            Ask::Rename(name) => match self.rename(character, &name).await {
                Some(note) => (Show::Rename, note),
                // Done: the player is being disconnected.
                None => return,
            },
        };
        if !ui_id(show.window()) {
            return;
        }
        let document = self
            .window(show, character, account.as_deref(), &note)
            .to_string();
        let path = wire_path(&format!("players/{character}/ui/windows/{}", show.window()));
        match self
            .control
            .call("PUT", &path, Some(document.as_bytes()))
            .await
        {
            Ok(answer) if (200..300).contains(&answer.status) => {}
            // The player left, or its client cannot show windows: nothing
            // to tell anyone.
            Ok(answer) if answer.status == 409 => {}
            Ok(answer) => {
                tracing::warn!(
                    status = answer.status,
                    window = show.window(),
                    why = crate::api::control_message(&answer.body).unwrap_or_default(),
                    "the game server did not take a window"
                );
            }
            Err(e) => tracing::warn!(error = ?trouble(&e), "a window could not be sent"),
        }
    }
    /// Puts the filter's entries in the game's menu when the server's menu
    /// is not already that. `Err` says why it could not, for the log.
    pub async fn keep_menu(&self) -> Result<(), String> {
        let answer = self
            .control
            .call("GET", "ui/menu", None)
            .await
            .map_err(|e| trouble(&e))?;
        // A server before round 949 has no such route: nothing to keep.
        if answer.status == 404 {
            return Ok(());
        }
        if answer.status != 200 {
            return Err(format!("the game server answered {}", answer.status));
        }
        let has: Value = serde_json::from_slice(&answer.body)
            .map_err(|_| "the menu's answer is not JSON".to_string())?;
        let visibility = has["auto_equip_visibility"] == true;
        let has = has["entries"].as_array().cloned().unwrap_or_default();
        let Some(want) = self.config.menu_for_server(&has, visibility) else {
            return Ok(());
        };
        let body = json!({ "entries": want }).to_string();
        let answer = self
            .control
            .call("PUT", "ui/menu", Some(body.as_bytes()))
            .await
            .map_err(|e| trouble(&e))?;
        if (200..300).contains(&answer.status) {
            Ok(())
        } else {
            Err(crate::api::control_message(&answer.body)
                .unwrap_or_else(|| format!("the game server answered {}", answer.status)))
        }
    }
}

fn trouble(e: &ControlError) -> String {
    match e {
        ControlError::Token(_) => "the control token could not be read".to_string(),
        ControlError::Unreachable(why) | ControlError::Answer(why) => why.clone(),
    }
}

/// Keeps the menu and answers the players until `until` completes. With
/// `[ingame]` off it only takes the filter's own entries out of a menu that
/// still has them, once, and ends.
pub async fn run(
    host: Arc<Host>,
    mut events: Receiver<Stamped>,
    until: impl std::future::Future<Output = ()>,
) {
    if !host.config.enabled {
        let _ = host.keep_menu().await;
        return;
    }
    tokio::pin!(until);
    let mut every = tokio::time::interval(std::time::Duration::from_secs(MENU_EVERY));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // The last trouble said, so the log says it once.
    let mut said = String::new();
    loop {
        tokio::select! {
            () = &mut until => break,
            _ = every.tick() => match host.keep_menu().await {
                Ok(()) => said.clear(),
                Err(why) if why != said => {
                    tracing::warn!(why = %why, "the game's menu could not be kept");
                    said = why;
                }
                Err(_) => {}
            },
            got = events.recv() => match got {
                Ok(stamped) => host.handle(&stamped.event).await,
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "the in-game windows fell behind; some presses were not answered");
                }
                Err(RecvError::Closed) => break,
            },
        }
    }
}
