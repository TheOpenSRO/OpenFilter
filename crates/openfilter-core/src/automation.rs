//! Automations: when something happens, do something. A rule names a kind
//! of event (with fields it must have), how many of them it takes within a
//! while and for whom they are counted, and what to do then: a notice, a
//! kick, a mute, a ban, an alert.
//!
//! This module decides when a rule fires and renders its texts; the program
//! carries the actions out. No I/O and no clock: the time is passed in.
//!
//! Three brakes keep a rule from running away:
//! - what an automation did never sets one off (no loops);
//! - after a rule fires for someone, it waits `cooldown_secs` before it
//!   fires for them again;
//! - all rules together fire at most [`FIRINGS_PER_MINUTE`] times a minute.

use std::collections::{BTreeMap, HashMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most rules.
pub const MAX_RULES: usize = 100;
/// The longest name, in characters.
pub const NAME_MAX: usize = 64;
/// The most fields one rule may match on.
pub const MATCH_MAX: usize = 8;
/// The most values one field may be matched against.
pub const VALUES_MAX: usize = 32;
/// The longest text matched against, or put in an action, in bytes.
pub const TEXT_MAX_BYTES: usize = 512;
/// The most actions one rule takes.
pub const ACTIONS_MAX: usize = 5;
/// The most events a count may need.
pub const COUNT_MAX: u32 = 1000;
/// The longest window a count may look back over, and the longest cooldown.
pub const WINDOW_MAX_SECS: u64 = 86_400;
/// The longest a mute or a ban may be given for, in minutes: a year.
pub const MINUTES_MAX: u64 = 525_600;
/// How many times all rules together may fire in a minute (DECIDED, not
/// measured: enough for a flood of refused logins to be met, few enough
/// that a rule written wrong cannot ban the server empty).
pub const FIRINGS_PER_MINUTE: usize = 30;
/// The most people one rule keeps a count or a cooldown for at a time;
/// past it, new ones are not counted until old ones run out.
pub const TRACKED_MAX: usize = 10_000;
/// How the actions of an automation are signed: `automation: <name>`.
pub const BY_PREFIX: &str = "automation: ";
/// The most silk one action gives or takes: OpenSRO's own bound
/// (`POST /v1/silk`, docs/CONTROL_API.md "Grants (round 921)").
pub const SILK_MAX: i64 = 1_000_000;
/// The most items one action gives. The game server holds a grant to the
/// item's stack size; this is only a bound on what is kept.
pub const ITEM_COUNT_MAX: u32 = 10_000;
/// The highest plus an item may be given with: OpenSRO's `max_plus` range.
pub const PLUS_MAX: u8 = 250;

/// How a message is shown to its player (OpenSRO's `as`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Shown {
    /// A "(Notice):" line and the notice banner, to that player alone.
    #[default]
    System,
    /// A whisper from the server's name.
    Whisper,
    /// OpenSRO's big notice across the screen.
    Banner,
}

impl Shown {
    /// The name the game server's API gives it.
    pub fn as_str(self) -> &'static str {
        match self {
            Shown::System => "system",
            Shown::Whisper => "whisper",
            Shown::Banner => "banner",
        }
    }
}

/// Which of an account's balances silk goes to (OpenSRO's silk `kind`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Balance {
    /// The account's own silk.
    #[default]
    Silk,
    /// Gift silk.
    Gift,
    /// The Item Mall's silk points.
    Point,
}

impl Balance {
    /// The name the game server's API gives it.
    pub fn as_str(self) -> &'static str {
        match self {
            Balance::Silk => "silk",
            Balance::Gift => "gift",
            Balance::Point => "point",
        }
    }
}

fn one() -> u32 {
    1
}

/// Whom a count is kept for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Per {
    /// The event's address.
    Address,
    /// The event's account.
    Account,
    /// The event's character.
    Character,
    /// One count for every event.
    Everyone,
}

/// How many events it takes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Count {
    /// This many (1 to [`COUNT_MAX`]: 1 is every one, its cooldown kept
    /// for each address, account or character apart)...
    pub at_least: u32,
    /// ...within this many seconds...
    pub within_secs: u64,
    /// ...for the same address, account, character, or anyone.
    pub per: Per,
}

/// What sets a rule off.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct When {
    /// The kind of event, by its name in the event list (`chat_refused`,
    /// `login_failed`, `server`, ...).
    pub event: String,
    /// Fields the event must have, by name (`reason`, or `ban.reason` for
    /// a field inside another): a value, or a list of which any will do.
    /// Text is compared without regard to case.
    #[serde(default, rename = "match")]
    pub matches: BTreeMap<String, Value>,
    /// How many it takes; left out, every one.
    pub count: Option<Count>,
}

