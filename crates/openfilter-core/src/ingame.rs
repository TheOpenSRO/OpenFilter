//! What the filter shows inside the game: a menu, and the windows its
//! entries open, as the documents OpenSRO's UI hook draws (OpenSRO round 949,
//! its `docs/CONTROL_API.md`, "The UI hook"). The server draws nothing of its
//! own there: it shows what a tool sends and reports what the player
//! pressed.
//!
//! Nothing here sends anything. A window is built from what the filter
//! already keeps (the rankings, the unique monsters, what is planned) and the
//! time it is given; who is sent it, and when, is the caller's.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::ranking::{Board, Rankings, Unique};

/// The menu entry and window of the unique monsters and what is coming up.
pub const STATUS: &str = "of.status";
/// The menu entry and window of the rankings.
pub const RANKINGS: &str = "of.rankings";
/// The start of every id the filter uses, so another tool's entries in the
/// same menu are told from its own.
pub const OWN: &str = "of.";
/// The button that asks for a window again.
pub const REFRESH: &str = "refresh";

/// The most characters a cell holds (the hook's `cell_chars`).
const CELL: usize = 64;
/// The rows of a board shown in the game. DECIDED: a window, not a page.
const TOP: usize = 10;
/// The most unique monsters and planned things listed.
const ROWS: usize = 60;

/// `[ingame]`: what the filter shows inside the game.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct InGame {
    /// Whether the filter puts a menu in the game at all.
    pub enabled: bool,
    /// The window of the unique monsters and what is coming up.
    pub status: bool,
    /// The window of the rankings and the player's own counts.
    pub rankings: bool,
}

impl Default for InGame {
    fn default() -> Self {
        InGame {
            enabled: false,
            status: true,
            rankings: true,
        }
    }
}

/// Something planned or running, for the list of what is coming up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Coming {
    /// Its name, as the operator wrote it.
    pub name: String,
    /// When it starts or started, in Unix seconds.
    pub at_unix: i64,
    /// Whether it runs now.
    pub running: bool,
    /// When it ends, when it runs and has an end.
    pub ends_unix: Option<i64>,
}

/// What a press asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Show {
    /// The unique monsters and what is coming up.
    Status,
    /// The rankings.
    Rankings,
}

impl Show {
    /// The window's id.
    pub fn window(self) -> &'static str {
        match self {
            Show::Status => STATUS,
            Show::Rankings => RANKINGS,
        }
    }
}

impl InGame {
    /// The filter's own entries of the menu, in order; none when it is off.
    pub fn entries(&self) -> Vec<Value> {
        let mut entries = Vec::new();
        if self.enabled && self.status {
            entries.push(json!({ "id": STATUS, "label": "Uniques and events" }));
        }
        if self.enabled && self.rankings {
            entries.push(json!({ "id": RANKINGS, "label": "Rankings" }));
        }
        entries
    }

    /// The whole menu to put up, given the one the server has: another
    /// tool's entries are kept, in their order, before the filter's own.
    /// `None` when the server already has exactly that.
    pub fn menu(&self, has: &[Value]) -> Option<Vec<Value>> {
        let mut want: Vec<Value> = has
            .iter()
            .filter(|e| !e["id"].as_str().is_some_and(|id| id.starts_with(OWN)))
            .cloned()
            .collect();
        want.extend(self.entries());
        (want != has).then_some(want)
    }

    /// What a picked menu entry opens.
    pub fn picked(&self, entry: &str) -> Option<Show> {
        match entry {
            STATUS if self.enabled && self.status => Some(Show::Status),
            RANKINGS if self.enabled && self.rankings => Some(Show::Rankings),
            _ => None,
        }
    }

    /// What a pressed button asks for: only "again", of a window of ours.
    pub fn pressed(&self, window: &str, button: &str) -> Option<Show> {
        (button == REFRESH).then(|| self.picked(window)).flatten()
    }
}

/// Text as the hook takes it in a cell or a label: no control character, no
/// bidirectional override or isolate, no line or paragraph separator, at
/// most `most` characters; `-` when nothing is left.
fn plain(text: &str, most: usize) -> String {
    let kept: String = text
        .chars()
        .filter(|c| {
            !c.is_control()
                && !matches!(
                    *c,
                    '\u{061C}'
                        | '\u{200E}'
                        | '\u{200F}'
                        | '\u{2028}'
                        | '\u{2029}'
                        | '\u{202A}'..='\u{202E}'
                        | '\u{2066}'..='\u{2069}'
                )
        })
        .take(most)
        .collect();
    let kept = kept.trim();
    if kept.is_empty() {
        "-".to_string()
    } else {
        kept.to_string()
    }
}

