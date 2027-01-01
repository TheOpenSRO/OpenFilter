//! Alerts: chosen events posted to a webhook, so that an operator hears of a
//! ban or a refused GM command without watching the panel.
//!
//! Each `[[alert]]` names a webhook and the kinds of event it wants. Events
//! are gathered and posted together, at most one post every few seconds, so
//! that a flood of events is a few messages and not thousands.
//!
//! **The webhook's address is a secret**: whoever has it can post there. It is
//! read from a file at every post, is never logged, never put in an event and
//! never returned by the API; a failed post is reported by the alert's name
//! and the kind of failure only.
//!
//! A post that fails is dropped, not queued: an alert is a nudge, and the
//! events themselves stay in the event list and the events file.

use std::future::Future;
use std::path::PathBuf;
use std::time::Duration;

use openfilter_core::truesro::opcode_name;
use openfilter_proxy::Stamped;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

/// Every kind of event there is, by the name the API gives it.
pub const KNOWN_EVENTS: [&str; 38] = [
    "session_opened",
    "session_closed",
    "rejected",
    "violation",
    "login",
    "login_refused",
    "login_failed",
    "character_entered",
    "bot_declared",
    "chat_refused",
    "gm_command",
    "muted",
    "unmuted",
    "mute_expired",
    "account_banned",
    "account_unbanned",
    "account_ban_expired",
    "banned",
    "unbanned",
    "ban_expired",
    "kicked",
    "maintenance",
    "reloaded",
    "config_edited",
    "releases_changed",
    "scheduled",
    "schedule_changed",
    "automation",
    "automation_changed",
    "server",
    "game",
    "silk_per_hour",
    "rankings_reset",
    "handout",
    "chat_game",
    "chat_game_changed",
    "server_control",
    "ui",
];

/// What an alert posts when its `events` is left out: what operators and the
/// rules did to somebody, and what the game server reports. Not the steady
/// traffic of logins and closed connections. An automation's own line is
/// posted only when it has an alert's text or something failed (see
/// [`worth_posting`]); what it did comes as those events themselves.
pub const DEFAULT_EVENTS: [&str; 11] = [
    "automation",
    "banned",
    "unbanned",
    "account_banned",
    "account_unbanned",
    "muted",
    "kicked",
    "maintenance",
    "gm_command",
    "server",
    "server_control",
];

/// The least seconds between two posts of one alert.
pub const MIN_INTERVAL_SECS: u64 = 2;
/// The seconds between two posts when `min_interval_secs` is left out.
pub const DEFAULT_INTERVAL_SECS: u64 = 5;
/// The most events one post spells out; the rest are counted.
const MAX_LINES: usize = 15;
/// The most characters of one event's sentence.
const MAX_LINE: usize = 300;
/// The most characters of a post's text: under Discord's 2,000.
const MAX_TEXT: usize = 1_800;
/// How long one post may take.
const DEADLINE: Duration = Duration::from_secs(10);

/// The shape of the body a webhook is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    /// Discord's: `{"content": "..."}`, with mentions switched off.
    Discord,
    /// `{"source": "openfilter", "text": "...", "events": [...]}`: the text
    /// for a chat tool that reads `text`, the events for a program.
    Json,
}

/// Why a post did not go out. Never holds the address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlertError {
    /// The file with the address could not be read.
    UrlFile(String),
    /// The file's content is not an address an alert may post to.
    BadUrl(&'static str),
    /// The webhook answered with this status.
    Status(u16),
    /// The webhook was not reached.
    Unreachable(String),
}

impl std::fmt::Display for AlertError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AlertError::UrlFile(why) => write!(f, "the address file could not be read: {why}"),
            AlertError::BadUrl(why) => {
                write!(f, "the address file does not hold a usable address: {why}")
            }
            AlertError::Status(code) => write!(f, "the webhook answered {code}"),
            AlertError::Unreachable(why) => write!(f, "the webhook was not reached: {why}"),
        }
    }
}

/// One `[[alert]]`, checked.
#[derive(Clone, Debug)]
pub struct Alert {
    /// Its name, for the log and the panel.
    pub name: String,
    url_file: PathBuf,
    format: Format,
    events: Vec<String>,
    every: Duration,
}

/// Checks a webhook address: `https://`, or `http://` to this machine only
/// (a relay beside the filter), since the events name players and addresses.
fn check_url(url: &str) -> Result<(), &'static str> {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("it holds a space or a line break");
    }
    if let Some(rest) = url.strip_prefix("https://") {
        return if rest.is_empty() || rest.starts_with('/') {
            Err("it names no host")
        } else {
            Ok(())
        };
    }
    let Some(rest) = url.strip_prefix("http://") else {
        return Err("it must start with https://");
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.strip_prefix('[') {
        Some(v6) => v6.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').map_or(authority, |(h, _)| h),
    };
    let local = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback());
    if local {
        Ok(())
    } else {
        Err("without https it may only be on this machine")
    }
}