/// One thing to do.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Do {
    /// A notice to everyone in the game, through the game server.
    Notice {
        /// The text.
        text: String,
    },
    /// End the event's connection, or else every connection of its account
    /// or its character.
    Kick,
    /// Mute the event's character, or else its account.
    Mute {
        /// For how long; left out, until lifted.
        minutes: Option<u64>,
        /// Why, for the operators.
        reason: String,
    },
    /// Ban the event's account.
    BanAccount {
        /// For how long; left out, until lifted.
        minutes: Option<u64>,
        /// Why: shown to the player at login.
        reason: String,
    },
    /// Ban the event's address.
    BanAddress {
        /// For how long; left out, until lifted.
        minutes: Option<u64>,
        /// Why, for the operators.
        reason: String,
    },
    /// A line for the operators: in the event list, and posted by any
    /// `[[alert]]` that is sent `automation` events.
    Alert {
        /// The text.
        text: String,
    },
    /// A line to the event's character (or a character of its account) in
    /// the game, through the game server.
    Message {
        /// The text.
        text: String,
        /// How it is shown.
        #[serde(default, rename = "as")]
        shown: Shown,
    },
    /// Give (or, below 0, take) silk to the event's account, through the
    /// game server. It need not be online.
    Silk {
        /// How much: not 0, at most [`SILK_MAX`] either way.
        amount: i64,
        /// Which balance.
        #[serde(default)]
        balance: Balance,
        /// Why, for the server's audit line and event.
        #[serde(default)]
        reason: String,
    },
    /// Put an item in the event's character's bag, through the game
    /// server. The character must be in the world, with room.
    Item {
        /// The item: its id in the item table, or its code name.
        item: String,
        /// How many (the server holds it to the stack size).
        #[serde(default = "one")]
        count: u32,
        /// Its plus, on equipment.
        #[serde(default)]
        plus: u8,
    },
}

impl Do {
    /// Its kind, as written.
    pub fn kind(&self) -> &'static str {
        match self {
            Do::Notice { .. } => "notice",
            Do::Kick => "kick",
            Do::Mute { .. } => "mute",
            Do::BanAccount { .. } => "ban_account",
            Do::BanAddress { .. } => "ban_address",
            Do::Alert { .. } => "alert",
            Do::Message { .. } => "message",
            Do::Silk { .. } => "silk",
            Do::Item { .. } => "item",
        }
    }

    /// Whether it goes through the game server's control API.
    pub fn needs_control(&self) -> bool {
        matches!(
            self,
            Do::Notice { .. } | Do::Message { .. } | Do::Silk { .. } | Do::Item { .. }
        )
    }

    fn texts(&self) -> Vec<(&'static str, &str)> {
        match self {
            Do::Notice { text } | Do::Alert { text } | Do::Message { text, .. } => {
                vec![("text", text)]
            }
            Do::Mute { reason, .. }
            | Do::BanAccount { reason, .. }
            | Do::BanAddress { reason, .. }
            | Do::Silk { reason, .. } => vec![("reason", reason)],
            Do::Kick | Do::Item { .. } => vec![],
        }
    }

    fn minutes(&self) -> Option<u64> {
        match self {
            Do::Mute { minutes, .. }
            | Do::BanAccount { minutes, .. }
            | Do::BanAddress { minutes, .. } => *minutes,
            _ => None,
        }
    }

    fn render(&self, event: &Value, count: u32) -> Do {
        let r = |text: &str| render(text, event, count);
        match self {
            Do::Notice { text } => Do::Notice { text: r(text) },
            Do::Alert { text } => Do::Alert { text: r(text) },
            Do::Kick => Do::Kick,
            Do::Mute { minutes, reason } => Do::Mute {
                minutes: *minutes,
                reason: r(reason),
            },
            Do::BanAccount { minutes, reason } => Do::BanAccount {
                minutes: *minutes,
                reason: r(reason),
            },
            Do::BanAddress { minutes, reason } => Do::BanAddress {
                minutes: *minutes,
                reason: r(reason),
            },
            Do::Message { text, shown } => Do::Message {
                text: r(text),
                shown: *shown,
            },
            Do::Silk {
                amount,
                balance,
                reason,
            } => Do::Silk {
                amount: *amount,
                balance: *balance,
                reason: r(reason),
            },
            Do::Item { .. } => self.clone(),
        }
    }
}

fn default_cooldown() -> u64 {
    300
}

fn yes() -> bool {
    true
}

/// One automation.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    /// What the operators call it; actions are signed `automation: <name>`.
    pub name: String,
    /// Whether it is in force.
    #[serde(default = "yes")]
    pub enabled: bool,
    /// What sets it off.
    pub when: When,
    /// What it does, in order.
    pub then: Vec<Do>,
    /// After it fires for someone, how long before it may again for them.
    #[serde(default = "default_cooldown")]
    pub cooldown_secs: u64,
    /// Leave staff alone: the maintenance accounts and the addresses the
    /// gate allows.
    #[serde(default = "yes")]
    pub spare_staff: bool,
}

fn one_line(what: &str, text: &str) -> Result<(), String> {
    if text.len() > TEXT_MAX_BYTES {
        return Err(format!("{what}: at most {TEXT_MAX_BYTES} bytes"));
    }
    if text.chars().any(char::is_control) {
        return Err(format!("{what}: one line, without control characters"));
    }
    Ok(())
}

fn field_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'.')
        && !name.split('.').any(str::is_empty)
}