/// A length of time in a few words: `45s`, `12m`, `3h 05m`, `2d 4h`.
pub fn span(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h {:02}m", secs / 3600, secs % 3600 / 60),
        _ => format!("{}d {}h", secs / 86_400, secs % 86_400 / 3600),
    }
}

fn ago(then: u64, now: u64) -> String {
    if then == 0 {
        "-".to_string()
    } else {
        format!("{} ago", span(now.saturating_sub(then)))
    }
}

fn again() -> Value {
    json!({ "kind": "buttons", "buttons": [{ "id": REFRESH, "label": "Refresh" }] })
}

/// The window of the unique monsters and of what is coming up, at `now`.
pub fn status_window(uniques: &[&Unique], coming: &[Coming], now: u64) -> Value {
    let unique_rows: Vec<Value> = uniques
        .iter()
        .take(ROWS)
        .map(|u| {
            let name = if u.name.is_empty() { &u.code } else { &u.name };
            let state = match u.alive.len() {
                0 if u.killed_unix == 0 && u.spawned_unix == 0 => "-".to_string(),
                0 => "dead".to_string(),
                1 => format!("alive, {}", span(now.saturating_sub(u.spawned_unix))),
                n => format!("alive, {n} of them"),
            };
            json!([
                plain(name, CELL),
                state,
                plain(&u.zone, CELL),
                ago(u.killed_unix, now),
                plain(&u.killer, CELL),
            ])
        })
        .collect();
    let unique_blocks = if unique_rows.is_empty() {
        json!([{ "kind": "text", "text": "No unique monster has been seen yet." }])
    } else {
        json!([{ "kind": "table",
                 "columns": ["Unique", "Now", "Where", "Last killed", "By"],
                 "rows": unique_rows }])
    };

    let mut planned: Vec<&Coming> = coming.iter().collect();
    planned.sort_by_key(|c| (!c.running, c.at_unix));
    let coming_rows: Vec<Value> = planned
        .iter()
        .take(ROWS)
        .map(|c| {
            let when = match (c.running, c.ends_unix) {
                (true, Some(ends)) => {
                    format!("now, {} left", span(left(ends, now)))
                }
                (true, None) => "now".to_string(),
                (false, _) => format!("in {}", span(left(c.at_unix, now))),
            };
            json!([when, plain(&c.name, CELL)])
        })
        .collect();
    let coming_blocks = if coming_rows.is_empty() {
        json!([{ "kind": "text", "text": "Nothing is planned." }])
    } else {
        json!([{ "kind": "table", "columns": ["When", "What"], "rows": coming_rows }])
    };

    json!({
        "title": "Uniques and events",
        "blocks": [
            { "kind": "tabs", "tabs": [
                { "label": "Uniques", "blocks": unique_blocks },
                { "label": "Coming up", "blocks": coming_blocks },
            ]},
            again(),
        ],
    })
}

fn left(until: i64, now: u64) -> u64 {
    u64::try_from(until).unwrap_or(0).saturating_sub(now)
}

/// The boards with a page of their own in the game, with the page's label
/// and the header of its count. The hook takes six tabs; deaths are in the
/// player's own counts only.
const PAGES: [(Board, &str, &str); 6] = [
    (Board::Uniques, "Uniques", "Kills"),
    (Board::Kills, "PvP", "Kills"),
    (Board::JobKills, "Job", "Kills"),
    (Board::GuildWarKills, "Guild war", "Kills"),
    (Board::Plus, "Plus", "Highest"),
    (Board::Sales, "Stall", "Gold"),
];

/// A number with its thousands apart: `84,500,000`.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(d);
    }
    out
}

