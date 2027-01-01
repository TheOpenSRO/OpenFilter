//! What the filter shows inside the game: a menu, and the windows its
//! entries open, as the documents TrueSRO's UI hook draws (TrueSRO round 949,
//! its `docs/CONTROL_API.md`, "The UI hook"). The server draws nothing of its
//! own there: it shows what a tool sends and reports what the player
//! pressed.
//!
//! Nothing here sends anything. A window is built from what the filter
//! already keeps (the rankings, the unique monsters, what is planned) and the
//! time it is given; who is sent it, and when, is the caller's.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::chatgame::{Game, Kind, Play};
use crate::ranking::{Board, Rankings, Unique};

/// The menu entry and window of the unique monsters and what is coming up.
pub const STATUS: &str = "of.status";
/// The menu entry and window of the rankings.
pub const RANKINGS: &str = "of.rankings";
/// The menu entry and window of the titles a player may wear.
pub const TITLES: &str = "of.titles";
/// The menu entry and window of the name change.
pub const RENAME: &str = "of.rename";
/// Menu entry for scheduled and active chat games.
pub const EVENTS: &str = "of.events";
/// The menu entry that dresses the player. It opens no window: the game's
/// client draws it as a button of its own (TrueSRO round 1181).
pub const AUTO_EQUIP: &str = "of.autoequip";
/// Window reached from the unique tracker.
pub const HISTORY: &str = "of.history";
/// The button that puts the picked title on.
pub const WEAR: &str = "wear";
/// The button that takes a title of the filter's off.
pub const TAKE_OFF: &str = "off";
/// The button that asks for the name typed.
pub const CHANGE: &str = "change";
/// The list of titles, and the input of the new name.
const PICK: &str = "title";
const NAME: &str = "name";
/// The most titles an operator may offer. DECIDED: they are one list in a
/// window.
pub const TITLES_MAX: usize = 50;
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
    /// Event register, including one-click entry to live lotteries.
    pub event_register: bool,
    /// `[[ingame.title]]`: the titles players may wear, each for what it
    /// asks. With none there is no Titles window.
    #[serde(rename = "title")]
    pub titles: Vec<Title>,
    /// `[ingame.rename]`: a new name for a price. Off at price 0.
    pub rename: Rename,
    /// `[ingame.auto_equip]`: a button that dresses the player. Off unless
    /// turned on.
    pub auto_equip: AutoEquip,
}

/// What the auto-equip button gives. The game server picks the pieces: the
/// best Seal gear the character may wear, of the kinds it already wears.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct AutoEquip {
    /// Whether players have the button.
    pub enabled: bool,
    /// Whether gear it gave is also replaced by better gear after a
    /// teleport.
    pub on_teleport: bool,
    /// The pieces' plus.
    pub plus: u32,
    /// Their white stats, in percent of the range.
    pub stats: u32,
    /// The Seal: `star`, `moon` or `sun`.
    pub grade: String,
    /// How many degrees under the level cap's highest the best piece is.
    pub below_top: u32,
    /// Whether European characters also get a cleric rod in the bag.
    pub cleric_rod: bool,
}

/// A title a player may put on: the game's custom title, with this text.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Title {
    /// The text on the name plate: 1 to 20 letters, digits and single
    /// spaces (the game's custom title holds 20).
    pub text: String,
    /// The count it is earned by; left out, everyone may wear it.
    #[serde(default)]
    pub board: Option<Board>,
    /// How much of that count it takes.
    #[serde(default)]
    pub needs: u64,
}

/// What a new name costs.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rename {
    /// The price; 0 (the default) offers no name change.
    pub price: u32,
    /// The balance it is taken from: `silk`, `gift` or `point`.
    pub balance: String,
}

impl Default for Rename {
    fn default() -> Self {
        Rename {
            price: 0,
            balance: "silk".to_string(),
        }
    }
}

impl Default for AutoEquip {
    fn default() -> Self {
        AutoEquip {
            enabled: false,
            on_teleport: true,
            plus: 5,
            stats: 80,
            grade: "star".to_string(),
            below_top: 1,
            cleric_rod: true,
        }
    }
}