fn scalar(value: &Value) -> Result<(), String> {
    match value {
        Value::String(s) => one_line("match", s),
        Value::Number(_) | Value::Bool(_) => Ok(()),
        _ => Err("match: a value is text, a number, true or false".to_string()),
    }
}

impl Rule {
    /// Whether it can be kept. `known` are the kinds of event there are.
    pub fn validate(&self, known: &[&str]) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > NAME_MAX || name != self.name {
            return Err(format!(
                "name: 1 to {NAME_MAX} characters, without spaces around"
            ));
        }
        one_line("name", &self.name)?;
        if self.when.event == "automation" {
            return Err("when: what automations do does not set one off".to_string());
        }
        if !known.contains(&self.when.event.as_str()) {
            return Err(format!(
                "when: {:?} is not a kind of event the filter has",
                self.when.event
            ));
        }
        if self.when.matches.len() > MATCH_MAX {
            return Err(format!("match: at most {MATCH_MAX} fields"));
        }
        for (field, value) in &self.when.matches {
            if !field_name(field) || field == "type" {
                return Err(format!("match: {field:?} is not a field's name"));
            }
            match value {
                Value::Array(list) => {
                    if list.is_empty() || list.len() > VALUES_MAX {
                        return Err(format!("match: {field}: 1 to {VALUES_MAX} values"));
                    }
                    list.iter().try_for_each(scalar)?;
                }
                other => scalar(other)?,
            }
        }
        if let Some(count) = &self.when.count {
            if !(1..=COUNT_MAX).contains(&count.at_least) {
                return Err(format!("count: at_least 1 to {COUNT_MAX}"));
            }
            if count.within_secs == 0 || count.within_secs > WINDOW_MAX_SECS {
                return Err(format!("count: within_secs 1 to {WINDOW_MAX_SECS}"));
            }
        }
        if self.then.is_empty() || self.then.len() > ACTIONS_MAX {
            return Err(format!("then: 1 to {ACTIONS_MAX} actions"));
        }
        for action in &self.then {
            for (what, text) in action.texts() {
                one_line(what, text)?;
                if text.trim().is_empty()
                    && matches!(
                        action,
                        Do::Notice { .. } | Do::Alert { .. } | Do::Message { .. }
                    )
                {
                    return Err(format!("{}: the text is empty", action.kind()));
                }
            }
            match action {
                Do::Silk { amount, .. } if *amount == 0 || amount.abs() > SILK_MAX => {
                    return Err(format!(
                        "silk: amount not 0, from -{SILK_MAX} to {SILK_MAX}"
                    ));
                }
                Do::Item { item, count, plus } => {
                    let named = !item.is_empty()
                        && item.len() <= 64
                        && item.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
                    if !named {
                        return Err("item: an item's id or code name".to_string());
                    }
                    if *count == 0 || *count > ITEM_COUNT_MAX {
                        return Err(format!("item: count 1 to {ITEM_COUNT_MAX}"));
                    }
                    if *plus > PLUS_MAX {
                        return Err(format!("item: plus 0 to {PLUS_MAX}"));
                    }
                }
                _ => {}
            }
            if action.minutes().is_some_and(|m| m == 0 || m > MINUTES_MAX) {
                return Err(format!(
                    "{}: minutes 1 to {MINUTES_MAX}, or left out for until lifted",
                    action.kind()
                ));
            }
        }
        if self.cooldown_secs > WINDOW_MAX_SECS {
            return Err(format!("cooldown_secs: at most {WINDOW_MAX_SECS}"));
        }
        Ok(())
    }

    /// The field a count or cooldown is kept by.
    fn per(&self) -> Per {
        self.when.count.as_ref().map_or(Per::Everyone, |c| c.per)
    }
}

/// A rule as kept, with its number and what it has done.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Its number.
    pub id: u64,
    /// The rule.
    pub rule: Rule,
    /// Who made it, or last changed it.
    pub by: String,
    /// When it was made.
    pub created_unix: u64,
    /// How many times it has fired.
    #[serde(default)]
    pub fired: u64,
    /// When it last fired.
    #[serde(default)]
    pub last_fired_unix: Option<u64>,
}

/// Whom an event is about, as far as it says.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Subject {
    /// The connection.
    pub session: Option<u64>,
    /// The address.
    pub ip: Option<String>,
    /// The account.
    pub account: Option<String>,
    /// The character.
    pub character: Option<String>,
}

impl Subject {
    /// Reads it from an event as the event list writes it.
    pub fn of(event: &Value) -> Subject {
        let text = |v: &Value| {
            v.as_str()
                .filter(|s| !s.is_empty() && *s != "-")
                .map(str::to_string)
        };
        // A game event names its player as the killer or the seller.
        let actor =
            |field: &str| text(&event["killer"][field]).or_else(|| text(&event["seller"][field]));
        Subject {
            session: event["session"].as_u64(),
            ip: text(&event["ip"]),
            account: text(&event["username"])
                .or_else(|| text(&event["account"]))
                .or_else(|| actor("account")),
            character: text(&event["character"]).or_else(|| actor("character")),
        }
    }