impl Alert {
    /// An alert from its settings. `Err` says what is wrong with them.
    pub fn new(
        name: &str,
        url_file: PathBuf,
        format: Option<&str>,
        events: Option<&[String]>,
        min_interval_secs: Option<u64>,
    ) -> Result<Alert, String> {
        if name.is_empty() || name.chars().count() > 40 || name.chars().any(|c| c.is_control()) {
            return Err("name must be 1 to 40 characters".to_string());
        }
        let format = match format.unwrap_or("discord") {
            "discord" => Format::Discord,
            "json" => Format::Json,
            other => return Err(format!("format \"{other}\": want discord or json")),
        };
        let events: Vec<String> = match events {
            Some(list) => list.to_vec(),
            None => DEFAULT_EVENTS.iter().map(|s| s.to_string()).collect(),
        };
        if events.is_empty() {
            return Err("events is empty: leave it out for the usual ones".to_string());
        }
        if let Some(unknown) = events.iter().find(|e| !KNOWN_EVENTS.contains(&e.as_str())) {
            return Err(format!(
                "events: there is no kind of event called \"{unknown}\" (the kinds: {})",
                KNOWN_EVENTS.join(", ")
            ));
        }
        let secs = min_interval_secs.unwrap_or(DEFAULT_INTERVAL_SECS);
        if !(MIN_INTERVAL_SECS..=3600).contains(&secs) {
            return Err(format!(
                "min_interval_secs must be {MIN_INTERVAL_SECS} to 3600"
            ));
        }
        Ok(Alert {
            name: name.to_string(),
            url_file,
            format,
            events,
            every: Duration::from_secs(secs),
        })
    }

    /// Whether the alert posts events of this kind.
    pub fn wants(&self, kind: &str) -> bool {
        self.events.iter().any(|e| e == kind)
    }

    /// The body for a post of these sentences and events, `more` of which
    /// are not spelled out.
    fn body(&self, lines: &[String], events: &[Value], more: u64) -> Value {
        let mut text = String::new();
        for line in lines {
            if text.len() + line.len() + 1 > MAX_TEXT {
                break;
            }
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(line);
        }
        let left = more + lines.len() as u64 - text.lines().count() as u64;
        if left > 0 {
            text.push_str(&format!("\n… and {left} more"));
        }
        match self.format {
            // Names and chat are what players typed: nothing in them may
            // ping a channel.
            Format::Discord => json!({ "content": text, "allowed_mentions": { "parse": [] } }),
            Format::Json => {
                json!({ "source": "openfilter", "text": text, "events": events, "more": left })
            }
        }
    }

    /// Posts one message. The address is read now, used, and forgotten.
    pub async fn post(
        &self,
        lines: &[String],
        events: &[Value],
        more: u64,
    ) -> Result<(), AlertError> {
        let body = self.body(lines, events, more).to_string();
        let file = self.url_file.clone();
        let sent = tokio::task::spawn_blocking(move || {
            let url = std::fs::read_to_string(&file)
                .map_err(|e| AlertError::UrlFile(e.kind().to_string()))?;
            let url = url.trim();
            check_url(url).map_err(AlertError::BadUrl)?;
            let agent = ureq::AgentBuilder::new()
                .timeout(DEADLINE)
                .redirects(0)
                .user_agent("OpenFilter")
                .build();
            match agent
                .post(url)
                .set("Content-Type", "application/json")
                .send_string(&body)
            {
                Ok(answer) if answer.status() < 300 => Ok(()),
                Ok(answer) => Err(AlertError::Status(answer.status())),
                Err(ureq::Error::Status(code, _)) => Err(AlertError::Status(code)),
                // The error's own text names the address: only its kind is kept.
                Err(ureq::Error::Transport(t)) => {
                    Err(AlertError::Unreachable(t.kind().to_string()))
                }
            }
        })
        .await;
        sent.unwrap_or_else(|_| {
            Err(AlertError::Unreachable(
                "the post was cut short".to_string(),
            ))
        })
    }
}

/// `90` as `1m 30s`, for a sentence.
fn span(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h {}m", secs / 3600, secs % 3600 / 60),
        _ => format!("{}d {}h", secs / 86_400, secs % 86_400 / 3600),
    }
}

/// How long a ban or a mute was placed for.
fn lasting(placed: &Value) -> String {
    match (
        placed["expires_unix"].as_u64(),
        placed["created_unix"].as_u64(),
    ) {
        (Some(end), Some(start)) => format!("for {}", span(end.saturating_sub(start))),
        _ => "until lifted".to_string(),
    }
}

