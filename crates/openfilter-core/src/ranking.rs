//! Rankings, counted from the game server's own facts (OpenSRO's event feed,
//! round 921: `unique_killed`, `pvp_kill`, `plus_reached`, `stall_sold`; its
//! `docs/CONTROL_API.md`, "The kinds"). Each character has one tally; a board
//! is the tallies in the order of one of its numbers.
//!
//! The counts start when the filter first sees the feed, or when an operator
//! starts them over: what happened before is not known here.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The most characters counted. A character first seen past this is not
/// counted, and is counted in [`Rankings::dropped`]. A starting point, not
/// measured: a tally is about 200 bytes kept.
pub const CHARACTERS_MAX: usize = 100_000;

/// The most rows a board answers with.
pub const TOP_MAX: usize = 500;

/// One ordering of the tallies.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Board {
    /// Unique monsters killed: the kills the game's own notice names the
    /// character for (the most damage; a party's damage summed).
    Uniques,
    /// Players killed, of every kind.
    Kills,
    /// Players killed in the job war (trader, thief, hunter).
    JobKills,
    /// Players killed in a guild war.
    GuildWarKills,
    /// Times killed by a player.
    Deaths,
    /// The highest plus reached by reinforcing.
    Plus,
    /// Gold taken in at the character's stall.
    Sales,
}

impl Board {
    /// Every board, in the order the panel shows them.
    pub const ALL: [Board; 7] = [
        Board::Uniques,
        Board::Kills,
        Board::JobKills,
        Board::GuildWarKills,
        Board::Deaths,
        Board::Plus,
        Board::Sales,
    ];

    /// The board's name, as the API spells it.
    pub fn as_str(self) -> &'static str {
        match self {
            Board::Uniques => "uniques",
            Board::Kills => "kills",
            Board::JobKills => "job_kills",
            Board::GuildWarKills => "guild_war_kills",
            Board::Deaths => "deaths",
            Board::Plus => "plus",
            Board::Sales => "sales",
        }
    }

    /// The board named `name`.
    pub fn parse(name: &str) -> Option<Board> {
        Board::ALL.into_iter().find(|b| b.as_str() == name)
    }

    pub(crate) fn value(self, t: &Tally) -> u64 {
        match self {
            Board::Uniques => t.uniques,
            Board::Kills => t.kills,
            Board::JobKills => t.job_kills,
            Board::GuildWarKills => t.guild_war_kills,
            Board::Deaths => t.deaths,
            Board::Plus => u64::from(t.plus),
            Board::Sales => t.sales,
        }
    }
}

/// What one character has done since the counts started.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    /// The character's name, as the game last spelled it.
    pub character: String,
    /// Its account, when the game named it.
    pub account: String,
    /// Unique monsters killed.
    pub uniques: u64,
    /// Players killed, of every kind.
    pub kills: u64,
    /// Of those, in the job war.
    pub job_kills: u64,
    /// Of those, in a guild war.
    pub guild_war_kills: u64,
    /// Of those, between capes (free PvP).
    pub free_pvp_kills: u64,
    /// Of those, any other kill (murder).
    pub murders: u64,
    /// Times killed by a player.
    pub deaths: u64,
    /// The highest plus reached by reinforcing; 0 for none seen.
    pub plus: u32,
    /// The item that reached it, by its code name.
    pub plus_item: String,
    /// Gold taken in at its stall.
    pub sales: u64,
    /// Items sold at its stall.
    pub sold: u64,
    /// When it last did something counted, in Unix seconds.
    pub last_unix: u64,
}

/// The most unique monsters tracked, by code name. A starting point, not
/// measured; a game has a few dozen.
pub const UNIQUES_MAX: usize = 2_000;

/// The most of one unique tracked as standing at once.
pub const ALIVE_MAX: usize = 16;