    fn key(&self, per: Per) -> Option<String> {
        match per {
            Per::Address => self.ip.clone(),
            Per::Account => self.account.as_deref().map(str::to_lowercase),
            Per::Character => self.character.as_deref().map(str::to_lowercase),
            Per::Everyone => Some(String::new()),
        }
    }
}

/// What the program is to do for a rule that fired.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    /// Carry out `actions` (their texts filled in) on `subject`.
    Fire {
        /// The rule's number.
        id: u64,
        /// Its name.
        name: String,
        /// Whom the event was about.
        subject: Subject,
        /// How many events it took.
        count: u32,
        /// What to do.
        actions: Vec<Do>,
    },
    /// The rule would have fired, but all rules have fired as often as
    /// they may this minute. Said once a minute at most.
    Held {
        /// The rule's number.
        id: u64,
        /// Its name.
        name: String,
    },
}

#[derive(Debug, Default)]
struct Track {
    counts: HashMap<String, VecDeque<u64>>,
    cooling: HashMap<String, u64>,
}

/// Every automation, and what they are counting.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Automations {
    entries: Vec<Entry>,
    last_id: u64,
    #[serde(skip)]
    tracks: HashMap<u64, Track>,
    #[serde(skip)]
    fired: VecDeque<u64>,
    #[serde(skip)]
    held_said: Option<u64>,
}

/// `{field}` in `text` becomes the event's field of that name (`{count}`
/// the number of events it took); a field the event does not have becomes
/// nothing. The result is held to one line of [`TEXT_MAX_BYTES`].
pub fn render(text: &str, event: &Value, count: u32) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        match after.find('}') {
            Some(close) if field_name(&after[..close]) || &after[..close] == "count" => {
                let field = &after[..close];
                if field == "count" {
                    out.push_str(&count.to_string());
                } else {
                    match lookup(event, field) {
                        Some(Value::String(s)) => out.push_str(s),
                        Some(v @ (Value::Number(_) | Value::Bool(_))) => {
                            out.push_str(&v.to_string())
                        }
                        _ => {}
                    }
                }
                rest = &after[close + 1..];
            }
            _ => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    let mut line: String = out.chars().filter(|c| !c.is_control()).collect();
    while line.len() > TEXT_MAX_BYTES {
        line.pop();
    }
    line
}

fn lookup<'a>(event: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(event, |v, part| v.get(part))
}

fn same(have: &Value, want: &Value) -> bool {
    match (have, want) {
        (Value::String(a), Value::String(b)) => a.eq_ignore_ascii_case(b),
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Bool(a), Value::Bool(b)) => a == b,
        _ => false,
    }
}

/// Whether an automation did what `event` records: such an event never sets
/// one off.
pub fn by_automation(event: &Value) -> bool {
    event["type"] == "automation"
        || [&event["by"], &event["ban"]["by"], &event["mute"]["by"]]
            .iter()
            .any(|by| by.as_str().is_some_and(|b| b.starts_with(BY_PREFIX)))
}

impl Automations {
    /// Every rule, in the order made.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Adds `rule`, made by `by`. `known` are the kinds of event there are.
    pub fn add(&mut self, rule: Rule, by: &str, known: &[&str], now: u64) -> Result<Entry, String> {
        rule.validate(known)?;
        if self.entries.len() >= MAX_RULES {
            return Err(format!("at most {MAX_RULES} automations"));
        }
        if self.entries.iter().any(|e| e.rule.name == rule.name) {
            return Err(format!(
                "there is already an automation named {:?}",
                rule.name
            ));
        }
        self.last_id += 1;
        let entry = Entry {
            id: self.last_id,
            rule,
            by: by.to_string(),
            created_unix: now,
            fired: 0,
            last_fired_unix: None,
        };
        self.entries.push(entry.clone());
        Ok(entry)
    }

