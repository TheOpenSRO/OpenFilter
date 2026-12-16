//! The game log: what happened in the game, kept on disk for weeks and
//! searched by character, account, kind, text and time. Trades, stall sales,
//! plus reached, levels, uniques, player kills, grants and the operators'
//! changes as the game server reports them, the server's refusals, GM
//! commands, characters entering the world and hand-outs.
//!
//! This module decides what is kept, which file a day is, and whether a line
//! answers a search. The program writes and reads the files.
//!
//! A day is a UTC day, `YYYY-MM-DD` (DECIDED: the filter carries no
//! time-zone database, and a file per day is easy to look through and to
//! delete by hand).

use serde::Deserialize;
use serde_json::Value;

/// The longest the log may be kept, in days.
pub const DAYS_MAX: u32 = 3650;
/// The most events one search answers.
pub const LIMIT_MAX: usize = 500;
/// The events one search answers when it does not say.
pub const LIMIT_DEFAULT: usize = 100;
/// The longest search text, name or kind list, in bytes.
pub const TEXT_MAX: usize = 128;

/// The event types the game log keeps.
pub const KEPT: [&str; 7] = [
    "game",
    "server",
    "gm_command",
    "character_entered",
    "handout",
    "silk_per_hour",
    "chat_game",
];

/// Whether events of type `kind` (as `/events` names it) go in the log.
pub fn kept(kind: &str) -> bool {
    KEPT.contains(&kind)
}

/// Days since 1970-01-01 to a civil date (proleptic Gregorian).
fn civil(days: i64) -> (i64, u32, u32) {
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d)
}

/// A civil date to days since 1970-01-01.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The UTC day of `unix`, as `YYYY-MM-DD`: the log's file name without
/// `.jsonl`.
pub fn day(unix: i64) -> String {
    let (y, m, d) = civil(unix.div_euclid(86_400));
    format!("{y:04}-{m:02}-{d:02}")
}

/// The start of a day `YYYY-MM-DD`, in Unix seconds; `None` when it is not
/// one.
pub fn day_start(day: &str) -> Option<i64> {
    let b = day.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let digits = |s: &str| -> Option<u32> {
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse().ok())
            .flatten()
    };
    let (y, m, d) = (digits(&day[..4])?, digits(&day[5..7])?, digits(&day[8..])?);
    if !(1..=12).contains(&m) || d == 0 {
        return None;
    }
    let start = days_from_civil(i64::from(y), m, d);
    // 2021-02-30 would land in March: refused.
    (civil(start) == (i64::from(y), m, d)).then_some(start * 86_400)
}

/// Where a search goes on from: the day's file and the line before which to
/// look. Written `YYYY-MM-DD:N`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    /// The day.
    pub day: String,
    /// Lines from this one on (counted from 0) were looked at already.
    pub line: usize,
}

impl Cursor {
    /// Reads `YYYY-MM-DD:N`.
    pub fn parse(text: &str) -> Option<Cursor> {
        let (day, line) = text.split_once(':')?;
        day_start(day)?;
        Some(Cursor {
            day: day.to_string(),
            line: line.parse().ok()?,
        })
    }
}

impl std::fmt::Display for Cursor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}", self.day, self.line)
    }
}

/// A search of the game log. Each part given must hold; none given finds
/// everything.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Query {
    /// A character the event names (a killer, a victim, a side of a trade,
    /// a buyer or seller, a party member...), without regard to case.
    #[serde(default)]
    pub character: Option<String>,
    /// An account the event names, without regard to case.
    #[serde(default)]
    pub account: Option<String>,
    /// Kinds, comma-separated: a game or server kind (`exchange_done`,
    /// `stall_sold`, `rule_refused`...) or an event type (`gm_command`,
    /// `character_entered`, `handout`, `silk_per_hour`, `game`, `server`).
    #[serde(default)]
    pub kind: Option<String>,
    /// Text anywhere in the event, without regard to case.
    #[serde(default)]
    pub q: Option<String>,
    /// From this time on, Unix seconds.
    #[serde(default)]
    pub from: Option<i64>,
    /// Up to this time, Unix seconds.
    #[serde(default)]
    pub to: Option<i64>,
    /// How many, newest first: at most [`LIMIT_MAX`].
    #[serde(default)]
    pub limit: Option<usize>,
    /// Where an earlier search stopped (its `next`).
    #[serde(default)]
    pub before: Option<String>,
}