/// One unique monster, by its code name: whether it stands, where it was
/// last seen, and who last killed it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unique {
    /// Its code name.
    pub code: String,
    /// Its name, when the server gave one.
    pub name: String,
    /// The world ids of those standing now, as far as the feed has told:
    /// one is added when it appears and taken away when it dies.
    pub alive: Vec<u64>,
    /// The zone it last appeared or died in.
    pub zone: String,
    /// Its region there (0 in a dungeon or instance).
    pub region: u64,
    /// Where it last appeared or died as the server's region-local point
    /// (`{"region", "x", "y", "z"}`, OpenSRO round 927's `local`), which its
    /// character write takes back as a position; `None` when the server
    /// does not send it.
    pub local: Option<Value>,
    /// When it last appeared, in Unix seconds; 0 when not seen.
    pub spawned_unix: u64,
    /// When it last died, in Unix seconds; 0 when not seen.
    pub killed_unix: u64,
    /// Who the game named for its last death; empty for none (nobody near,
    /// or a GM's kill).
    pub killer: String,
    /// That character's account, when known.
    pub killer_account: String,
    /// Whether the killer's party took the kill.
    pub party_kill: bool,
    /// Whether a GM spawned it the last time it appeared. OpenSRO removes a
    /// unique a GM spawns in a town at once, with no death in the feed, so
    /// such a one may be shown standing when it is not.
    pub by_gm: bool,
    /// How often it appeared.
    pub spawns: u64,
    /// How often it died.
    pub kills: u64,
}

/// Number of recent unique deaths retained across restarts.
pub const HISTORY_MAX: usize = 100;

/// A public snapshot of one death. Excludes account and connection data.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UniqueDeath {
    /// Display name or the monster code when no name was supplied.
    pub monster: String,
    /// Zone reported for this death, if any.
    pub zone: String,
    /// Character credited, empty for an uncredited death.
    pub killer: String,
    /// Whether a party took the kill.
    pub party_kill: bool,
    /// Time the filter saw the event, in Unix seconds.
    pub killed_unix: u64,
}

/// Every character's tally, and the unique monsters.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rankings {
    /// When the counts started, in Unix seconds; 0 before anything was
    /// counted.
    pub since_unix: u64,
    /// Characters not counted because [`CHARACTERS_MAX`] were.
    pub dropped: u64,
    characters: BTreeMap<String, Tally>,
    /// Kept when the counts start over: they are the game's state, not a
    /// score.
    uniques: BTreeMap<String, Unique>,
    history: std::collections::VecDeque<UniqueDeath>,
}

/// A region-local point as the server wrote it, kept only when it is one:
/// an object of `region`, `x`, `z` and perhaps `y`, each a number.
fn local_point(value: &Value) -> Option<Value> {
    let point = value.as_object()?;
    let number = |k: &str| point.get(k).filter(|v| v.is_number()).cloned();
    let mut kept = serde_json::Map::new();
    for k in ["region", "x", "z"] {
        kept.insert(k.to_string(), number(k)?);
    }
    if let Some(y) = number("y") {
        kept.insert("y".to_string(), y);
    }
    Some(Value::Object(kept))
}

fn text(value: Option<&Value>, most: usize) -> Option<String> {
    let s = value?.as_str()?;
    (!s.is_empty()).then(|| s.chars().take(most).collect())
}

fn key(name: &str) -> String {
    name.to_lowercase()
}

/// A count read from an event: a whole number that is not negative.
fn whole(value: Option<&Value>) -> Option<u64> {
    value.and_then(Value::as_u64)
}

impl Rankings {
    /// How many characters are counted.
    pub fn len(&self) -> usize {
        self.characters.len()
    }

    /// Whether nothing is counted.
    pub fn is_empty(&self) -> bool {
        self.characters.is_empty()
    }

    /// Starts the counts over at `now`.
    pub fn reset(&mut self, now: u64) {
        self.characters.clear();
        self.dropped = 0;
        self.since_unix = now;
    }

    /// The tally of the player `who` names (`{"character", "account"?}`), made
    /// when it is new; `None` when `who` names no character or no more can be
    /// counted.
    fn tally(&mut self, who: Option<&Value>, now: u64) -> Option<&mut Tally> {
        let who = who?;
        let name = who.get("character").and_then(Value::as_str)?;
        if name.is_empty() || name.chars().count() > 64 {
            return None;
        }
        let k = key(name);
        if !self.characters.contains_key(&k) && self.characters.len() >= CHARACTERS_MAX {
            self.dropped += 1;
            return None;
        }
        if self.since_unix == 0 {
            self.since_unix = now;
        }
        let t = self.characters.entry(k).or_default();
        name.clone_into(&mut t.character);
        if let Some(account) = who.get("account").and_then(Value::as_str) {
            account.clone_into(&mut t.account);
        }
        t.last_unix = now;
        Some(t)
    }