impl AutoEquip {
    /// The request that dresses a character: every slot, or with `upgrade`
    /// only the pieces an earlier one gave, when there are better ones.
    pub fn request(&self, upgrade: bool) -> Value {
        json!({
            "mode": if upgrade { "upgrade" } else { "all" },
            "plus": self.plus,
            "stats": self.stats,
            "grade": self.grade,
            "below_top": self.below_top,
            "cleric_rod": self.cleric_rod,
        })
    }

    /// What to tell the player when the game server did it, given its
    /// answer; `None` when there is nothing to say.
    pub fn done(&self, upgrade: bool, answer: &Value) -> Option<&'static str> {
        let some = |list: &str| answer[list].as_array().is_some_and(|l| !l.is_empty());
        match (some("worn") || some("bag"), upgrade) {
            (true, false) => Some("Auto-equip: you have new gear."),
            (true, true) => Some("Auto-equip: your gear was upgraded."),
            (false, false) => Some("You already have the best auto-equip gear for your level."),
            (false, true) => None,
        }
    }

    /// What to tell the player when the game server refused with `code`.
    pub fn refused(&self, code: &str) -> &'static str {
        match code {
            "no_room" => "Make room in your bag first: what you wear now goes there.",
            "trading" => "Auto-equip does not work during a trade.",
            "stall_open" => "Close your stall first.",
            "suit_change" => "Wait until your job suit is changed.",
            _ => "Auto-equip does not work right now.",
        }
    }
}

impl Default for InGame {
    fn default() -> Self {
        InGame {
            enabled: false,
            status: true,
            rankings: true,
            event_register: true,
            titles: Vec::new(),
            rename: Rename::default(),
            auto_equip: AutoEquip::default(),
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
    /// Active game and upcoming games.
    Events,
    /// Recent unique monster deaths.
    History(usize),
    /// The rankings.
    Rankings,
    /// The titles.
    Titles,
    /// The name change.
    Rename,
}

/// What a player asked for with a pick or a press.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask {
    /// A window, shown or shown again.
    Show(Show),
    /// Enter the specific draw displayed in the player's window.
    Enter(u64),
    /// To wear the title at this place in `[[ingame.title]]`.
    Wear(usize),
    /// To take the filter's title off.
    TakeOff,
    /// This new name.
    Rename(String),
    /// To be dressed.
    AutoEquip,
}

impl Show {
    /// The window's id.
    pub fn window(self) -> &'static str {
        match self {
            Show::Status => STATUS,
            Show::History(_) => HISTORY,
            Show::Events => EVENTS,
            Show::Rankings => RANKINGS,
            Show::Titles => TITLES,
            Show::Rename => RENAME,
        }
    }
}

impl InGame {
    /// The filter's own entries of the menu, in order; none when it is off.
    pub fn entries(&self) -> Vec<Value> {
        let mut entries = Vec::new();
        if self.enabled && self.auto_equip.enabled {
            entries.push(json!({ "id": AUTO_EQUIP, "label": "Auto-equip" }));
        }
        if self.enabled && self.status {
            entries.push(json!({ "id": STATUS, "label": "Uniques and events" }));
        }
        if self.enabled && self.rankings {
            entries.push(json!({ "id": RANKINGS, "label": "Rankings" }));
        }
        if self.enabled && self.event_register {
            entries.push(json!({"id":EVENTS,"label":"Event register"}));
        }
        if self.enabled && !self.titles.is_empty() {
            entries.push(json!({ "id": TITLES, "label": "Titles" }));
        }
        if self.enabled && self.rename.price > 0 {
            entries.push(json!({ "id": RENAME, "label": "Change name" }));
        }
        entries
    }

    /// The whole menu to put up, given the one the server has: another
    /// tool's entries are kept, in their order, before the filter's own.
    /// `None` when the server already has exactly that.
    pub fn menu(&self, has: &[Value]) -> Option<Vec<Value>> {
        self.menu_for_server(has, false)
    }

    /// Include the per-character limit only when the server advertises it.
    /// Older servers reject unknown fields on menu entries.
    pub fn menu_for_server(
        &self,
        has: &[Value],
        auto_equip_visibility: bool,
    ) -> Option<Vec<Value>> {
        let mut want: Vec<Value> = has
            .iter()
            .filter(|e| !e["id"].as_str().is_some_and(|id| id.starts_with(OWN)))
            .cloned()
            .collect();
        for mut entry in self.entries() {
            if auto_equip_visibility && entry["id"] == AUTO_EQUIP {
                let gear = &self.auto_equip;
                entry["auto_equip"] = json!({
                    "grade":gear.grade, "below_top":gear.below_top,
                    "plus":gear.plus, "cleric_rod":gear.cleric_rod
                });
            }
            want.push(entry);
        }
        (want != has).then_some(want)
    }