fn names_in<'a>(value: &'a Value, keys: &[&str], out: &mut Vec<&'a str>) {
    match value {
        Value::Object(map) => {
            for (key, v) in map {
                if keys.contains(&key.as_str()) {
                    match v {
                        Value::String(s) => out.push(s),
                        Value::Array(list) => {
                            out.extend(list.iter().filter_map(Value::as_str));
                        }
                        _ => {}
                    }
                }
                names_in(v, keys, out);
            }
        }
        Value::Array(list) => list.iter().for_each(|v| names_in(v, keys, out)),
        _ => {}
    }
}

/// The characters an event names, wherever they are in it.
pub fn characters(event: &Value) -> Vec<&str> {
    let mut out = Vec::new();
    names_in(event, &["character", "party"], &mut out);
    out
}

/// The accounts an event names, wherever they are in it.
pub fn accounts(event: &Value) -> Vec<&str> {
    let mut out = Vec::new();
    names_in(event, &["account", "username", "accounts"], &mut out);
    out
}

fn blank(s: &Option<String>) -> Option<&str> {
    s.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

impl Query {
    /// Why it cannot be searched (`Ok` when it can).
    pub fn validate(&self) -> Result<(), String> {
        for (what, text) in [
            ("character", &self.character),
            ("account", &self.account),
            ("kind", &self.kind),
            ("q", &self.q),
        ] {
            if text
                .as_deref()
                .is_some_and(|t| t.len() > TEXT_MAX || t.chars().any(char::is_control))
            {
                return Err(format!("{what}: at most {TEXT_MAX} bytes, on one line"));
            }
        }
        if self.limit.is_some_and(|l| l == 0 || l > LIMIT_MAX) {
            return Err(format!("limit: 1 to {LIMIT_MAX}"));
        }
        if let (Some(from), Some(to)) = (self.from, self.to) {
            if from > to {
                return Err("from is after to".to_string());
            }
        }
        if let Some(before) = &self.before {
            if Cursor::parse(before).is_none() {
                return Err("before: as a search's next gives it, YYYY-MM-DD:N".to_string());
            }
        }
        Ok(())
    }

    /// How many to answer.
    pub fn limit(&self) -> usize {
        self.limit.unwrap_or(LIMIT_DEFAULT).min(LIMIT_MAX)
    }

    /// The day to start looking back from, and the line before which: the
    /// cursor's, or the end of `to`'s day (or `today`).
    pub fn start(&self, today: &str) -> Cursor {
        if let Some(cursor) = self.before.as_deref().and_then(Cursor::parse) {
            return cursor;
        }
        let day = self.to.map_or_else(|| today.to_string(), day);
        Cursor {
            day: if day.as_str() > today {
                today.to_string()
            } else {
                day
            },
            line: usize::MAX,
        }
    }

    /// Whether a day may hold an answer: not before `from`'s day.
    pub fn reaches(&self, day_name: &str) -> bool {
        self.from.is_none_or(|from| day_name >= day(from).as_str())
    }

    /// The event a line of the log holds, when it answers the search.
    pub fn answer(&self, line: &str) -> Option<Value> {
        if let Some(q) = blank(&self.q) {
            // On the raw line first: most lines are not wanted.
            if !line.to_lowercase().contains(&q.to_lowercase()) {
                return None;
            }
        }
        let event: Value = serde_json::from_str(line).ok()?;
        self.matches(&event).then_some(event)
    }

    /// Whether an event answers the search (the text aside, which
    /// [`Query::answer`] looks for in the line).
    pub fn matches(&self, event: &Value) -> bool {
        let unix = event["unix"].as_i64().unwrap_or(0);
        if self.from.is_some_and(|from| unix < from) || self.to.is_some_and(|to| unix > to) {
            return false;
        }
        if let Some(kinds) = blank(&self.kind) {
            let kind = event["kind"].as_str().unwrap_or_default();
            let kind_of = event["type"].as_str().unwrap_or_default();
            let hit = kinds
                .split(',')
                .map(str::trim)
                .filter(|k| !k.is_empty())
                .any(|k| k == kind_of || (!kind.is_empty() && k == kind));
            if !hit {
                return false;
            }
        }
        let named = |names: Vec<&str>, name: &str| {
            let name = name.to_lowercase();
            names.iter().any(|n| n.to_lowercase() == name)
        };
        if let Some(name) = blank(&self.character) {
            if !named(characters(event), name) {
                return false;
            }
        }
        if let Some(name) = blank(&self.account) {
            if !named(accounts(event), name) {
                return false;
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn days_are_utc_dates_and_back() {
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(-1), "1969-12-31");
        assert_eq!(day(951_782_400), "2000-02-29");
        assert_eq!(day(1_797_206_400), "2026-12-14");
        assert_eq!(day(1_797_206_399), "2026-12-13");
        assert_eq!(day_start("2026-12-14"), Some(1_797_206_400));
        assert_eq!(day_start("2000-02-29"), Some(951_782_400));
        for bad in [
            "2021-02-30",
            "2026-13-01",
            "2026-1-01",
            "x026-01-01",
            "2026-01-00",
            "",
        ] {
            assert_eq!(day_start(bad), None, "{bad}");
        }
        for unix in [0, 86_399, 86_400, 1_797_300_000, 4_102_444_800] {
            let start = day_start(&day(unix)).unwrap();
            assert!(start <= unix && unix < start + 86_400, "{unix}");
        }
    }

    #[test]
    fn a_cursor_is_a_day_and_a_line() {
        let c = Cursor::parse("2026-12-14:40").unwrap();
        assert_eq!(c.line, 40);
        assert_eq!(c.to_string(), "2026-12-14:40");
        assert!(Cursor::parse("2026-12-14").is_none());
        assert!(Cursor::parse("2026-12-32:1").is_none());
        assert!(Cursor::parse("../etc:1").is_none());
    }

    #[test]
    fn only_the_games_events_are_kept() {
        assert!(kept("game") && kept("gm_command") && kept("server"));
        assert!(!kept("session_opened") && !kept("login") && !kept("violation"));
    }

    fn trade() -> Value {
        json!({"seq": 9, "unix": 1_797_300_100, "type": "game", "kind": "exchange_done",
               "code": "exchange", "sides": [
                   {"character": "Aria", "account": "alice", "gold": 5, "items": []},
                   {"character": "Bram", "account": "bob", "gold": 0,
                    "items": [{"id": 1, "code": "ITEM_BLADE", "plus": 7}]}]})
    }

    #[test]
    fn a_search_finds_a_name_wherever_the_event_has_it() {
        let q = |s: Value| serde_json::from_value::<Query>(s).unwrap();
        let t = trade();
        assert!(q(json!({})).matches(&t));
        assert!(q(json!({"character": "bram"})).matches(&t));
        assert!(q(json!({"account": "ALICE"})).matches(&t));
        assert!(
            !q(json!({"character": "alice"})).matches(&t),
            "an account is not a character"
        );
        assert!(q(json!({"kind": "stall_sold, exchange_done"})).matches(&t));
        assert!(q(json!({"kind": "game"})).matches(&t));
        assert!(!q(json!({"kind": "plus_reached"})).matches(&t));
        assert!(!q(json!({"from": 1_797_300_101})).matches(&t));
        assert!(!q(json!({"to": 1_797_300_099})).matches(&t));
        let line = t.to_string();
        assert!(q(json!({"q": "item_blade"})).answer(&line).is_some());
        assert!(q(json!({"q": "nothing like it"})).answer(&line).is_none());
        assert!(q(json!({})).answer("{half a line").is_none());

        let gm = json!({"unix": 1, "type": "gm_command", "username": "staff1",
                        "character": "[GM]Ann", "line": "/loadmonster"});
        assert!(q(json!({"account": "staff1", "kind": "gm_command"})).matches(&gm));
        let kill = json!({"unix": 1, "type": "game", "kind": "unique_killed",
                          "killer": {"character": "Aria"}, "party": ["Aria", "Cid"]});
        assert!(q(json!({"character": "cid"})).matches(&kill));
        let paid = json!({"unix": 1, "type": "handout", "accounts": ["alice", "dan"]});
        assert!(q(json!({"account": "dan"})).matches(&paid));
    }

    #[test]
    fn a_search_is_checked_and_starts_where_it_should() {
        let q = |s: Value| serde_json::from_value::<Query>(s).unwrap();
        assert!(q(json!({"limit": 0})).validate().is_err());
        assert!(q(json!({"limit": 501})).validate().is_err());
        assert!(q(json!({"from": 5, "to": 4})).validate().is_err());
        assert!(q(json!({"before": "yesterday"})).validate().is_err());
        assert!(q(json!({"q": "a\nb"})).validate().is_err());
        assert!(serde_json::from_value::<Query>(json!({"who": "x"})).is_err());
        assert_eq!(q(json!({})).limit(), LIMIT_DEFAULT);

        let today = "2026-12-14";
        assert_eq!(
            q(json!({})).start(today),
            Cursor {
                day: today.into(),
                line: usize::MAX
            }
        );
        assert_eq!(
            q(json!({"to": 1_797_200_000})).start(today).day,
            "2026-12-13"
        );
        assert_eq!(q(json!({"to": 1_897_200_000})).start(today).day, today);
        assert_eq!(q(json!({"before": "2026-12-01:7"})).start(today).line, 7);
        let from = q(json!({"from": 1_797_200_000}));
        assert!(from.reaches("2026-12-13") && from.reaches(today));
        assert!(!from.reaches("2026-12-12"));
    }
}