/// The window of the rankings, for the character `me`: its own counts and
/// places first, then the first rows of each board.
pub fn rankings_window(rankings: &Rankings, me: &str) -> Value {
    let mine: Vec<Value> = [
        (Board::Uniques, "Unique monsters killed"),
        (Board::Kills, "Players killed"),
        (Board::JobKills, "In the job war"),
        (Board::GuildWarKills, "In a guild war"),
        (Board::Deaths, "Killed by a player"),
        (Board::Plus, "Highest plus"),
        (Board::Sales, "Gold from your stall"),
    ]
    .into_iter()
    .map(|(board, label)| {
        let count = rankings.get(me).map_or(0, |t| board.value(t));
        let place = rankings
            .place(board, me)
            .map_or_else(|| "-".to_string(), |p| format!("#{p}"));
        json!([label, grouped(count), place])
    })
    .collect();

    let tabs: Vec<Value> = PAGES
        .into_iter()
        .map(|(board, label, header)| {
            let rows: Vec<Value> = rankings
                .top(board, TOP)
                .into_iter()
                .enumerate()
                .map(|(i, t)| {
                    json!([
                        (i + 1).to_string(),
                        plain(&t.character, CELL),
                        grouped(board.value(t)),
                    ])
                })
                .collect();
            let blocks = if rows.is_empty() {
                json!([{ "kind": "text", "text": "Nobody is on this board yet." }])
            } else {
                json!([{ "kind": "table", "columns": ["#", "Character", header], "rows": rows }])
            };
            json!({ "label": label, "blocks": blocks })
        })
        .collect();

    json!({
        "title": "Rankings",
        "blocks": [
            { "kind": "table", "columns": ["You", "Count", "Place"], "rows": mine },
            { "kind": "tabs", "tabs": tabs },
            again(),
        ],
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn on() -> InGame {
        InGame {
            enabled: true,
            ..InGame::default()
        }
    }

    #[test]
    fn off_by_default_and_then_shows_nothing() {
        let off = InGame::default();
        assert!(!off.enabled);
        assert!(off.entries().is_empty());
        assert_eq!(off.picked(STATUS), None);
        assert_eq!(off.pressed(RANKINGS, REFRESH), None);
    }

    #[test]
    fn the_menu_keeps_another_tools_entries_and_is_left_alone_when_right() {
        let config = on();
        let theirs = json!({ "id": "shop", "label": "Shop" });
        let stale = json!({ "id": "of.old", "label": "Gone" });
        let want = config.menu(&[theirs.clone(), stale]).unwrap();
        assert_eq!(want.len(), 3);
        assert_eq!(want[0], theirs);
        assert_eq!(want[1]["id"], STATUS);
        assert_eq!(want[2]["id"], RANKINGS);
        // Asked again with what it put up: nothing to do.
        assert_eq!(config.menu(&want), None);
        // Turned off, its own entries go and the other tool's stay.
        assert_eq!(InGame::default().menu(&want), Some(vec![theirs.clone()]));
        assert_eq!(InGame::default().menu(&[theirs]), None);
    }

    #[test]
    fn a_window_turned_off_is_not_in_the_menu_and_does_not_open() {
        let config = InGame {
            rankings: false,
            ..on()
        };
        assert_eq!(config.entries().len(), 1);
        assert_eq!(config.picked(RANKINGS), None);
        assert_eq!(config.picked(STATUS), Some(Show::Status));
        assert_eq!(config.pressed(STATUS, REFRESH), Some(Show::Status));
        assert_eq!(config.pressed(STATUS, "other"), None);
        assert_eq!(config.picked("shop"), None);
    }

    #[test]
    fn spans_read_as_a_person_would_say_them() {
        assert_eq!(span(45), "45s");
        assert_eq!(span(12 * 60 + 5), "12m");
        assert_eq!(span(3 * 3600 + 5 * 60), "3h 05m");
        assert_eq!(span(2 * 86_400 + 4 * 3600), "2d 4h");
        assert_eq!(grouped(84_500_000), "84,500,000");
        assert_eq!(grouped(999), "999");
    }

    #[test]
    fn text_is_made_plain_for_the_hook() {
        assert_eq!(plain("Ti\u{202E}ger\n", 64), "Tiger");
        assert_eq!(plain("\u{2066}", 64), "-");
        assert_eq!(plain("abcdef", 3), "abc");
    }

    fn fields(pairs: &[(&str, Value)]) -> BTreeMap<String, Value> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect()
    }

    #[test]
    fn the_status_window_lists_uniques_and_what_is_coming() {
        let mut r = Rankings::default();
        let tiger = json!({ "code": "MOB_CH_TIGERWOMAN", "name": "Tiger Girl", "id": 9 });
        r.count(
            "unique_spawned",
            "spawn",
            &fields(&[("monster", tiger.clone()), ("zone", json!("jangan"))]),
            1000,
        );
        let coming = [
            Coming {
                name: "Vote reminder".into(),
                at_unix: 1900,
                running: false,
                ends_unix: None,
            },
            Coming {
                name: "Double experience".into(),
                at_unix: 500,
                running: true,
                ends_unix: Some(1000 + 7200),
            },
        ];
        let w = status_window(&r.uniques(), &coming, 1600);
        assert_eq!(w["title"], "Uniques and events");
        let tabs = &w["blocks"][0]["tabs"];
        let row = &tabs[0]["blocks"][0]["rows"][0];
        assert_eq!(row[0], "Tiger Girl");
        assert_eq!(row[1], "alive, 10m");
        assert_eq!(row[3], "-");
        // What runs now is first.
        let rows = &tabs[1]["blocks"][0]["rows"];
        assert_eq!(rows[0], json!(["now, 1h 50m left", "Double experience"]));
        assert_eq!(rows[1], json!(["in 5m", "Vote reminder"]));
        assert_eq!(w["blocks"][1]["buttons"][0]["id"], REFRESH);

        // With nothing known, each page says so rather than being empty.
        let w = status_window(&[], &[], 1600);
        assert_eq!(w["blocks"][0]["tabs"][0]["blocks"][0]["kind"], "text");
        assert_eq!(w["blocks"][0]["tabs"][1]["blocks"][0]["kind"], "text");
    }

    #[test]
    fn the_rankings_window_shows_the_players_own_counts_and_each_board() {
        let mut r = Rankings::default();
        let kill = |killer: &str, victim: &str| {
            fields(&[
                ("killer", json!({ "character": killer, "account": "a" })),
                ("victim", json!({ "character": victim, "account": "b" })),
            ])
        };
        r.count("pvp_kill", "murder", &kill("Aria", "Bram"), 10);
        r.count("pvp_kill", "murder", &kill("Aria", "Cato"), 11);
        r.count("pvp_kill", "murder", &kill("Bram", "Aria"), 12);
        let w = rankings_window(&r, "Aria");
        assert_eq!(
            w["blocks"][0]["rows"][1],
            json!(["Players killed", "2", "#1"])
        );
        assert_eq!(
            w["blocks"][0]["rows"][4],
            json!(["Killed by a player", "1", "#2"])
        );
        let tabs = w["blocks"][1]["tabs"].as_array().unwrap();
        assert_eq!(tabs.len(), 6);
        assert_eq!(tabs[1]["label"], "PvP");
        assert_eq!(tabs[1]["blocks"][0]["rows"][0], json!(["1", "Aria", "2"]));
        assert_eq!(tabs[1]["blocks"][0]["rows"][1], json!(["2", "Bram", "1"]));
        // A board nobody is on says so.
        assert_eq!(tabs[0]["blocks"][0]["kind"], "text");
        // Someone never counted has no place.
        let w = rankings_window(&r, "Nobody");
        assert_eq!(
            w["blocks"][0]["rows"][1],
            json!(["Players killed", "0", "-"])
        );
    }

    #[test]
    fn a_full_window_stays_inside_the_hooks_limits() {
        let mut r = Rankings::default();
        for i in 0..300u32 {
            let name = format!("Character_With_A_Long_Name_{i:04}");
            r.count(
                "pvp_kill",
                "murder",
                &fields(&[
                    ("killer", json!({ "character": name, "account": "a" })),
                    ("victim", json!({ "character": "Target", "account": "b" })),
                ]),
                u64::from(i),
            );
            r.count(
                "unique_spawned",
                "spawn",
                &fields(&[
                    ("monster", json!({ "code": format!("MOB_{i}"), "id": i })),
                    ("zone", json!("a_zone_with_quite_a_long_name")),
                ]),
                u64::from(i),
            );
        }
        let coming: Vec<Coming> = (0..300)
            .map(|i| Coming {
                name: format!("A plan with a long name, number {i}"),
                at_unix: 5000 + i,
                running: false,
                ends_unix: None,
            })
            .collect();
        for w in [
            status_window(&r.uniques(), &coming, 400),
            rankings_window(&r, "Target"),
        ] {
            // OpenSRO round 949's `document_bytes`, `title_chars`,
            // `table_rows` and `tabs`.
            assert!(w.to_string().len() <= 16_384, "{}", w.to_string().len());
            assert!(w["title"].as_str().unwrap().chars().count() <= 48);
            let mut tables = Vec::new();
            for b in w["blocks"].as_array().unwrap() {
                if b["kind"] == "tabs" {
                    let tabs = b["tabs"].as_array().unwrap();
                    assert!(tabs.len() <= 6);
                    for t in tabs {
                        tables.extend(t["blocks"].as_array().unwrap().iter());
                    }
                } else {
                    tables.push(b);
                }
            }
            for t in tables.iter().filter(|t| t["kind"] == "table") {
                assert!(t["rows"].as_array().unwrap().len() <= 200);
                assert!(t["columns"].as_array().unwrap().len() <= 8);
            }
        }
    }
}