    /// What a picked menu entry asks for.
    pub fn asked(&self, entry: &str) -> Option<Ask> {
        if entry == AUTO_EQUIP {
            return (self.enabled && self.auto_equip.enabled).then_some(Ask::AutoEquip);
        }
        self.picked(entry).map(Ask::Show)
    }

    /// What a picked menu entry opens.
    pub fn picked(&self, entry: &str) -> Option<Show> {
        match entry {
            STATUS if self.enabled && self.status => Some(Show::Status),
            EVENTS if self.enabled && self.event_register => Some(Show::Events),
            RANKINGS if self.enabled && self.rankings => Some(Show::Rankings),
            TITLES if self.enabled && !self.titles.is_empty() => Some(Show::Titles),
            RENAME if self.enabled && self.rename.price > 0 => Some(Show::Rename),
            _ => None,
        }
    }

    /// What a pressed button asks for, in a window of ours that is on, with
    /// what the window's inputs held and the rows picked.
    pub fn pressed(
        &self,
        window: &str,
        button: &str,
        inputs: &BTreeMap<String, String>,
        picks: &BTreeMap<String, u64>,
    ) -> Option<Ask> {
        let show = if window == HISTORY && self.enabled && self.status {
            Show::History(0)
        } else {
            self.picked(window)?
        };
        Some(match (show, button) {
            (_, REFRESH) => Ask::Show(show),
            (Show::Status, "history") => Ask::Show(Show::History(0)),
            (Show::History(_), id) => {
                let page: usize = id.strip_prefix("page.")?.parse().ok()?;
                if page >= crate::ranking::HISTORY_MAX.div_ceil(TOP) {
                    return None;
                }
                Ask::Show(Show::History(page))
            }
            (Show::Events, id) => Ask::Enter(id.strip_prefix("join.")?.parse().ok()?),
            (Show::Titles, WEAR) => match picks
                .get(PICK)
                .and_then(|row| usize::try_from(*row).ok())
                .filter(|row| *row < self.titles.len())
            {
                Some(row) => Ask::Wear(row),
                // Nothing picked: the window again.
                None => Ask::Show(show),
            },
            (Show::Titles, TAKE_OFF) => Ask::TakeOff,
            (Show::Rename, CHANGE) => {
                Ask::Rename(inputs.get(NAME).map_or("", |n| n.trim()).to_string())
            }
            _ => return None,
        })
    }

    /// Checks `[ingame]`: each title's text is one the game's custom title
    /// takes, used once, and names what earns it; the price has a balance.
    pub fn validate(&self) -> Result<(), String> {
        if self.titles.len() > TITLES_MAX {
            return Err(format!("at most {TITLES_MAX} titles"));
        }
        for (i, t) in self.titles.iter().enumerate() {
            let text = &t.text;
            let fits = (1..=20).contains(&text.chars().count())
                && text.chars().all(|c| c.is_ascii_alphanumeric() || c == ' ')
                && !text.starts_with(' ')
                && !text.ends_with(' ')
                && !text.contains("  ");
            if !fits {
                return Err(format!(
                    "title {text:?}: 1 to 20 letters, digits and single spaces"
                ));
            }
            if self.titles[..i]
                .iter()
                .any(|o| o.text.eq_ignore_ascii_case(text))
            {
                return Err(format!("title {text:?} is there twice"));
            }
            if t.board.is_some() != (t.needs > 0) {
                return Err(format!(
                    "title {text:?}: give both `board` and `needs`, or neither (anyone may wear it)"
                ));
            }
        }
        if !matches!(self.rename.balance.as_str(), "silk" | "gift" | "point") {
            return Err("rename: balance is \"silk\", \"gift\" or \"point\"".to_string());
        }
        let gear = &self.auto_equip;
        if gear.plus > 250 || gear.stats > 100 || gear.below_top > 20 {
            return Err(
                "auto_equip: plus 0 to 250, stats 0 to 100 (percent), below_top 0 to 20"
                    .to_string(),
            );
        }
        if !matches!(gear.grade.as_str(), "star" | "moon" | "sun") {
            return Err("auto_equip: grade is \"star\", \"moon\" or \"sun\"".to_string());
        }
        if self.rename.price > 1_000_000 {
            return Err("rename: a price of at most 1,000,000".to_string());
        }
        Ok(())
    }