    /// Puts `rule` in the place of automation `id`; what it was counting
    /// starts again. `Ok(None)` when there is no such automation.
    pub fn replace(
        &mut self,
        id: u64,
        rule: Rule,
        by: &str,
        known: &[&str],
    ) -> Result<Option<Entry>, String> {
        if !self.entries.iter().any(|e| e.id == id) {
            return Ok(None);
        }
        rule.validate(known)?;
        if self
            .entries
            .iter()
            .any(|e| e.id != id && e.rule.name == rule.name)
        {
            return Err(format!(
                "there is already an automation named {:?}",
                rule.name
            ));
        }
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) else {
            return Ok(None);
        };
        entry.rule = rule;
        entry.by = by.to_string();
        self.tracks.remove(&id);
        Ok(Some(entry.clone()))
    }

    /// Takes automation `id` out.
    pub fn remove(&mut self, id: u64) -> Option<Entry> {
        let i = self.entries.iter().position(|e| e.id == id)?;
        self.tracks.remove(&id);
        Some(self.entries.remove(i))
    }

    /// What `event` (as the event list writes it) sets off at `now`.
    /// `staff` says whether whom it is about is to be spared.
    pub fn on_event(
        &mut self,
        event: &Value,
        staff: &dyn Fn(&Subject) -> bool,
        now: u64,
    ) -> Vec<Outcome> {
        if by_automation(event) {
            return Vec::new();
        }
        let Some(kind) = event["type"].as_str() else {
            return Vec::new();
        };
        let subject = Subject::of(event);
        // `{character}`, `{account}` and `{username}` in a text are whom the
        // event is about, also where it names them otherwise (a killer).
        let mut filled = event.clone();
        if let Value::Object(map) = &mut filled {
            for (field, value) in [
                ("character", &subject.character),
                ("account", &subject.account),
                ("username", &subject.account),
            ] {
                if let (None, Some(value)) = (map.get(field), value) {
                    map.insert(field.to_string(), Value::String(value.clone()));
                }
            }
        }
        let mut out = Vec::new();
        for entry in &mut self.entries {
            let rule = &entry.rule;
            if !rule.enabled || rule.when.event != kind {
                continue;
            }
            let matched = rule.when.matches.iter().all(|(field, want)| {
                lookup(event, field).is_some_and(|have| match want {
                    Value::Array(any) => any.iter().any(|w| same(have, w)),
                    one => same(have, one),
                })
            });
            if !matched || (rule.spare_staff && staff(&subject)) {
                continue;
            }
            let Some(key) = subject.key(rule.per()) else {
                continue;
            };
            let track = self.tracks.entry(entry.id).or_default();
            if track.cooling.get(&key).is_some_and(|&until| now < until) {
                continue;
            }
            let count = match &rule.when.count {
                None => 1,
                Some(c) => {
                    let since = now.saturating_sub(c.within_secs);
                    if !track.counts.contains_key(&key) && track.counts.len() >= TRACKED_MAX {
                        track
                            .counts
                            .retain(|_, times| times.back().is_some_and(|&t| t > since));
                        if track.counts.len() >= TRACKED_MAX {
                            continue;
                        }
                    }
                    let times = track.counts.entry(key.clone()).or_default();
                    times.push_back(now);
                    while times.front().is_some_and(|&t| t <= since) {
                        times.pop_front();
                    }
                    while times.len() > c.at_least as usize {
                        times.pop_front();
                    }
                    if times.len() < c.at_least as usize {
                        continue;
                    }
                    track.counts.remove(&key);
                    c.at_least
                }
            };
            // The brake for all rules together.
            while self.fired.front().is_some_and(|&t| t + 60 <= now) {
                self.fired.pop_front();
            }
            if self.fired.len() >= FIRINGS_PER_MINUTE {
                if self.held_said.is_none_or(|said| said + 60 <= now) {
                    self.held_said = Some(now);
                    out.push(Outcome::Held {
                        id: entry.id,
                        name: rule.name.clone(),
                    });
                }
                continue;
            }
            self.fired.push_back(now);
            if rule.cooldown_secs > 0 {
                if !track.cooling.contains_key(&key) && track.cooling.len() >= TRACKED_MAX {
                    track.cooling.retain(|_, &mut until| until > now);
                }
                if track.cooling.len() < TRACKED_MAX {
                    track.cooling.insert(key, now + rule.cooldown_secs);
                }
            }
            let outcome = Outcome::Fire {
                id: entry.id,
                name: rule.name.clone(),
                subject: subject.clone(),
                count,
                actions: rule.then.iter().map(|a| a.render(&filled, count)).collect(),
            };
            entry.fired += 1;
            entry.last_fired_unix = Some(now);
            out.push(outcome);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const KNOWN: &[&str] = &[
        "chat_refused",
        "login_failed",
        "server",
        "game",
        "banned",
        "kicked",
    ];

    fn nobody(_: &Subject) -> bool {
        false
    }

    fn rule(text: &str) -> Rule {
        serde_json::from_str(text).unwrap()
    }

    fn mute_spammers() -> Rule {
        rule(
            r#"{"name": "Spam", "when": {"event": "chat_refused", "match": {"reason": ["chat_word", "chat_repeat"]},
                "count": {"at_least": 3, "within_secs": 60, "per": "character"}},
                "then": [{"kind": "mute", "minutes": 10, "reason": "{count} blocked lines"},
                         {"kind": "alert", "text": "{character} ({username}) muted for spam"}]}"#,
        )
    }

    fn chat(character: &str, reason: &str) -> Value {
        json!({"type": "chat_refused", "session": 7, "ip": "198.51.100.4", "username": "Pain",
               "character": character, "channel": "all", "reason": reason})
    }

    fn fired(out: &[Outcome]) -> Vec<(String, Vec<Do>)> {
        out.iter()
            .filter_map(|o| match o {
                Outcome::Fire { name, actions, .. } => Some((name.clone(), actions.clone())),
                Outcome::Held { .. } => None,
            })
            .collect()
    }

    #[test]
    fn a_count_fires_once_reached_then_cools_down() {
        let mut a = Automations::default();
        a.add(mute_spammers(), "owner", KNOWN, 0).unwrap();
        assert!(a
            .on_event(&chat("Nagato", "chat_word"), &nobody, 100)
            .is_empty());
        assert!(
            a.on_event(&chat("NAGATO", "chat_link"), &nobody, 101)
                .is_empty(),
            "not a matching reason"
        );
        assert!(
            a.on_event(&chat("Paper", "chat_word"), &nobody, 102)
                .is_empty(),
            "counted apart"
        );
        assert!(a
            .on_event(&chat("nagato", "CHAT_REPEAT"), &nobody, 103)
            .is_empty());
        let out = a.on_event(&chat("Nagato", "chat_word"), &nobody, 104);
        assert_eq!(
            fired(&out),
            [(
                "Spam".to_string(),
                vec![
                    Do::Mute {
                        minutes: Some(10),
                        reason: "3 blocked lines".into()
                    },
                    Do::Alert {
                        text: "Nagato (Pain) muted for spam".into()
                    },
                ]
            )]
        );
        match &out[0] {
            Outcome::Fire { subject, count, .. } => {
                assert_eq!(*count, 3);
                assert_eq!(subject.character.as_deref(), Some("Nagato"));
                assert_eq!(subject.session, Some(7));
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(a.entries()[0].fired, 1);
        assert_eq!(a.entries()[0].last_fired_unix, Some(104));

        // Cooling down for five minutes: nothing is counted for Nagato.
        for t in 105..110 {
            assert!(a
                .on_event(&chat("Nagato", "chat_word"), &nobody, t)
                .is_empty());
        }
        // Afterwards the count starts again.
        for t in [500, 501] {
            assert!(a
                .on_event(&chat("Nagato", "chat_word"), &nobody, t)
                .is_empty());
        }
        assert_eq!(
            fired(&a.on_event(&chat("Nagato", "chat_word"), &nobody, 502)).len(),
            1
        );
    }

    #[test]
    fn one_at_a_time_cools_down_for_each_apart() {
        let mut a = Automations::default();
        a.add(
            rule(
                r#"{"name": "Greet", "when": {"event": "chat_refused",
                     "count": {"at_least": 1, "within_secs": 1, "per": "character"}},
                     "then": [{"kind": "alert", "text": "{character}"}], "cooldown_secs": 86400}"#,
            ),
            "owner",
            KNOWN,
            0,
        )
        .unwrap();
        assert_eq!(
            fired(&a.on_event(&chat("Nagato", "x"), &nobody, 10)).len(),
            1
        );
        assert!(
            a.on_event(&chat("Nagato", "x"), &nobody, 11).is_empty(),
            "once a day"
        );
        assert_eq!(
            fired(&a.on_event(&chat("Paper", "x"), &nobody, 12)).len(),
            1,
            "each apart"
        );
        assert_eq!(
            fired(&a.on_event(&chat("Nagato", "x"), &nobody, 86_410)).len(),
            1
        );
    }

    #[test]
    fn the_game_servers_rule_refusals_can_be_counted() {
        // The panel's recipe for someone pushing against a rule by place
        // (OpenSRO round 934's `scoped_rule` refusals).
        let mut a = Automations::default();
        a.add(
            rule(
                r#"{"name": "Pushing", "when": {"event": "server",
                     "match": {"kind": "rule_refused", "code": "scoped_rule"},
                     "count": {"at_least": 3, "within_secs": 600, "per": "character"}},
                     "then": [{"kind": "alert", "text": "{character} was refused {count} times (last: rule {rule}, {action})"}],
                     "cooldown_secs": 1800}"#,
            ),
            "owner",
            KNOWN,
            0,
        )
        .unwrap();
        let refused = |code: &str, rule: &str| {
            json!({"type": "server", "kind": "rule_refused", "code": code, "rule": rule,
                   "action": "teleport_gate", "character": "Bram", "account": "bram1"})
        };
        assert!(a
            .on_event(&refused("scoped_rule", "no-gates"), &nobody, 10)
            .is_empty());
        assert!(
            a.on_event(&refused("blocked_skill", ""), &nobody, 11)
                .is_empty(),
            "another code is not counted"
        );
        assert!(a
            .on_event(&refused("scoped_rule", "no-gates"), &nobody, 12)
            .is_empty());
        assert_eq!(
            fired(&a.on_event(&refused("scoped_rule", "safe-towns"), &nobody, 13)),
            [(
                "Pushing".to_string(),
                vec![Do::Alert {
                    text: "Bram was refused 3 times (last: rule safe-towns, teleport_gate)".into()
                }]
            )]
        );
    }

    #[test]
    fn events_outside_the_window_do_not_count() {
        let mut a = Automations::default();
        a.add(mute_spammers(), "owner", KNOWN, 0).unwrap();
        for t in [0, 30, 61, 90] {
            assert!(
                a.on_event(&chat("Nagato", "chat_word"), &nobody, t)
                    .is_empty(),
                "{t}"
            );
        }
        assert_eq!(
            fired(&a.on_event(&chat("Nagato", "chat_word"), &nobody, 100)).len(),
            1
        );
    }

    #[test]
    fn what_automations_do_and_staff_are_left_alone() {
        let mut a = Automations::default();
        a.add(
            rule(r#"{"name": "Echo", "when": {"event": "kicked"}, "then": [{"kind": "kick"}], "cooldown_secs": 0}"#),
            "owner",
            KNOWN,
            0,
        )
        .unwrap();
        let mine = json!({"type": "kicked", "session": 3, "by": "automation: Echo"});
        assert!(a.on_event(&mine, &nobody, 1).is_empty(), "no loops");
        let theirs = json!({"type": "kicked", "session": 3, "by": "owner"});
        assert_eq!(fired(&a.on_event(&theirs, &nobody, 2)).len(), 1);
        assert!(by_automation(
            &json!({"type": "banned", "ban": {"by": "automation: x"}})
        ));
        assert!(by_automation(&json!({"type": "automation"})));

        let mut b = Automations::default();
        b.add(mute_spammers(), "owner", KNOWN, 0).unwrap();
        let staff = |s: &Subject| s.account.as_deref() == Some("Pain");
        for t in 0..5 {
            assert!(b
                .on_event(&chat("Nagato", "chat_word"), &staff, t)
                .is_empty());
        }
        let mut rule = mute_spammers();
        rule.spare_staff = false;
        b.replace(1, rule, "owner", KNOWN).unwrap().unwrap();
        for t in 10..12 {
            assert!(b
                .on_event(&chat("Nagato", "chat_word"), &staff, t)
                .is_empty());
        }
        assert_eq!(
            fired(&b.on_event(&chat("Nagato", "chat_word"), &staff, 12)).len(),
            1
        );
    }

    #[test]
    fn all_rules_together_are_held_to_a_rate() {
        let mut a = Automations::default();
        a.add(
            rule(
                r#"{"name": "Every", "when": {"event": "login_failed"},
                     "then": [{"kind": "alert", "text": "{ip}"}], "cooldown_secs": 0}"#,
            ),
            "owner",
            KNOWN,
            0,
        )
        .unwrap();
        let fail =
            |n: u32| json!({"type": "login_failed", "ip": format!("192.0.2.{n}"), "username": "x"});
        let mut fires = 0;
        let mut held = 0;
        for n in 0..40 {
            for o in a.on_event(&fail(n), &nobody, 1_000) {
                match o {
                    Outcome::Fire { .. } => fires += 1,
                    Outcome::Held { .. } => held += 1,
                }
            }
        }
        assert_eq!((fires, held), (FIRINGS_PER_MINUTE, 1), "held is said once");
        assert_eq!(
            fired(&a.on_event(&fail(99), &nobody, 1_060)).len(),
            1,
            "a minute later"
        );
    }

    #[test]
    fn server_events_match_on_their_fields() {
        let mut a = Automations::default();
        a.add(
            rule(r#"{"name": "Job limit", "when": {"event": "server",
                     "match": {"kind": "rule_refused", "code": ["job_limit_ip", "job_limit_device"]}},
                     "then": [{"kind": "notice", "text": "{character}: only {limit} thieves per house"}]}"#),
            "owner",
            KNOWN,
            0,
        )
        .unwrap();
        let ev = json!({"type": "server", "kind": "rule_refused", "code": "job_limit_ip",
                        "character": "Mule", "account": "mule1", "limit": 2});
        assert_eq!(
            fired(&a.on_event(&ev, &nobody, 5)),
            [(
                "Job limit".to_string(),
                vec![Do::Notice {
                    text: "Mule: only 2 thieves per house".into()
                }]
            )]
        );
        let other = json!({"type": "server", "kind": "rule_refused", "code": "level_min", "character": "B"});
        assert!(a.on_event(&other, &nobody, 6).is_empty());
        // Per address with no address in the event: not counted.
        let mut b = Automations::default();
        b.add(
            rule(r#"{"name": "N", "when": {"event": "server", "count": {"at_least": 2, "within_secs": 9, "per": "address"}},
                     "then": [{"kind": "kick"}]}"#),
            "owner",
            KNOWN,
            0,
        )
        .unwrap();
        for t in 0..3 {
            assert!(b.on_event(&ev, &nobody, t).is_empty());
        }
    }

    #[test]
    fn a_kill_is_about_its_killer_and_rewards_are_checked() {
        let mut a = Automations::default();
        a.add(
            rule(r#"{"name": "Unique bounty", "when": {"event": "game", "match": {"kind": "unique_killed"}},
                     "then": [{"kind": "silk", "amount": 50, "balance": "gift", "reason": "killed {monster.name}"},
                              {"kind": "message", "as": "whisper", "text": "Well done, {character}"},
                              {"kind": "item", "item": "ITEM_ETC_SCROLL", "count": 2}]}"#),
            "owner",
            KNOWN,
            0,
        )
        .unwrap();
        let ev = json!({"type": "game", "kind": "unique_killed", "code": "kill",
                        "monster": {"id": 9, "ref_id": 1954, "code": "MOB_TIGERWOMAN", "name": "Tiger Girl"},
                        "killer": {"character": "Aria", "account": "bob"}, "party": ["Aria", "Bram"]});
        let out = a.on_event(&ev, &nobody, 5);
        let Outcome::Fire {
            subject, actions, ..
        } = &out[0]
        else {
            panic!("it fired: {out:?}");
        };
        assert_eq!(subject.character.as_deref(), Some("Aria"));
        assert_eq!(subject.account.as_deref(), Some("bob"));
        assert_eq!(
            actions,
            &vec![
                Do::Silk {
                    amount: 50,
                    balance: Balance::Gift,
                    reason: "killed Tiger Girl".into()
                },
                Do::Message {
                    text: "Well done, Aria".into(),
                    shown: Shown::Whisper
                },
                Do::Item {
                    item: "ITEM_ETC_SCROLL".into(),
                    count: 2,
                    plus: 0
                },
            ]
        );
        let bad = |then: &str| {
            rule(&format!(
                r#"{{"name": "R", "when": {{"event": "game"}}, "then": [{then}]}}"#
            ))
            .validate(KNOWN)
            .unwrap_err()
        };
        assert!(bad(r#"{"kind": "silk", "amount": 0}"#).contains("amount"));
        assert!(bad(r#"{"kind": "silk", "amount": -1000001}"#).contains("amount"));
        assert!(bad(r#"{"kind": "item", "item": "a b"}"#).contains("item"));
        assert!(bad(r#"{"kind": "item", "item": "7001", "count": 0}"#).contains("count"));
        assert!(bad(r#"{"kind": "item", "item": "7001", "plus": 251}"#).contains("plus"));
        assert!(bad(r#"{"kind": "message", "text": " "}"#).contains("empty"));
        assert!(serde_json::from_str::<Rule>(
            r#"{"name": "R", "when": {"event": "game"}, "then": [{"kind": "message", "text": "x", "as": "shout"}]}"#
        )
        .is_err());
        assert!(Do::Silk {
            amount: 1,
            balance: Balance::Silk,
            reason: String::new()
        }
        .needs_control());
        assert!(!Do::Kick.needs_control());
    }

    #[test]
    fn texts_are_filled_in_and_kept_to_one_line() {
        let e = json!({"username": "Pain", "ban": {"reason": "x"}, "limit": 2, "on": true});
        assert_eq!(
            render(
                "{username} {ban.reason} {limit} {on} {count} {nope}.",
                &e,
                4
            ),
            "Pain x 2 true 4 ."
        );
        assert_eq!(render("a {not a field} {", &e, 1), "a {not a field} {");
        let evil = json!({"username": "a\nb"});
        assert_eq!(render("{username}", &evil, 1), "ab");
        let long = json!({"username": "x".repeat(2000)});
        assert_eq!(render("{username}", &long, 1).len(), TEXT_MAX_BYTES);
    }

    #[test]
    fn rules_are_checked() {
        let base = || mute_spammers();
        let bad = |change: &dyn Fn(&mut Rule)| {
            let mut r = base();
            change(&mut r);
            r.validate(KNOWN).unwrap_err()
        };
        assert!(base().validate(KNOWN).is_ok());
        assert!(bad(&|r| r.name = String::new()).contains("name"));
        assert!(bad(&|r| r.when.event = "nonsense".into()).contains("not a kind"));
        assert!(bad(&|r| r.when.event = "automation".into()).contains("does not set one off"));
        assert!(bad(&|r| {
            r.when.matches.insert("Bad Field".into(), json!(1));
        })
        .contains("field"));
        assert!(bad(&|r| {
            r.when.matches.insert("x".into(), json!({"deep": 1}));
        })
        .contains("text, a number"));
        assert!(bad(&|r| r.when.count.as_mut().unwrap().at_least = 0).contains("at_least"));
        assert!(bad(&|r| r.when.count.as_mut().unwrap().within_secs = 0).contains("within_secs"));
        assert!(bad(&|r| r.then.clear()).contains("then"));
        assert!(bad(&|r| r.then.push(Do::Notice { text: " ".into() })).contains("empty"));
        assert!(bad(&|r| r.then.push(Do::BanAccount {
            minutes: Some(0),
            reason: String::new()
        }))
        .contains("minutes"));
        assert!(bad(&|r| r.then.push(Do::Alert {
            text: "a\nb".into()
        }))
        .contains("one line"));
        assert!(serde_json::from_str::<Rule>(
            r#"{"name": "x", "when": {"event": "kicked"}, "then": [], "extra": 1}"#
        )
        .is_err());

        let mut a = Automations::default();
        a.add(base(), "owner", KNOWN, 0).unwrap();
        assert!(a
            .add(base(), "owner", KNOWN, 0)
            .unwrap_err()
            .contains("already"));
        assert_eq!(a.replace(9, base(), "owner", KNOWN), Ok(None));
        assert_eq!(a.remove(1).unwrap().rule.name, "Spam");
        assert!(a.remove(1).is_none());
        // Kept and read back, with the numbering.
        a.add(base(), "owner", KNOWN, 0).unwrap();
        let back: Automations = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        assert_eq!(back.entries(), a.entries());
        assert_eq!(back.entries()[0].id, 2);
    }
}