    /// Follows a unique monster that appeared (`spawned`) or died.
    fn track(
        &mut self,
        fields: &BTreeMap<String, Value>,
        now: u64,
        spawned: bool,
        by_gm: bool,
    ) -> bool {
        let Some(monster) = fields.get("monster") else {
            return false;
        };
        let Some(code) = text(monster.get("code"), 128) else {
            return false;
        };
        if !self.uniques.contains_key(&code) && self.uniques.len() >= UNIQUES_MAX {
            return false;
        }
        let id = whole(monster.get("id"));
        let u = self.uniques.entry(code.clone()).or_default();
        u.code = code;
        if let Some(name) = text(monster.get("name"), 64) {
            u.name = name;
        }
        if let Some(zone) = text(fields.get("zone"), 64) {
            u.zone = zone;
        }
        u.region = whole(fields.get("region")).unwrap_or(0);
        u.local = fields.get("local").and_then(local_point);
        if spawned {
            u.spawns += 1;
            u.by_gm = by_gm;
            u.spawned_unix = now;
            if let Some(id) = id {
                if !u.alive.contains(&id) && u.alive.len() < ALIVE_MAX {
                    u.alive.push(id);
                }
            }
        } else {
            u.kills += 1;
            u.killed_unix = now;
            match id {
                Some(id) => u.alive.retain(|a| *a != id),
                None => {
                    u.alive.pop();
                }
            }
            let killer = fields.get("killer");
            u.killer = text(killer.and_then(|k| k.get("character")), 64).unwrap_or_default();
            u.killer_account = text(killer.and_then(|k| k.get("account")), 64).unwrap_or_default();
            u.party_kill = fields
                .get("party_kill")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            self.history.push_front(UniqueDeath {
                monster: if u.name.is_empty() {
                    u.code.clone()
                } else {
                    u.name.clone()
                },
                zone: text(fields.get("zone"), 64).unwrap_or_default(),
                killer: u.killer.clone(),
                party_kill: u.party_kill,
                killed_unix: now,
            });
            self.history.truncate(HISTORY_MAX);
        }
        true
    }

    /// The last unique deaths in feed order, newest first.
    pub fn history(&self) -> impl Iterator<Item = &UniqueDeath> {
        self.history.iter().take(HISTORY_MAX)
    }

    /// The unique monsters: those standing first, then by name.
    pub fn uniques(&self) -> Vec<&Unique> {
        let mut all: Vec<&Unique> = self.uniques.values().collect();
        all.sort_by(|a, b| {
            b.alive
                .is_empty()
                .cmp(&a.alive.is_empty())
                .reverse()
                .then_with(|| {
                    let name = |u: &Unique| key(if u.name.is_empty() { &u.code } else { &u.name });
                    name(a).cmp(&name(b))
                })
        });
        all
    }

    /// Counts one of the game server's events (`kind`, `code` and its other
    /// fields), at `now`. Whether anything changed.
    pub fn count(
        &mut self,
        kind: &str,
        code: &str,
        fields: &BTreeMap<String, Value>,
        now: u64,
    ) -> bool {
        match kind {
            "unique_spawned" => self.track(fields, now, true, code == "gm"),
            "unique_killed" => {
                let tracked = self.track(fields, now, false, false);
                let tallied = code == "kill"
                    && self
                        .tally(fields.get("killer"), now)
                        .map(|t| t.uniques += 1)
                        .is_some();
                tracked || tallied
            }
            "pvp_kill" => {
                let killed = self.tally(fields.get("killer"), now).map(|t| {
                    t.kills += 1;
                    match code {
                        "job" => t.job_kills += 1,
                        "guild_war" => t.guild_war_kills += 1,
                        "free_pvp" => t.free_pvp_kills += 1,
                        _ => t.murders += 1,
                    }
                });
                let died = self.tally(fields.get("victim"), now).map(|t| t.deaths += 1);
                killed.is_some() || died.is_some()
            }
            "plus_reached" => {
                let Some(item) = fields.get("item") else {
                    return false;
                };
                let Some(plus) = whole(item.get("plus")).and_then(|p| u32::try_from(p).ok()) else {
                    return false;
                };
                let code = item.get("code").and_then(Value::as_str).unwrap_or("");
                let who = serde_json::json!({
                    "character": fields.get("character"),
                    "account": fields.get("account"),
                });
                self.tally(Some(&who), now)
                    .map(|t| {
                        if plus > t.plus {
                            t.plus = plus;
                            code.chars()
                                .take(128)
                                .collect::<String>()
                                .clone_into(&mut t.plus_item);
                        }
                    })
                    .is_some()
            }
            "stall_sold" => {
                let price = whole(fields.get("price")).unwrap_or(0);
                let count = fields
                    .get("item")
                    .and_then(|i| whole(i.get("count")))
                    .unwrap_or(1);
                self.tally(fields.get("seller"), now)
                    .map(|t| {
                        t.sales = t.sales.saturating_add(price);
                        t.sold = t.sold.saturating_add(count);
                    })
                    .is_some()
            }
            _ => false,
        }
    }