    /// Whether `text` is one of the titles offered.
    pub fn is_title(&self, text: &str) -> bool {
        self.titles.iter().any(|t| t.text == text)
    }

    /// Whether the character `me` may wear the title at `row`.
    pub fn earned(&self, row: usize, rankings: &Rankings, me: &str) -> bool {
        self.titles.get(row).is_some_and(|t| match t.board {
            Some(board) => rankings.get(me).map_or(0, |tally| board.value(tally)) >= t.needs,
            None => true,
        })
    }

    /// The window of the titles, for the character `me`, under `note` (what
    /// just happened, or empty).
    pub fn titles_window(&self, rankings: &Rankings, me: &str, note: &str) -> Value {
        let items: Vec<Value> = self
            .titles
            .iter()
            .map(|t| {
                let line = match t.board {
                    None => format!("{}: for everyone", t.text),
                    Some(board) => {
                        let has = rankings.get(me).map_or(0, |tally| board.value(tally));
                        let what = match board {
                            Board::Uniques => "unique monsters killed",
                            Board::Kills => "players killed",
                            Board::JobKills => "kills in the job war",
                            Board::GuildWarKills => "kills in a guild war",
                            Board::Deaths => "deaths to a player",
                            Board::Plus => "as the highest plus",
                            Board::Sales => "gold from your stall",
                        };
                        if has >= t.needs {
                            format!("{}: earned ({} {what})", t.text, grouped(t.needs))
                        } else {
                            format!(
                                "{}: {} {what}, you have {}",
                                t.text,
                                grouped(t.needs),
                                grouped(has)
                            )
                        }
                    }
                };
                json!(plain(&line, CELL))
            })
            .collect();
        let intro = "Pick a title you have earned and press Wear. It shows beside your name.";
        let text = if note.is_empty() {
            intro.to_string()
        } else {
            format!("{}\n{intro}", plain(note, 300))
        };
        json!({
            "title": "Titles",
            "blocks": [
                { "kind": "text", "text": text },
                { "kind": "list", "id": PICK, "items": items },
                { "kind": "buttons", "buttons": [
                    { "id": WEAR, "label": "Wear" },
                    { "id": TAKE_OFF, "label": "Take it off" },
                    { "id": REFRESH, "label": "Refresh" },
                ]},
            ],
        })
    }

    /// The window of the name change, under `note` (why the last try did
    /// not go through, or empty).
    pub fn rename_window(&self, note: &str) -> Value {
        let balance = match self.rename.balance.as_str() {
            "gift" => "gift silk",
            "point" => "silk points",
            _ => "silk",
        };
        let terms = format!(
            "A new name costs {} {balance}. You are disconnected and log in again under the \
             new name. The old name cannot be taken again, by you or anyone.",
            grouped(u64::from(self.rename.price))
        );
        let text = if note.is_empty() {
            terms
        } else {
            format!("{}\n{terms}", plain(note, 300))
        };
        json!({
            "title": "Change name",
            "blocks": [
                { "kind": "text", "text": text },
                { "kind": "input", "id": NAME, "label": "New name", "max": 12 },
                { "kind": "buttons", "buttons": [{ "id": CHANGE, "label": "Change my name" }] },
            ],
        })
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
            { "kind":"buttons","buttons":[{"id":REFRESH,"label":"Refresh"},{"id":"history","label":"Kill history"}] },
        ],
    })
}