/// A game event (TrueSRO round 921) as a sentence.
fn game_sentence(e: &Value) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let n = |v: &Value| v.as_i64().map_or(String::new(), |n| n.to_string());
    let player = |p: &Value| s(&p["character"]);
    let item = |i: &Value| {
        let name = s(&i["code"]);
        let plus = i["plus"].as_u64().unwrap_or(0);
        let count = i["count"].as_u64().unwrap_or(1);
        format!(
            "{}{name}{}",
            if count > 1 {
                format!("{count} x ")
            } else {
                String::new()
            },
            if plus > 0 {
                format!(" +{plus}")
            } else {
                String::new()
            }
        )
    };
    let monster = || {
        let m = &e["monster"];
        let name = s(&m["name"]);
        if name.is_empty() {
            s(&m["code"])
        } else {
            name
        }
    };
    let by = s(&e["by"]).replace("control:", "");
    let guild = || s(&e["guild"]["name"]);
    let changes = || {
        e["changes"]
            .as_array()
            .map(|l| {
                l.iter()
                    .map(|c| {
                        let v = |x: &Value| match x {
                            Value::String(t) => t.clone(),
                            Value::Null => "nothing".to_string(),
                            other => other.to_string(),
                        };
                        format!("{} {} to {}", s(&c["field"]), v(&c["from"]), v(&c["to"]))
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    match s(&e["kind"]).as_str() {
        "unique_spawned" => format!("{} appeared in {}", monster(), s(&e["zone"])),
        "unique_killed" if e["killer"].is_object() => {
            format!("{} killed {}", player(&e["killer"]), monster())
        }
        "unique_killed" => format!("{} died", monster()),
        "pvp_kill" => format!(
            "{} killed {} ({})",
            player(&e["killer"]),
            player(&e["victim"]),
            s(&e["code"]).replace('_', " ")
        ),
        "exchange_done" => {
            let sides: Vec<String> = e["sides"]
                .as_array()
                .map(|l| l.iter().map(player).collect())
                .unwrap_or_default();
            format!("{} traded", sides.join(" and "))
        }
        "stall_sold" => format!(
            "{} bought {} from {} for {} gold",
            player(&e["buyer"]),
            item(&e["item"]),
            player(&e["seller"]),
            n(&e["price"])
        ),
        "plus_reached" => format!("{} reached {}", s(&e["character"]), item(&e["item"])),
        "level_up" => format!("{} reached level {}", s(&e["character"]), n(&e["to"])),
        "message_sent" => format!("{by} sent {} a message", s(&e["character"])),
        "silk_granted" => format!(
            "{by} changed {}'s {} by {} (now {})",
            s(&e["account"]),
            s(&e["code"]),
            n(&e["changed"]),
            n(&e["balance"])
        ),
        "item_granted" => format!("{by} gave {} {}", s(&e["character"]), item(&e["item"])),
        "character_changed" => format!("{by} changed {}: {}", s(&e["character"]), changes()),
        "item_taken" => format!("{by} took {} from {}", item(&e["item"]), s(&e["character"])),
        "storage_changed" => {
            let whose = if e["guild"].is_object() {
                format!("guild {}", s(&e["guild"]["name"]))
            } else {
                s(&e["account"])
            };
            let what = if e["item"].is_object() {
                item(&e["item"])
            } else {
                format!("{} gold", n(&e["gold"]).trim_start_matches('-'))
            };
            if s(&e["action"]) == "take" {
                format!("{by} took {what} from {whose}'s storage")
            } else {
                format!("{by} put {what} in {whose}'s storage")
            }
        }
        "guild_changed" => format!("{by} changed guild {}: {}", guild(), changes()),
        "guild_member_kicked" => format!(
            "{by} expelled {} from guild {}",
            s(&e["character"]),
            guild()
        ),
        "guild_master_changed" => format!("{by} changed guild {}'s master: {}", guild(), changes()),
        "guild_disbanded" => format!("{by} disbanded guild {}", guild()),
        "union_changed" => format!(
            "{by} changed union {} ({}): {}",
            n(&e["union_id"]),
            s(&e["code"]).replace('_', " "),
            guild()
        ),
        other => format!("Game: {}", other.replace('_', " ")),
    }
}

/// One event as a sentence, from the object the API writes for it.
pub fn sentence(e: &Value) -> String {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    let because = |v: &Value| match v.as_str() {
        Some(why) if !why.is_empty() => format!(": {why}"),
        _ => String::new(),
    };
    let who = || {
        let name = s(&e["character"]);
        let name = if name.is_empty() {
            s(&e["username"])
        } else {
            name
        };
        if name.is_empty() {
            s(&e["ip"])
        } else {
            name
        }
    };
    let kind = s(&e["type"]);
    let text = match kind.as_str() {
        "banned" => format!(
            "{} banned by {} {}{}",
            s(&e["ban"]["target"]),
            s(&e["ban"]["by"]),
            lasting(&e["ban"]),
            because(&e["ban"]["reason"])
        ),
        "account_banned" => format!(
            "Account {} banned by {} {}{}",
            s(&e["ban"]["account"]),
            s(&e["ban"]["by"]),
            lasting(&e["ban"]),
            because(&e["ban"]["reason"])
        ),
        "unbanned" => format!("Ban on {} lifted by {}", s(&e["target"]), s(&e["by"])),
        "account_unbanned" => format!(
            "Ban on account {} lifted by {}",
            s(&e["account"]),
            s(&e["by"])
        ),
        "ban_expired" => format!("Ban on {} ran out", s(&e["target"])),
        "account_ban_expired" => format!("Ban on account {} ran out", s(&e["account"])),
        "muted" => format!(
            "{} {} muted by {} {}{}",
            if e["mute"]["kind"] == "account" {
                "Account"
            } else {
                "Character"
            },
            s(&e["mute"]["name"]),
            s(&e["mute"]["by"]),
            lasting(&e["mute"]),
            because(&e["mute"]["reason"])
        ),
        "unmuted" => format!("Mute on {} lifted by {}", s(&e["name"]), s(&e["by"])),
        "mute_expired" => format!("Mute on {} ran out", s(&e["name"])),
        "kicked" => format!("Connection #{} kicked by {}", e["session"], s(&e["by"])),
        "maintenance" => format!(
            "Maintenance turned {} by {}{}",
            if e["on"] == true { "on" } else { "off" },
            s(&e["by"]),
            match e["kicked"].as_u64() {
                Some(n) if n > 0 => format!(", {n} disconnected"),
                _ => String::new(),
            }
        ),
        "reloaded" => format!("Configuration reloaded by {}", s(&e["by"])),
        "releases_changed" => {
            let detail = s(&e["detail"]);
            let did = match e["what"].as_str() {
                Some("published") => format!("published version {detail} for the launcher"),
                Some("notices") => format!("changed the launcher's notices: {detail}"),
                Some("program") => format!("replaced the launcher's program for {detail}"),
                Some("built") => format!("built the launcher for {detail}"),
                Some("key") => format!("set the key releases are signed with: {detail}"),
                _ => "removed the key releases are signed with".to_string(),
            };
            format!("{} {did}", s(&e["by"]))
        }
        "config_edited" => format!("{} changed the settings: {}", s(&e["by"]), s(&e["changes"])),
        "violation" => {
            let code = e["opcode"].as_u64().unwrap_or(0) as u16;
            let name = opcode_name(code)
                .map(|n| format!(" ({n})"))
                .unwrap_or_default();
            let why = e["inspector"]
                .as_str()
                .unwrap_or_else(|| e["reason"].as_str().unwrap_or(""));
            format!(
                "{} sent 0x{code:04X}{name}: {}, {}",
                who(),
                why.replace('_', " "),
                if e["action"] == "disconnect" {
                    "disconnected"
                } else {
                    "dropped"
                }
            )
        }
        "login" => format!("{} logged in from {}", s(&e["username"]), s(&e["ip"])),
        "login_failed" => format!(
            "Wrong name or password for {} from {}",
            s(&e["username"]),
            s(&e["ip"])
        ),
        "login_refused" => format!(
            "{} was refused at login from {}: {}",
            s(&e["username"]),
            s(&e["ip"]),
            s(&e["reason"]).replace('_', " ")
        ),
        "character_entered" => format!(
            "{} entered the world from {}",
            s(&e["character"]),
            s(&e["ip"])
        ),
        "bot_declared" => format!(
            "{} {} ({}): the server answered {}",
            who(),
            if e["on"] == true {
                "declared a bot"
            } else {
                "turned its bot off"
            },
            s(&e["kind"]),
            s(&e["verdict"]).replace('_', " ")
        ),
        "chat_refused" => format!(
            "A {} chat line from {} was dropped: {}",
            s(&e["channel"]),
            who(),
            s(&e["reason"]).replace('_', " ")
        ),
        "gm_command" => format!(
            "{} typed {}{}",
            who(),
            s(&e["line"]),
            match e["refused"].as_str() {
                Some(why) => format!(" (dropped: {})", why.replace('_', " ")),
                None => String::new(),
            }
        ),
        "server" => {
            let subject = [&e["character"], &e["account"], &e["device"], &e["ip"]]
                .into_iter()
                .map(s)
                .find(|v| !v.is_empty())
                .unwrap_or_default();
            let by = s(&e["by"]);
            // What a rule refused: the action, the skill, item or job, the limit.
            let mut what = String::new();
            if !s(&e["subject"]).is_empty() {
                what = format!(
                    ", {} {}",
                    s(&e["action"]).replace('_', " "),
                    s(&e["subject"])
                );
                if let Some(limit) = e["limit"].as_u64() {
                    what.push_str(&format!(", limit {limit}"));
                }
            }
            format!(
                "Game server: {} {}{}{}{}{}",
                subject,
                s(&e["kind"]).replace('_', " "),
                match e["code"].as_str() {
                    Some(code) if !code.is_empty() => format!(" ({})", code.replace('_', " ")),
                    _ => String::new(),
                },
                what,
                if by.is_empty() || by == "server" {
                    String::new()
                } else {
                    format!(" by {by}")
                },
                because(&e["reason"])
            )
        }
        "game" => game_sentence(e),
        "silk_per_hour" => format!(
            "Silk per hour: {} paid {} {}{}",
            e["paid"],
            e["amount"],
            s(&e["balance"]),
            match e["failed"].as_array() {
                Some(f) if !f.is_empty() => format!(", {} could not be", f.len()),
                _ => String::new(),
            }
        ),
        "handout" => format!(
            "{} gave {} to everyone online: {} got it{}{}",
            s(&e["by"]),
            s(&e["what"]),
            e["given"],
            match e["already"].as_u64() {
                Some(n) if n > 0 => format!(", {n} had it already"),
                _ => String::new(),
            },
            match e["failed"].as_array() {
                Some(f) if !f.is_empty() => format!(", {} could not", f.len()),
                _ => String::new(),
            }
        ),
        "chat_game" => format!(
            "{} {}{}{}",
            s(&e["name"]),
            match s(&e["step"]).as_str() {
                "won" => "was won".to_string(),
                "drawn" => "drew a winner".to_string(),
                "unanswered" => "had a round nobody won".to_string(),
                step => step.to_string(),
            },
            match e["character"].as_str() {
                Some(c) => format!(": {c}"),
                None => String::new(),
            },
            match e["detail"].as_str() {
                Some(detail) => format!(" ({detail})"),
                None => String::new(),
            }
        ),
        "ui" => format!(
            "{} {}",
            s(&e["character"]),
            match s(&e["kind"]).as_str() {
                "teleported" => "arrived by teleport".to_string(),
                "ui_menu" => format!("opened {} from the game's menu", s(&e["entry"])),
                "ui_action" => format!(
                    "pressed {} in the window {}",
                    s(&e["button"]),
                    s(&e["window"])
                ),
                _ => format!("closed the window {}", s(&e["window"])),
            }
        ),
        "chat_game_changed" => format!(
            "{} {} the chat game {}",
            s(&e["by"]),
            s(&e["change"]),
            s(&e["name"])
        ),
        "rankings_reset" => format!(
            "{} started the rankings over ({} characters were counted)",
            s(&e["by"]),
            e["characters"]
        ),
        "scheduled" => format!(
            "Schedule: {} {}{}",
            s(&e["name"]),
            s(&e["step"]),
            match e["detail"].as_str() {
                Some(detail) => format!(" ({detail})"),
                None => String::new(),
            }
        ),
        "schedule_changed" => format!(
            "{} {} the plan {}",
            s(&e["by"]),
            s(&e["change"]),
            s(&e["name"])
        ),
        "automation" => {
            let mut line = match e["text"].as_str() {
                Some(text) => format!("{}: {text}", s(&e["name"])),
                None if e["step"] == "held" => {
                    format!(
                        "Automation {} held back: too many this minute",
                        s(&e["name"])
                    )
                }
                None => {
                    let did: Vec<&str> = e["did"]
                        .as_array()
                        .map(|d| d.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    format!("Automation {}: {}", s(&e["name"]), did.join(", "))
                }
            };
            if let Some(failed) = e["failed"].as_array().filter(|f| !f.is_empty()) {
                if e["step"] != "held" {
                    let failed: Vec<&str> = failed.iter().filter_map(Value::as_str).collect();
                    line.push_str(&format!(" (could not: {})", failed.join("; ")));
                }
            }
            line
        }
        "automation_changed" => format!(
            "{} {} the automation {}",
            s(&e["by"]),
            s(&e["change"]),
            s(&e["name"])
        ),
        "server_control" => format!(
            "{} asked the game server: {}{}",
            s(&e["by"]),
            s(&e["detail"]),
            match e["refused"].as_str() {
                Some(why) => format!(" (refused: {why})"),
                None => String::new(),
            }
        ),
        "session_opened" => format!("Connection #{} from {}", e["session"], s(&e["ip"])),
        "session_closed" => format!(
            "Connection #{} from {} ended: {}",
            e["session"],
            s(&e["ip"]),
            s(&e["reason"]).replace('_', " ")
        ),
        "rejected" => format!(
            "Turned away {}: {}",
            s(&e["ip"]),
            s(&e["reason"]).replace('_', " ")
        ),
        other => other.replace('_', " "),
    };
    // One line, of a length a chat tool shows whole.
    let text: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    match text.char_indices().nth(MAX_LINE) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

/// Posts the events an alert wants, gathered, until `until` is done. What is
/// gathered then is posted before it returns.
/// Whether an event is worth a line in a post: an automation that fired is
/// only when it has an alert's text or something it could not do, since what
/// it did is posted as those events (a ban, a mute) themselves.
pub fn worth_posting(event: &Value) -> bool {
    event["type"] != "automation"
        || event["step"] != "fired"
        || event["text"].is_string()
        || event["failed"].as_array().is_some_and(|f| !f.is_empty())
}

pub async fn run(alert: Alert, mut events: Receiver<Stamped>, until: impl Future<Output = ()>) {
    tokio::pin!(until);
    let mut tick = tokio::time::interval(alert.every);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (mut lines, mut kept, mut more): (Vec<String>, Vec<Value>, u64) =
        (Vec::new(), Vec::new(), 0);
    let mut troubled = false;
    loop {
        let stop = tokio::select! {
            got = events.recv() => {
                match got {
                    Ok(stamped) => {
                        if let Ok(event) = serde_json::to_value(&stamped) {
                            if alert.wants(event["type"].as_str().unwrap_or("")) && worth_posting(&event) {
                                if lines.len() < MAX_LINES {
                                    lines.push(sentence(&event));
                                    kept.push(event);
                                } else {
                                    more += 1;
                                }
                            }
                        }
                        continue;
                    }
                    // Too many at once to follow: say that some were missed.
                    Err(RecvError::Lagged(missed)) => {
                        more += missed;
                        continue;
                    }
                    Err(RecvError::Closed) => true,
                }
            }
            _ = tick.tick() => false,
            _ = &mut until => true,
        };
        if !lines.is_empty() || more > 0 {
            match alert.post(&lines, &kept, more).await {
                Ok(()) => troubled = false,
                // Said once, not at every post, until one goes through again.
                Err(why) if !troubled => {
                    troubled = true;
                    tracing::warn!(alert = %alert.name, "an alert was not delivered: {why}");
                }
                Err(_) => {}
            }
            lines.clear();
            kept.clear();
            more = 0;
        }
        if stop {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openfilter_core::event::Event;
    use std::sync::{Arc, Mutex};

    fn alert(file: PathBuf, format: &str) -> Alert {
        Alert::new("ops", file, Some(format), None, Some(2)).unwrap()
    }

    #[test]
    fn the_operators_game_changes_read_as_sentences() {
        let changed = json!({"type": "game", "kind": "character_changed", "code": "api", "by": "control:openfilter",
            "character": "Aria", "changes": [{"field": "level", "from": 30, "to": 40}]});
        assert_eq!(
            sentence(&changed),
            "openfilter changed Aria: level 30 to 40"
        );
        let took = json!({"type": "game", "kind": "storage_changed", "by": "control:openfilter", "action": "take",
            "container": "guild_storage", "guild": {"id": 7, "name": "Lions"}, "gold": -500});
        assert_eq!(
            sentence(&took),
            "openfilter took 500 gold from guild Lions's storage"
        );
        let kicked = json!({"type": "game", "kind": "guild_member_kicked", "by": "control:openfilter",
            "guild": {"id": 7, "name": "Lions"}, "character": "Bram"});
        assert_eq!(
            sentence(&kicked),
            "openfilter expelled Bram from guild Lions"
        );
    }
    #[test]
    fn checks_its_settings() {
        let new = |format: Option<&str>, events: Option<&[String]>, secs| {
            Alert::new("ops", PathBuf::from("hook.txt"), format, events, secs)
        };
        let a = new(None, None, None).unwrap();
        assert_eq!(a.format, Format::Discord);
        assert!(a.wants("banned") && a.wants("server") && !a.wants("login"));
        assert_eq!(a.every, Duration::from_secs(DEFAULT_INTERVAL_SECS));
        let only = ["violation".to_string()];
        let a = new(Some("json"), Some(&only), Some(60)).unwrap();
        assert!(a.wants("violation") && !a.wants("banned"));
        assert!(new(Some("slack"), None, None)
            .unwrap_err()
            .contains("discord or json"));
        let typo = ["baned".to_string()];
        assert!(new(None, Some(&typo), None)
            .unwrap_err()
            .contains("\"baned\""));
        assert!(new(None, Some(&[]), None).is_err());
        assert!(new(None, None, Some(1)).is_err());
        assert!(Alert::new("", PathBuf::from("h"), None, None, None).is_err());
    }

    #[test]
    fn every_kind_of_event_is_known_by_its_name() {
        let ip = "198.51.100.4".parse().unwrap();
        for event in [
            Event::Login {
                session: 1,
                ip,
                username: None,
                device: None,
            },
            Event::Kicked {
                session: 1,
                by: "owner".into(),
            },
            Event::Reloaded { by: "owner".into() },
            Event::BanExpired {
                target: "203.0.113.7".into(),
            },
        ] {
            let kind = serde_json::to_value(&event).unwrap()["type"]
                .as_str()
                .unwrap()
                .to_string();
            assert!(KNOWN_EVENTS.contains(&kind.as_str()), "{kind}");
        }
        assert!(DEFAULT_EVENTS.iter().all(|e| KNOWN_EVENTS.contains(e)));
    }

    #[test]
    fn only_a_safe_address_is_posted_to() {
        assert_eq!(check_url("https://hooks.example/abc"), Ok(()));
        assert_eq!(check_url("http://127.0.0.1:9000/hook"), Ok(()));
        assert_eq!(check_url("http://[::1]:9000/hook"), Ok(()));
        assert_eq!(check_url("http://localhost/hook"), Ok(()));
        assert!(check_url("http://hooks.example/abc").is_err());
        assert!(check_url("http://127.0.0.1.example/abc").is_err());
        assert!(check_url("ftp://hooks.example").is_err());
        assert!(check_url("https://").is_err());
        assert!(check_url("https://a.example/x y").is_err());
        assert!(check_url("").is_err());
    }

    #[test]
    fn writes_events_as_sentences() {
        let ban = json!({"type": "banned", "ban": {"target": "203.0.113.7", "reason": "flood",
            "by": "owner", "created_unix": 100, "expires_unix": 700}});
        assert_eq!(sentence(&ban), "203.0.113.7 banned by owner for 10m: flood");
        let ban = json!({"type": "account_banned", "ban": {"account": "alice", "reason": "",
            "by": "owner", "created_unix": 100, "expires_unix": null}});
        assert_eq!(sentence(&ban), "Account alice banned by owner until lifted");
        let violation = json!({"type": "violation", "username": "alice", "ip": "198.51.100.4",
            "opcode": 0x7060, "reason": "opcode_rate", "inspector": null, "action": "drop"});
        assert_eq!(
            sentence(&violation),
            "alice sent 0x7060 (party create): opcode rate, dropped"
        );
        let gm = json!({"type": "gm_command", "username": "GM_One", "character": "Admin",
            "line": "/gold 999\n@everyone", "refused": "gm_command"});
        assert_eq!(
            sentence(&gm),
            "Admin typed /gold 999 @everyone (dropped: gm command)"
        );
        let server = json!({"type": "server", "kind": "kicked", "code": "kick", "character": "Shark",
            "account": "Kisame", "by": "gm:GM_One", "reason": "afk"});
        assert_eq!(
            sentence(&server),
            "Game server: Shark kicked (kick) by gm:GM_One: afk"
        );
        let paid = json!({"type": "silk_per_hour", "accounts": ["bob"], "paid": 2, "amount": 10,
                          "balance": "gift", "failed": ["amy: not found"]});
        assert_eq!(
            sentence(&paid),
            "Silk per hour: 2 paid 10 gift, 1 could not be"
        );
        let kill = json!({"type": "game", "kind": "pvp_kill", "code": "free_pvp",
                          "killer": {"character": "Aria"}, "victim": {"character": "Bram"}});
        assert_eq!(sentence(&kill), "Aria killed Bram (free pvp)");
        let sold = json!({"type": "game", "kind": "stall_sold", "seller": {"character": "S"},
                          "buyer": {"character": "B"}, "price": 900,
                          "item": {"code": "ITEM_X", "plus": 7, "count": 1}});
        assert_eq!(sentence(&sold), "B bought ITEM_X +7 from S for 900 gold");
        let silk = json!({"type": "game", "kind": "silk_granted", "code": "gift", "account": "bob",
                          "changed": -5, "balance": 0, "by": "control:openfilter"});
        assert_eq!(
            sentence(&silk),
            "openfilter changed bob's gift by -5 (now 0)"
        );
        let rule = json!({"type": "server", "kind": "rule_refused", "code": "job_limit_ip",
            "action": "job_suit", "character": "Mule", "subject": "thief", "limit": 2, "by": "server"});
        assert_eq!(
            sentence(&rule),
            "Game server: Mule rule refused (job limit ip), job suit thief, limit 2"
        );
        let failed = json!({"type": "scheduled", "id": 3, "name": "Double experience",
            "step": "failed", "detail": "the game server's control API did not answer"});
        assert_eq!(
            sentence(&failed),
            "Schedule: Double experience failed (the game server's control API did not answer)"
        );
        let auto = json!({"type": "automation", "id": 1, "name": "Spam", "step": "fired",
            "did": ["muted Nagato"], "failed": ["notice: the game server's control API did not answer"],
            "text": "Nagato muted for spam"});
        assert_eq!(
            sentence(&auto),
            "Spam: Nagato muted for spam (could not: notice: the game server's control API did not answer)"
        );
        assert!(worth_posting(&auto));
        let quiet = json!({"type": "automation", "name": "Spam", "step": "fired", "did": ["muted Nagato"], "failed": []});
        assert_eq!(sentence(&quiet), "Automation Spam: muted Nagato");
        assert!(!worth_posting(&quiet), "the mute is posted as itself");
        assert!(worth_posting(
            &json!({"type": "automation", "step": "held"})
        ));
        assert!(worth_posting(&json!({"type": "banned"})));
        // A line is cut, never the post's shape.
        let long = json!({"type": "server_control", "by": "owner", "detail": "x".repeat(900)});
        assert_eq!(sentence(&long).chars().count(), MAX_LINE + 1);
    }

    #[test]
    fn shapes_the_body_for_the_tool_that_reads_it() {
        let a = alert(PathBuf::from("hook.txt"), "discord");
        let body = a.body(&["one".into(), "two".into()], &[], 3);
        assert_eq!(body["content"], "one\ntwo\n… and 3 more");
        assert_eq!(body["allowed_mentions"]["parse"], json!([]));
        // More than fits is counted, not sent.
        let many: Vec<String> = (0..12).map(|_| "y".repeat(290)).collect();
        let body = a.body(&many, &[], 0);
        let text = body["content"].as_str().unwrap();
        assert!(text.len() <= MAX_TEXT + 40, "{}", text.len());
        assert!(text.ends_with("more"), "{text}");
        let a = alert(PathBuf::from("hook.txt"), "json");
        let body = a.body(&["one".into()], &[json!({"type": "kicked"})], 0);
        assert_eq!(body["source"], "openfilter");
        assert_eq!(body["text"], "one");
        assert_eq!(body["events"][0]["type"], "kicked");
    }

    /// A stand-in webhook on this machine: keeps the bodies it is sent and
    /// answers each with `status`.
    async fn webhook(status: u16) -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook/secret-part", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let kept = Arc::clone(&kept);
                tokio::spawn(async move {
                    let mut got = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let Ok(n) = stream.read(&mut buf).await else {
                            return;
                        };
                        if n == 0 {
                            return;
                        }
                        got.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&got).to_string();
                        let Some(head_end) = text.find("\r\n\r\n") else {
                            continue;
                        };
                        let length = text[..head_end]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        if got.len() >= head_end + 4 + length {
                            kept.lock().unwrap().push(text[head_end + 4..].to_string());
                            let answer = format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                            let _ = stream.write_all(answer.as_bytes()).await;
                            return;
                        }
                    }
                });
            }
        });
        (url, seen)
    }

    fn temp_file(name: &str, content: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "openfilter-alert-{name}-{}.txt",
            std::process::id()
        ));
        std::fs::write(&path, content).unwrap();
        path
    }

    #[tokio::test]
    async fn posts_what_it_wants_gathered_into_one_message() {
        let (url, seen) = webhook(204).await;
        let file = temp_file("post", &format!("{url}\n"));
        let a = alert(file.clone(), "json");
        let (tx, rx) = tokio::sync::broadcast::channel(16);
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(run(a, rx, async move {
            let _ = stopped.await;
        }));
        let stamp = |seq, event| Stamped {
            seq,
            unix: 1_797_297_000,
            event,
        };
        tx.send(stamp(
            1,
            Event::Kicked {
                session: 7,
                by: "owner".into(),
            },
        ))
        .unwrap();
        // Not one it asked for.
        tx.send(stamp(
            2,
            Event::Login {
                session: 8,
                ip: "198.51.100.4".parse().unwrap(),
                username: Some("alice".into()),
                device: None,
            },
        ))
        .unwrap();
        tx.send(stamp(3, Event::Reloaded { by: "owner".into() }))
            .unwrap();
        tx.send(stamp(
            4,
            Event::Kicked {
                session: 9,
                by: "helper".into(),
            },
        ))
        .unwrap();
        tokio::task::yield_now().await;
        // Stopping posts what is gathered.
        tokio::time::sleep(Duration::from_millis(100)).await;
        stop.send(()).unwrap();
        task.await.unwrap();
        let bodies = seen.lock().unwrap().clone();
        assert_eq!(bodies.len(), 1, "{bodies:?}");
        let body: Value = serde_json::from_str(&bodies[0]).unwrap();
        assert_eq!(
            body["text"],
            "Connection #7 kicked by owner\nConnection #9 kicked by helper"
        );
        assert_eq!(body["events"].as_array().unwrap().len(), 2);
        assert_eq!(body["events"][1]["seq"], 4);
        let _ = std::fs::remove_file(file);
    }

    #[tokio::test]
    async fn a_failed_post_says_why_without_the_address() {
        let (url, _) = webhook(404).await;
        let file = temp_file("refused", &url);
        let err = alert(file.clone(), "discord")
            .post(&["x".into()], &[], 0)
            .await
            .unwrap_err();
        assert_eq!(err, AlertError::Status(404));
        assert!(!err.to_string().contains("secret-part"));
        // Nobody listening.
        std::fs::write(&file, "http://127.0.0.1:1/hook/secret-part").unwrap();
        let err = alert(file.clone(), "discord")
            .post(&["x".into()], &[], 0)
            .await
            .unwrap_err();
        assert!(matches!(err, AlertError::Unreachable(_)), "{err:?}");
        assert!(!err.to_string().contains("secret-part"), "{err}");
        assert!(!err.to_string().contains("127.0.0.1"), "{err}");
        // Not an address it may use, and no file at all.
        std::fs::write(&file, "http://hooks.example/secret-part").unwrap();
        let err = alert(file.clone(), "discord")
            .post(&["x".into()], &[], 0)
            .await
            .unwrap_err();
        assert!(matches!(err, AlertError::BadUrl(_)));
        assert!(!err.to_string().contains("secret-part"));
        let _ = std::fs::remove_file(&file);
        let err = alert(file, "discord")
            .post(&["x".into()], &[], 0)
            .await
            .unwrap_err();
        assert!(matches!(err, AlertError::UrlFile(_)));
    }
}