    /// The first `limit` (at most [`TOP_MAX`]) characters on `board`, the
    /// highest first; a character with nothing on it is left out. Ties go to
    /// who got there first, then by name.
    pub fn top(&self, board: Board, limit: usize) -> Vec<&Tally> {
        let mut rows: Vec<&Tally> = self
            .characters
            .values()
            .filter(|t| board.value(t) > 0)
            .collect();
        rows.sort_by(|a, b| {
            board
                .value(b)
                .cmp(&board.value(a))
                .then(a.last_unix.cmp(&b.last_unix))
                .then_with(|| key(&a.character).cmp(&key(&b.character)))
        });
        rows.truncate(limit.min(TOP_MAX));
        rows
    }

    /// The tally of the character `name`, compared without case.
    pub fn get(&self, name: &str) -> Option<&Tally> {
        self.characters.get(&key(name))
    }

    /// Where the character `name` stands on `board`, from 1; `None` when it
    /// has nothing on it.
    pub fn place(&self, board: Board, name: &str) -> Option<usize> {
        let me = self.get(name)?;
        let mine = board.value(me);
        if mine == 0 {
            return None;
        }
        let ahead = self
            .characters
            .values()
            .filter(|t| {
                let theirs = board.value(t);
                theirs > mine
                    || (theirs == mine
                        && (t.last_unix, key(&t.character)) < (me.last_unix, key(&me.character)))
            })
            .count();
        Some(ahead + 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn fields(v: Value) -> BTreeMap<String, Value> {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn history_is_bounded_public_and_independent_of_scores() {
        let mut r: Rankings = serde_json::from_str("{}").unwrap();
        let mut death = fields(
            json!({"monster":{"code":"SYNTHETIC"},"killer":{"account":"private","character":"Dawn"},"party_kill":true,"zone":"Hills"}),
        );
        for t in 0..=HISTORY_MAX {
            r.count("unique_killed", "kill", &death, t as u64);
        }
        death.remove("zone");
        death.remove("killer");
        death.remove("party_kill");
        r.count("unique_killed", "no_killer", &death, 200);
        r.reset(300);
        let kept: Rankings = serde_json::from_value(serde_json::to_value(&r).unwrap()).unwrap();
        let recent = kept.history().collect::<Vec<_>>();
        assert_eq!(recent.len(), HISTORY_MAX);
        assert!(recent[0].zone.is_empty() && recent[0].killer.is_empty());
        assert_eq!(recent[1].killer, "Dawn");
        assert!(recent[1].party_kill);
        assert_eq!(recent.last().unwrap().killed_unix, 2);
        assert!(!serde_json::to_string(&recent).unwrap().contains("private"));
    }

    #[test]
    fn kills_deaths_and_uniques_are_counted_to_the_right_player() {
        let mut r = Rankings::default();
        let kill = fields(
            json!({"killer": {"character": "Aria", "account": "alice"}, "victim": {"character": "Bram"}, "zone": "x"}),
        );
        assert!(r.count("pvp_kill", "job", &kill, 100));
        assert!(r.count("pvp_kill", "guild_war", &kill, 101));
        assert!(r.count("pvp_kill", "murder", &kill, 102));
        let aria = r.get("ARIA").unwrap();
        assert_eq!(
            (
                aria.kills,
                aria.job_kills,
                aria.guild_war_kills,
                aria.murders
            ),
            (3, 1, 1, 1)
        );
        assert_eq!(aria.account, "alice");
        assert_eq!(r.get("bram").unwrap().deaths, 3);
        assert_eq!(r.since_unix, 100);

        let unique = fields(
            json!({"killer": {"character": "Bram", "account": "bob"}, "monster": {"code": "MOB_X"}}),
        );
        assert!(r.count("unique_killed", "kill", &unique, 103));
        // Nobody struck it, or a GM killed it: nobody gets it (the monster is
        // still followed).
        assert!(r.count("unique_killed", "gm", &unique, 104));
        assert!(!r.count("unique_killed", "no_killer", &fields(json!({})), 104));
        assert_eq!(r.get("Bram").unwrap().uniques, 1);
        assert_eq!(r.get("Bram").unwrap().account, "bob");
        // What is not ranked changes nothing.
        assert!(!r.count(
            "level_up",
            "level",
            &fields(json!({"character": "Aria"})),
            105
        ));
        assert_eq!(r.len(), 2);
    }

    #[test]
    fn the_highest_plus_and_the_stalls_takings_are_kept() {
        let mut r = Rankings::default();
        let plus = |p: u64, code: &str| {
            fields(
                json!({"character": "Aria", "account": "alice", "item": {"id": 1, "code": code, "plus": p, "adv_elixir": 0}}),
            )
        };
        assert!(r.count("plus_reached", "reinforce", &plus(8, "SWORD"), 1));
        assert!(r.count("plus_reached", "reinforce", &plus(7, "SHIELD"), 2));
        assert_eq!(
            (
                r.get("aria").unwrap().plus,
                r.get("aria").unwrap().plus_item.as_str()
            ),
            (8, "SWORD")
        );
        assert!(r.count("plus_reached", "reinforce", &plus(11, "BLADE"), 3));
        assert_eq!(r.get("aria").unwrap().plus_item, "BLADE");
        assert!(!r.count(
            "plus_reached",
            "reinforce",
            &fields(json!({"character": "Aria", "item": {"plus": -1}})),
            4
        ));

        let sale = |price: u64, count: u64| {
            fields(
                json!({"seller": {"character": "Cole"}, "buyer": {"character": "Aria"}, "item": {"code": "X", "count": count}, "price": price}),
            )
        };
        r.count("stall_sold", "stall", &sale(5_000, 10), 5);
        r.count("stall_sold", "stall_network", &sale(u64::MAX, 1), 6);
        let cole = r.get("cole").unwrap();
        assert_eq!((cole.sales, cole.sold), (u64::MAX, 11));
        assert_eq!(cole.account, "");
    }

    #[test]
    fn a_board_is_in_order_and_ties_go_to_who_got_there_first() {
        let mut r = Rankings::default();
        let unique = |who: &str| fields(json!({"killer": {"character": who}}));
        for (who, at) in [
            ("Cole", 1),
            ("Aria", 2),
            ("Bram", 3),
            ("Aria", 4),
            ("Bram", 5),
            ("Dana", 6),
        ] {
            r.count("unique_killed", "kill", &unique(who), at);
        }
        // Aria and Bram have 2 each; Aria got her second first.
        let top: Vec<&str> = r
            .top(Board::Uniques, 10)
            .iter()
            .map(|t| t.character.as_str())
            .collect();
        assert_eq!(top, ["Aria", "Bram", "Cole", "Dana"]);
        assert_eq!(r.top(Board::Uniques, 2).len(), 2);
        assert!(r.top(Board::Kills, 10).is_empty());
        assert_eq!(r.place(Board::Uniques, "bram"), Some(2));
        assert_eq!(r.place(Board::Uniques, "Dana"), Some(4));
        assert_eq!(r.place(Board::Kills, "Dana"), None);
        assert_eq!(r.place(Board::Uniques, "Nobody"), None);
        for b in Board::ALL {
            assert_eq!(Board::parse(b.as_str()), Some(b));
        }
        assert_eq!(Board::parse("levels"), None);

        r.reset(50);
        assert!(r.is_empty());
        assert_eq!(r.since_unix, 50);
    }

    #[test]
    fn past_the_limit_a_new_character_is_not_counted() {
        let mut r = Rankings::default();
        for i in 0..CHARACTERS_MAX {
            r.characters.insert(format!("c{i}"), Tally::default());
        }
        let unique = |who: &str| fields(json!({"killer": {"character": who}}));
        assert!(!r.count("unique_killed", "kill", &unique("Newcomer"), 1));
        assert_eq!(r.dropped, 1);
        assert!(r.count("unique_killed", "kill", &unique("C7"), 2));
        assert_eq!(r.get("c7").unwrap().uniques, 1);
        // A name that is not one is not counted.
        assert!(!r.count("unique_killed", "kill", &unique(""), 3));
        assert!(!r.count(
            "unique_killed",
            "kill",
            &fields(json!({"killer": {"character": 5}})),
            3
        ));
    }

    #[test]
    fn a_unique_is_followed_from_appearing_to_dying() {
        let mut r = Rankings::default();
        let spawn = |id: u64, code: &str, name: &str| {
            fields(
                json!({"monster": {"id": id, "ref_id": 1, "code": code, "name": name}, "zone": "jangan", "region": 24998, "x": 1.0, "z": 2.0}),
            )
        };
        assert!(r.count(
            "unique_spawned",
            "nest",
            &spawn(11, "MOB_T", "Tiger Girl"),
            100
        ));
        assert!(r.count(
            "unique_spawned",
            "nest",
            &spawn(12, "MOB_C", "Cerberus"),
            100
        ));
        // The server's restart brings it back with the same id: still one.
        assert!(r.count(
            "unique_spawned",
            "nest",
            &spawn(11, "MOB_T", "Tiger Girl"),
            150
        ));
        let tiger = |r: &Rankings| {
            r.uniques()
                .into_iter()
                .find(|u| u.code == "MOB_T")
                .unwrap()
                .clone()
        };
        assert_eq!(tiger(&r).alive, [11]);
        assert_eq!(tiger(&r).local, None);
        assert!(!tiger(&r).by_gm);
        r.count(
            "unique_spawned",
            "gm",
            &spawn(11, "MOB_T", "Tiger Girl"),
            120,
        );
        assert!(tiger(&r).by_gm);
        let mut placed = spawn(11, "MOB_T", "Tiger Girl");
        placed.insert(
            "local".into(),
            json!({"region": 24998, "x": 960.5, "y": 12, "z": 100, "extra": "dropped"}),
        );
        r.count("unique_spawned", "nest", &placed, 150);
        assert_eq!(
            tiger(&r).local,
            Some(json!({"region": 24998, "x": 960.5, "y": 12, "z": 100}))
        );
        placed.insert("local".into(), json!({"region": 24998, "x": "960"}));
        r.count("unique_spawned", "nest", &placed, 150);
        assert_eq!(tiger(&r).local, None, "a point that is not one is not kept");
        assert_eq!((tiger(&r).spawns, tiger(&r).spawned_unix), (5, 150));
        assert!(!tiger(&r).by_gm, "a nest's spawn after it");

        let killed = fields(
            json!({"monster": {"id": 11, "code": "MOB_T", "name": "Tiger Girl"}, "zone": "jangan", "region": 24999,
            "killer": {"character": "Aria", "account": "alice"}, "party": ["Aria", "Bram"], "party_kill": true}),
        );
        assert!(r.count("unique_killed", "kill", &killed, 200));
        let t = tiger(&r);
        assert!(t.alive.is_empty());
        assert_eq!(
            (
                t.killer.as_str(),
                t.killer_account.as_str(),
                t.party_kill,
                t.kills,
                t.region
            ),
            ("Aria", "alice", true, 1, 24999)
        );
        assert_eq!(r.get("aria").unwrap().uniques, 1);
        // Those standing come first.
        let order: Vec<&str> = r.uniques().iter().map(|u| u.code.as_str()).collect();
        assert_eq!(order, ["MOB_C", "MOB_T"]);

        // A GM's kill: it is dead, and nobody is named.
        let gm = fields(json!({"monster": {"id": 12, "code": "MOB_C"}}));
        assert!(r.count("unique_killed", "gm", &gm, 300));
        let c = r.uniques().into_iter().find(|u| u.code == "MOB_C").unwrap();
        assert!(c.alive.is_empty());
        assert_eq!((c.killer.as_str(), c.name.as_str()), ("", "Cerberus"));

        // Starting the rankings over keeps the monsters.
        r.reset(400);
        assert_eq!(r.uniques().len(), 2);
        assert!(!r.count(
            "unique_spawned",
            "nest",
            &fields(json!({"monster": {"id": 1}})),
            500
        ));
    }

    #[test]
    fn it_is_kept_and_read_back() {
        let mut r = Rankings::default();
        r.count(
            "unique_killed",
            "kill",
            &fields(json!({"killer": {"character": "Aria"}})),
            9,
        );
        let text = serde_json::to_string(&r).unwrap();
        let back: Rankings = serde_json::from_str(&text).unwrap();
        assert_eq!(back, r);
        let empty: Rankings = serde_json::from_str("{}").unwrap();
        assert!(empty.is_empty());
    }
}