/// The newest deaths first. Keep even a full page of four-byte characters
/// inside the 16 KiB UI hook document limit.
pub fn history_window(rankings: &Rankings, now: u64, page: usize) -> Value {
    let pages = rankings.history().count().div_ceil(TOP).max(1);
    let page = page.min(pages - 1);
    let rows: Vec<Value> = rankings
        .history()
        .skip(page * TOP)
        .take(TOP)
        .map(|h| {
            json!([
                ago(h.killed_unix, now),
                plain(&h.monster, CELL),
                plain(&h.zone, CELL),
                plain(&h.killer, CELL),
                if h.party_kill {
                    "Party"
                } else if h.killer.is_empty() {
                    "-"
                } else {
                    "Solo"
                }
            ])
        })
        .collect();
    let table = if rows.is_empty() {
        json!({"kind":"text","text":"No unique deaths recorded yet."})
    } else {
        json!({"kind":"table","columns":["When","Unique","Where","Killer","Credit"],"rows":rows})
    };
    let mut buttons = vec![json!({"id":REFRESH,"label":"Latest"})];
    if page > 0 {
        buttons.push(json!({"id":format!("page.{}",page-1),"label":"Newer"}));
    }
    if page + 1 < pages {
        buttons.push(json!({"id":format!("page.{}",page+1),"label":"Older"}));
    }
    json!({"title":format!("Unique kill history ({}/{pages})",page+1),"blocks":[table,{"kind":"buttons","buttons":buttons}]})
}

fn game_label(game: &Game) -> &'static str {
    match game.game {
        Kind::Trivia { .. } => "Trivia",
        Kind::Number { .. } => "Guess the number",
        Kind::Lottery { .. } => "Lottery",
    }
}

/// The active game, the player's own registration and the next ten starts.
/// Render only public fields. Neither operator data nor accepted answers
/// are part of a player's window.
pub fn event_window(
    play: Option<&Play>,
    upcoming: &[(i64, &Game)],
    account: Option<&str>,
    now: u64,
    note: &str,
) -> Value {
    let mut blocks = Vec::new();
    let mut buttons = vec![json!({"id":REFRESH,"label":"Refresh"})];
    if !note.is_empty() {
        blocks.push(json!({"kind":"text","text":plain(note,180)}));
    }
    if let Some(p) = play {
        let game = p.game();
        let remaining = left(p.ends_unix, now);
        let title = format!("{}  |  {}", plain(&p.name, CELL), game_label(game));
        let mut lines = vec![title];
        if p.over {
            lines.push("Event ended.".into());
        } else if p.pause {
            lines.push(format!("Next round in {}.", span(remaining)));
        } else if remaining == 0 {
            lines.push("Round closed. Refresh for the result.".into());
        } else if let Kind::Lottery { winners, .. } = game.game {
            lines.push(format!(
                "{} left  |  Entries: {}  |  Winners: {winners}",
                span(remaining),
                p.entrants
            ));
            if account.is_none_or(str::is_empty) {
                lines.push("Enter through public chat.".into());
            } else if account.is_some_and(|a| p.registered(a)) {
                lines.push("Your account is registered.".into());
            } else {
                lines.push("One entry per account and device or address.".into());
                buttons.push(json!({"id":format!("join.{}",p.run),"label":"Enter draw"}));
            }
        } else {
            lines.push(format!(
                "Round {} of {}  |  {} left",
                p.round,
                p.rounds,
                span(remaining)
            ));
            if let Some(q) = &p.asked {
                lines.push(plain(q, 300));
            }
            lines.push("Answer in public chat.".into());
        }
        let prize = game.prize.words();
        if !prize.is_empty() {
            lines.push(format!("Prize: {}", plain(&prize, 100)));
        }
        blocks.push(json!({"kind":"text","text":lines.join("\n")}));
        if let Some(w) = p.winners.last() {
            let names = p
                .winners
                .iter()
                .rev()
                .take(5)
                .map(|w| plain(&w.character, CELL))
                .collect::<Vec<_>>();
            let label = if w.round == 0 {
                "Winners"
            } else {
                "Recent winners"
            };
            blocks.push(json!({"kind":"text","text":format!("{label}: {}",names.join(", "))}));
        }
    } else {
        blocks.push(json!({"kind":"text","text":"No chat game is running."}));
    }
    blocks.push(json!({"kind":"buttons","buttons":buttons}));
    let mut next = upcoming.to_vec();
    next.sort_by_key(|(at, _)| *at);
    let rows: Vec<Value> = next
        .iter()
        .take(TOP)
        .map(|(at, g)| {
            json!([
                span(left(*at, now)),
                plain(&g.name, CELL),
                game_label(g),
                plain(&g.prize.words(), CELL)
            ])
        })
        .collect();
    if rows.is_empty() {
        blocks.push(json!({"kind":"text","text":"No upcoming chat games."}));
    } else {
        blocks.push(
            json!({"kind":"table","columns":["Starts in","Game","Type","Prize"],"rows":rows}),
        );
    }
    json!({"title":"Event register","blocks":blocks})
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
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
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

    fn none() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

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
        assert_eq!(
            off.pressed(RANKINGS, REFRESH, &none(), &BTreeMap::new()),
            None
        );
    }

    #[test]
    fn the_menu_keeps_another_tools_entries_and_is_left_alone_when_right() {
        let config = on();
        let theirs = json!({ "id": "shop", "label": "Shop" });
        let stale = json!({ "id": "of.old", "label": "Gone" });
        let want = config.menu(&[theirs.clone(), stale]).unwrap();
        assert_eq!(want.len(), 4);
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
    fn menu_limits_follow_the_grant_and_respect_older_servers() {
        let mut config = on();
        config.auto_equip = AutoEquip {
            enabled: true,
            grade: "moon".into(),
            below_top: 2,
            plus: 7,
            cleric_rod: false,
            ..Default::default()
        };
        let other = json!({"id":"other","label":"Other"});
        let legacy = config.menu(std::slice::from_ref(&other)).unwrap();
        assert_eq!(legacy[1], json!({"id":AUTO_EQUIP,"label":"Auto-equip"}));
        let menu = config.menu_for_server(&legacy, true).unwrap();
        assert_eq!(menu[0], other);
        for field in ["grade", "below_top", "plus", "cleric_rod"] {
            assert_eq!(
                menu[1]["auto_equip"][field],
                config.auto_equip.request(false)[field]
            );
        }
        assert_eq!(config.menu_for_server(&menu, true), None);
        config.auto_equip.below_top = 0;
        let changed = config.menu_for_server(&menu, true).unwrap();
        assert_eq!(changed[1]["auto_equip"]["below_top"], 0);
        assert_eq!(config.menu_for_server(&changed, false), Some(legacy));
    }

    #[test]
    fn auto_equip_is_an_entry_of_its_own_only_when_turned_on() {
        assert_eq!(on().asked(AUTO_EQUIP), None);
        assert!(!on().entries().iter().any(|e| e["id"] == AUTO_EQUIP));
        let mut config = on();
        config.auto_equip.enabled = true;
        assert_eq!(config.entries()[0]["id"], AUTO_EQUIP);
        assert_eq!(config.asked(AUTO_EQUIP), Some(Ask::AutoEquip));
        assert_eq!(config.picked(AUTO_EQUIP), None, "it opens no window");
        assert_eq!(config.asked(STATUS), Some(Ask::Show(Show::Status)));
        config.enabled = false;
        assert_eq!(config.asked(AUTO_EQUIP), None);

        let gear = AutoEquip::default();
        assert_eq!(
            gear.request(false),
            json!({ "mode": "all", "plus": 5, "stats": 80, "grade": "star",
                "below_top": 1, "cleric_rod": true })
        );
        assert_eq!(gear.request(true)["mode"], "upgrade");
        let (new, same) = (
            json!({ "worn": [{}], "bag": [] }),
            json!({ "worn": [], "bag": [] }),
        );
        assert!(gear.done(false, &new).is_some() && gear.done(true, &new).is_some());
        assert!(gear.done(false, &same).is_some());
        assert_eq!(
            gear.done(true, &same),
            None,
            "a teleport that changed nothing"
        );

        for bad in [
            AutoEquip {
                plus: 251,
                ..gear.clone()
            },
            AutoEquip {
                stats: 101,
                ..gear.clone()
            },
            AutoEquip {
                below_top: 21,
                ..gear.clone()
            },
            AutoEquip {
                grade: "gold".to_string(),
                ..gear.clone()
            },
        ] {
            let config = InGame {
                auto_equip: bad,
                ..on()
            };
            assert!(config.validate().is_err(), "{config:?}");
        }
        assert!(on().validate().is_ok());
    }

    #[test]
    fn a_window_turned_off_is_not_in_the_menu_and_does_not_open() {
        let config = InGame {
            rankings: false,
            ..on()
        };
        assert_eq!(config.entries().len(), 2);
        assert_eq!(config.picked(RANKINGS), None);
        assert_eq!(config.picked(STATUS), Some(Show::Status));
        assert_eq!(
            config.pressed(STATUS, REFRESH, &none(), &BTreeMap::new()),
            Some(Ask::Show(Show::Status))
        );
        assert_eq!(
            config.pressed(STATUS, "other", &none(), &BTreeMap::new()),
            None
        );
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
    fn event_register_is_gated_and_reveals_only_public_fields() {
        let lottery:Game=serde_json::from_value(json!({"name":"Evening draw","game":{"kind":"lottery","word":"join"},"prize":{"item":{"item":"TICKET","count":2}}})).unwrap();
        let quiz:Game=serde_json::from_value(json!({"name":"Quiz","game":{"kind":"trivia","rounds":1,"questions":[{"q":"Public prompt","a":["HiddenAnswer"]}]}})).unwrap();
        let (mut draw, _) = Play::start(9, &lottery, "operator", 100, 42);
        let games = [(500, &lottery), (200, &quiz)];
        let view =
            |play: &Play, now| event_window(Some(play), &games, Some("PrivateAccount"), now, "");
        let w = view(&draw, 110);
        assert_eq!(w["blocks"][2]["rows"][0][1], "Quiz");
        assert!(w.to_string().contains("TICKET"));
        let button = w["blocks"][1]["buttons"][1]["id"].as_str().unwrap();
        let press = |cfg: InGame| cfg.pressed(EVENTS, button, &none(), &BTreeMap::new());
        assert_eq!(press(on()), Some(Ask::Enter(draw.run)));
        assert_eq!(
            press(InGame {
                event_register: false,
                ..on()
            }),
            None
        );
        assert_eq!(press(InGame::default()), None);
        assert!(!view(&draw, 160).to_string().contains("join."));
        draw.register(
            draw.run,
            crate::chatgame::Said {
                character: "Dawn",
                account: "PrivateAccount",
                place: "DeviceTag",
                text: "",
                staff: false,
            },
            112,
        )
        .unwrap();
        let accepted = view(&draw, 113).to_string();
        assert!(accepted.contains("registered") && !accepted.contains("join."));
        draw.tick(161);
        let (mut q, _) = Play::start(1, &quiz, "operator", 100, 77);
        assert!(view(&q, 111).to_string().contains("Public prompt"));
        assert!(q
            .register(
                q.run,
                crate::chatgame::Said {
                    character: "Dawn",
                    account: "a",
                    place: "pc",
                    text: "",
                    staff: false
                },
                115
            )
            .is_err());
        for doc in [
            w,
            view(&draw, 162),
            view(&q, 110),
            event_window(None, &games, None, 100, ""),
        ] {
            let s = doc.to_string();
            for private in ["PrivateAccount", "DeviceTag", "operator", "HiddenAnswer"] {
                assert!(!s.contains(private));
            }
        }
    }

    #[test]
    fn history_has_bounded_pages_and_disabled_navigation_is_ignored() {
        let mut r = Rankings::default();
        for t in 1..=100 {
            r.count(
                "unique_killed",
                "kill",
                &fields(&[
                    (
                        "monster",
                        json!({"code":format!("CODE_{t}"),"name":"🌙".repeat(64)}),
                    ),
                    (
                        "killer",
                        json!({"character":"🌟".repeat(64),"account":"private"}),
                    ),
                    ("zone", json!("山".repeat(64))),
                ]),
                t,
            );
        }
        let first = history_window(&r, 100, 0);
        assert!(first.to_string().len() <= 16_384);
        assert!(!first.to_string().contains("private"));
        let next = first["blocks"][1]["buttons"][1]["id"].as_str().unwrap();
        let press = |cfg: InGame, id: &str| cfg.pressed(HISTORY, id, &none(), &BTreeMap::new());
        assert_eq!(press(on(), next), Some(Ask::Show(Show::History(1))));
        assert_eq!(press(on(), "page.10"), None);
        assert_eq!(
            press(
                InGame {
                    status: false,
                    ..on()
                },
                next
            ),
            None
        );
        assert_eq!(
            history_window(&r, 100, 9)["blocks"][0]["rows"]
                .as_array()
                .unwrap()
                .len(),
            10
        );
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
            // TrueSRO round 949's `document_bytes`, `title_chars`,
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

    fn titled() -> InGame {
        InGame {
            titles: vec![
                Title {
                    text: "Newcomer".into(),
                    board: None,
                    needs: 0,
                },
                Title {
                    text: "Unique Hunter".into(),
                    board: Some(Board::Uniques),
                    needs: 2,
                },
            ],
            rename: Rename {
                price: 500,
                balance: "silk".into(),
            },
            ..on()
        }
    }

    #[test]
    fn titles_are_worn_when_earned_and_the_window_says_how_far() {
        let config = titled();
        assert!(config.validate().is_ok());
        assert_eq!(config.entries().len(), 5);
        let mut r = Rankings::default();
        let killed = fields(&[
            ("monster", json!({ "code": "MOB_A", "id": 1 })),
            ("killer", json!({ "character": "Aria", "account": "a" })),
        ]);
        r.count("unique_killed", "kill", &killed, 5);
        assert!(config.earned(0, &r, "Aria"));
        assert!(!config.earned(1, &r, "Aria"));
        assert!(!config.earned(9, &r, "Aria"));
        let w = config.titles_window(&r, "Aria", "");
        assert_eq!(w["blocks"][1]["items"][0], "Newcomer: for everyone");
        assert_eq!(
            w["blocks"][1]["items"][1],
            "Unique Hunter: 2 unique monsters killed, you have 1"
        );
        r.count("unique_killed", "kill", &killed, 6);
        assert!(config.earned(1, &r, "Aria"));
        let w = config.titles_window(&r, "Aria", "You now wear Newcomer.");
        assert_eq!(
            w["blocks"][1]["items"][1],
            "Unique Hunter: earned (2 unique monsters killed)"
        );
        assert!(w["blocks"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("You now wear Newcomer.\n"));

        let pick = |row: u64| BTreeMap::from([("title".to_string(), row)]);
        assert_eq!(
            config.pressed(TITLES, WEAR, &none(), &pick(1)),
            Some(Ask::Wear(1))
        );
        // A row that is not there, or none picked: the window again.
        assert_eq!(
            config.pressed(TITLES, WEAR, &none(), &pick(7)),
            Some(Ask::Show(Show::Titles))
        );
        assert_eq!(
            config.pressed(TITLES, WEAR, &none(), &BTreeMap::new()),
            Some(Ask::Show(Show::Titles))
        );
        assert_eq!(
            config.pressed(TITLES, TAKE_OFF, &none(), &BTreeMap::new()),
            Some(Ask::TakeOff)
        );
        // With no titles offered, a press in that window is nobody's.
        assert_eq!(on().pressed(TITLES, WEAR, &none(), &pick(0)), None);
        assert!(config.is_title("Unique Hunter") && !config.is_title("Other"));
    }

    #[test]
    fn a_name_change_is_asked_with_the_name_typed_and_only_when_it_has_a_price() {
        let config = titled();
        let typed = BTreeMap::from([("name".to_string(), " Nova ".to_string())]);
        assert_eq!(
            config.pressed(RENAME, CHANGE, &typed, &BTreeMap::new()),
            Some(Ask::Rename("Nova".into()))
        );
        assert_eq!(on().pressed(RENAME, CHANGE, &typed, &BTreeMap::new()), None);
        assert_eq!(on().picked(RENAME), None);
        let w = config.rename_window("That name is taken.");
        let text = w["blocks"][0]["text"].as_str().unwrap();
        assert!(text.starts_with("That name is taken.\nA new name costs 500 silk."));
        assert_eq!(w["blocks"][1]["max"], 12);
    }

    #[test]
    fn titles_and_the_price_are_checked() {
        let with = |text: &str, board: Option<Board>, needs: u64| InGame {
            titles: vec![Title {
                text: text.into(),
                board,
                needs,
            }],
            ..on()
        };
        assert!(with("Night Guard", None, 0).validate().is_ok());
        assert!(with("", None, 0).validate().is_err());
        assert!(with("Twenty one characters", None, 0).validate().is_err());
        assert!(with("two  spaces", None, 0).validate().is_err());
        assert!(with("<b>", None, 0).validate().is_err());
        assert!(with("Hunter", Some(Board::Uniques), 0).validate().is_err());
        assert!(with("Hunter", None, 5).validate().is_err());
        let mut twice = titled();
        twice.titles.push(Title {
            text: "newcomer".into(),
            board: None,
            needs: 0,
        });
        assert!(twice.validate().is_err());
        let mut odd = titled();
        odd.rename.balance = "gold".into();
        assert!(odd.validate().is_err());
    }
}
