//! One page of a long list: searched, sorted and cut here, so that an answer
//! holds what one screen shows and not every player of a full server.

use std::cmp::Ordering;
use std::collections::HashMap;

use openfilter_proxy::SessionInfo;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// The most rows one page holds.
pub(super) const PAGE_MAX: usize = 1_000;

/// What a list route takes. Without any of it a route answers with the whole
/// list, as it did before there were pages.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct PageQuery {
    /// Only rows that hold this, without regard to case.
    #[serde(default)]
    q: String,
    /// The column to sort by, by the name the route's page in `docs/API.md`
    /// gives it.
    sort: Option<String>,
    /// The other way round.
    #[serde(default)]
    desc: bool,
    /// How many rows to pass over.
    #[serde(default)]
    offset: usize,
    /// How many rows to answer with, at most [`PAGE_MAX`].
    limit: Option<usize>,
}

/// How two rows compare by one column.
type Order<'a, T> = Box<dyn Fn(&T, &T) -> Ordering + 'a>;

impl PageQuery {
    /// Whether nothing was asked for: the whole list.
    pub(super) fn is_whole(&self) -> bool {
        self.q.trim().is_empty()
            && self.sort.is_none()
            && !self.desc
            && self.offset == 0
            && self.limit.is_none()
    }

    /// What is searched for, as it was typed.
    pub(super) fn needle(&self) -> &str {
        &self.q
    }

    /// The same, with `limit` rows when it does not say how many.
    pub(super) fn or_limit(mut self, limit: usize) -> Self {
        self.limit = self.limit.or(Some(limit));
        self
    }

    /// The rows that match, in the order asked for, cut to the page; and how
    /// many matched. `columns` gives the order of a column by its name; a
    /// name it does not know is an error. Rows equal in that column keep the
    /// order they came in.
    pub(super) fn cut<'a, T>(
        &self,
        mut rows: Vec<T>,
        holds: impl Fn(&T, &str) -> bool,
        columns: impl Fn(&str) -> Option<Order<'a, T>>,
    ) -> Result<(Vec<T>, usize), String> {
        let order = match &self.sort {
            Some(name) => {
                Some(columns(name).ok_or_else(|| format!("cannot sort by {:?}", clean(name)))?)
            }
            None => None,
        };
        let needle = self.q.trim().to_lowercase();
        if !needle.is_empty() {
            rows.retain(|row| holds(row, &needle));
        }
        match order {
            Some(order) if self.desc => rows.sort_by(|a, b| order(b, a)),
            Some(order) => rows.sort_by(|a, b| order(a, b)),
            None if self.desc => rows.reverse(),
            None => {}
        }
        let matched = rows.len();
        let limit = self.limit.unwrap_or(PAGE_MAX).clamp(1, PAGE_MAX);
        let page = rows.into_iter().skip(self.offset).take(limit).collect();
        Ok((page, matched))
    }
}

/// A name from a request, as an error message may repeat it.
fn clean(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(32).collect()
}

/// An order by a number or anything else that compares.
pub(super) fn by<'a, T, K: Ord>(key: impl Fn(&T) -> K + 'a) -> Order<'a, T> {
    Box::new(move |a, b| key(a).cmp(&key(b)))
}

/// An order by a text, as people read it: see [`natural`].
pub(super) fn by_text<'a, T>(key: impl for<'r> Fn(&'r T) -> &'r str + 'a) -> Order<'a, T> {
    Box::new(move |a, b| natural(key(a), key(b)))
}

/// Compares two texts without regard to case, and digits in them as numbers:
/// `bot9` comes before `bot10`.
pub(super) fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (a.peek().copied(), b.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let (x, y) = (digits(&mut a), digits(&mut b));
                let order = x.len().cmp(&y.len()).then_with(|| x.cmp(&y));
                if order != Ordering::Equal {
                    return order;
                }
            }
            (Some(x), Some(y)) => {
                let order = x.to_lowercase().cmp(y.to_lowercase());
                if order != Ordering::Equal {
                    return order;
                }
                a.next();
                b.next();
            }
        }
    }
}

/// Takes a run of digits, without the zeros in front.
fn digits(text: &mut std::iter::Peekable<std::str::Chars<'_>>) -> String {
    let mut out = String::new();
    while let Some(c) = text.next_if(char::is_ascii_digit) {
        if c != '0' || !out.is_empty() {
            out.push(c);
        }
    }
    out
}

/// Whether one of `parts` holds `needle`, which is in lower case.
pub(super) fn any_holds<'a>(parts: impl IntoIterator<Item = &'a str>, needle: &str) -> bool {
    parts.into_iter().any(|p| p.to_lowercase().contains(needle))
}

/// What the game server says of a character in the world.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub(super) struct InWorld {
    #[serde(default)]
    level: u64,
    #[serde(default)]
    zone: String,
    #[serde(default)]
    region: Value,
    #[serde(default)]
    x: Value,
    #[serde(default)]
    z: Value,
    #[serde(default)]
    job_suit: Option<String>,
    #[serde(default)]
    pk_state: Option<String>,
    #[serde(default)]
    berserk: bool,
}

impl InWorld {
    /// The zone's label as the panel shows it, in lower case.
    fn place(&self) -> String {
        self.zone.replace('_', " ").to_lowercase()
    }

    /// The tags the panel shows for the character, as one text.
    fn state(&self) -> String {
        let suit = self
            .job_suit
            .as_deref()
            .filter(|s| !matches!(*s, "" | "none"));
        let pk = self
            .pk_state
            .as_deref()
            .filter(|s| matches!(*s, "murderer" | "assaulter"));
        let berserk = self.berserk.then_some("berserk");
        let tags: Vec<&str> = [suit, pk, berserk].into_iter().flatten().collect();
        tags.join(" ")
    }
}

/// The characters in the world, by their names in lower case.
#[derive(Debug, Default)]
pub(super) struct Roster {
    by_name: HashMap<String, InWorld>,
    /// Whether any of them has a state to show.
    states: bool,
}

impl Roster {
    /// From the control API's answer to `GET /v1/players`.
    pub(super) fn read(body: &[u8]) -> Option<Self> {
        #[derive(Deserialize)]
        struct Player {
            name: String,
            #[serde(flatten)]
            rest: InWorld,
        }
        #[derive(Deserialize)]
        struct Players {
            players: Vec<Player>,
        }
        let got: Players = serde_json::from_slice(body).ok()?;
        let by_name: HashMap<String, InWorld> = got
            .players
            .into_iter()
            .map(|p| (p.name.to_lowercase(), p.rest))
            .collect();
        let states = by_name.values().any(|p| !p.state().is_empty());
        Some(Self { by_name, states })
    }

    fn of(&self, character: Option<&str>) -> Option<&InWorld> {
        self.by_name.get(&character?.to_lowercase())
    }
}

/// A connection with what the rest of the server knows about it.
#[derive(Debug, Serialize)]
struct Row<'a> {
    #[serde(flatten)]
    session: SessionInfo,
    /// How many connections come from the same installed client, this one
    /// included; 0 when it sent no device id.
    same_device: usize,
    /// The character in the world; null when it is in none, or the game
    /// server does not say.
    game: Option<&'a InWorld>,
}

fn rows(sessions: Vec<SessionInfo>, roster: Option<&Roster>) -> Vec<Row<'_>> {
    let mut devices: HashMap<String, usize> = HashMap::new();
    for tag in sessions.iter().filter_map(|s| s.device.as_ref()) {
        *devices.entry(tag.clone()).or_default() += 1;
    }
    sessions
        .into_iter()
        .map(|session| Row {
            same_device: session
                .device
                .as_ref()
                .and_then(|tag| devices.get(tag))
                .copied()
                .unwrap_or(0),
            game: roster.and_then(|r| r.of(session.character.as_deref())),
            session,
        })
        .collect()
}

/// `sessions` as the API lists them on an account's own page.
pub(super) fn with_game(sessions: Vec<SessionInfo>, roster: Option<&Roster>) -> Value {
    json!(rows(sessions, roster))
}

/// One page of the open connections.
pub(super) fn session_page(
    query: &PageQuery,
    sessions: Vec<SessionInfo>,
    roster: Option<&Roster>,
) -> Result<Value, String> {
    let total = sessions.len();
    let holds = |r: &Row<'_>, needle: &str| {
        let s = &r.session;
        let texts = [&s.username, &s.character, &s.device];
        any_holds(texts.into_iter().flatten().map(String::as_str), needle)
            || any_holds([s.listener.as_str()], needle)
            || s.ip.to_string().contains(needle)
            || format!("#{}", s.id).contains(needle)
            || (s.bot.is_some() && "bot".contains(needle))
            || r.game.is_some_and(|g| g.place().contains(needle))
    };
    fn text(value: &Option<String>) -> &str {
        value.as_deref().unwrap_or("")
    }
    let (page, matched) = query.cut(rows(sessions, roster), holds, |column| {
        Some(match column {
            "id" => by(|r: &Row<'_>| r.session.id),
            "account" => by_text(|r: &Row<'_>| text(&r.session.username)),
            "character" => by_text(|r: &Row<'_>| text(&r.session.character)),
            "level" => by(|r: &Row<'_>| r.game.map(|g| g.level)),
            "where" => by(|r: &Row<'_>| r.game.map(InWorld::place)),
            "state" => by(|r: &Row<'_>| r.game.map(InWorld::state)),
            "address" => by(|r: &Row<'_>| r.session.ip),
            "device" => by_text(|r: &Row<'_>| text(&r.session.device)),
            // The shortest first.
            "connected" => by(|r: &Row<'_>| std::cmp::Reverse(r.session.opened_unix)),
            "traffic" => by(|r: &Row<'_>| r.session.client_bytes + r.session.server_bytes),
            "violations" => by(|r: &Row<'_>| r.session.violations),
            _ => return None,
        })
    })?;
    Ok(json!({
        "sessions": page,
        "matched": matched,
        "total": total,
        "game": roster.is_some(),
        "states": roster.is_some_and(|r| r.states),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn query(value: Value) -> PageQuery {
        serde_json::from_value(value).unwrap()
    }

    fn session(id: u64) -> SessionInfo {
        SessionInfo {
            id,
            listener: "game".into(),
            ip: format!("198.51.100.{}", id % 250).parse().unwrap(),
            port: 4000,
            opened_unix: 1_000 + id,
            authenticated: true,
            username: Some(format!("user{id}")),
            character: (!id.is_multiple_of(10)).then(|| format!("Char{id}")),
            device: Some(format!("{:012x}", id / 2)),
            bot: None,
            client_frames: 1,
            client_bytes: id,
            server_frames: 1,
            server_bytes: 0,
            violations: id % 3,
        }
    }

    fn roster(n: u64) -> Roster {
        let players: Vec<Value> = (0..n)
            .map(|i| {
                json!({"name": format!("CHAR{i}"), "level": i % 100, "zone": if i % 2 == 0 {"jangan"} else {"west_field"},
                    "region": 1, "x": 1.5, "z": 2.5, "job_suit": "none", "pk_state": "", "berserk": i == 7, "account": "secret"})
            })
            .collect();
        Roster::read(
            json!({"count": n, "players": players})
                .to_string()
                .as_bytes(),
        )
        .unwrap()
    }

    fn ids(page: &Value) -> Vec<u64> {
        page["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_u64().unwrap())
            .collect()
    }

    #[test]
    fn digits_compare_as_numbers() {
        let mut names = vec!["bot10", "Bot9", "bot010b", "alice", "", "bot"];
        names.sort_by(|a, b| natural(a, b));
        assert_eq!(names, ["", "alice", "bot", "Bot9", "bot10", "bot010b"]);
        assert_eq!(natural("a007", "A7"), Ordering::Equal);
    }

    /// Every page together is the whole list once, in the order asked for.
    #[test]
    fn pages_are_the_list_cut_up() {
        let game = roster(10_000);
        let all: Vec<SessionInfo> = (0..10_000).map(session).collect();
        let mut seen = Vec::new();
        for offset in (0..10_100).step_by(100) {
            let q = query(json!({"sort": "id", "desc": true, "limit": 100, "offset": offset}));
            let page = session_page(&q, all.clone(), Some(&game)).unwrap();
            assert_eq!(page["matched"], 10_000);
            assert_eq!(page["total"], 10_000);
            let got = ids(&page);
            assert_eq!(got.len(), if offset < 10_000 { 100 } else { 0 });
            seen.extend(got);
        }
        assert_eq!(seen, (0..10_000).rev().collect::<Vec<_>>());
    }

    #[test]
    fn a_page_finds_and_sorts_over_the_whole_list() {
        let game = roster(1_000);
        let all: Vec<SessionInfo> = (0..1_000).map(session).collect();
        let ask = |v: Value| session_page(&query(v), all.clone(), Some(&game)).unwrap();

        let page = ask(json!({"q": " WEST field ", "sort": "level", "desc": true, "limit": 3}));
        assert_eq!(page["matched"], 500);
        assert_eq!(ids(&page), [99, 199, 299], "equal levels keep their order");
        let row = &page["sessions"][0];
        assert_eq!(row["game"]["level"], 99);
        assert_eq!(row["same_device"], 2);
        assert_eq!(row["username"], "user99");
        assert!(row["game"].get("account").is_none());

        // Those in no world come before level 0, as an empty cell does.
        let page = ask(json!({"sort": "level", "limit": 1}));
        assert_eq!(page["sessions"][0]["game"], Value::Null);
        let page = ask(json!({"sort": "state", "desc": true, "limit": 1}));
        assert_eq!((ids(&page), &page["states"]), (vec![7], &json!(true)));
        assert_eq!(ids(&ask(json!({"q": "#42"})))[0], 42);
        assert_eq!(
            ids(&ask(json!({"sort": "account", "offset": 9, "limit": 2}))),
            [9, 10]
        );
        assert_eq!(ids(&ask(json!({"sort": "address", "limit": 2}))), [0, 250]);
        assert_eq!(ids(&ask(json!({"sort": "connected", "limit": 1}))), [999]);

        let bad = session_page(&query(json!({"sort": "pass\nword"})), all.clone(), None);
        assert_eq!(bad.unwrap_err(), "cannot sort by \"password\"");
        let none = session_page(&query(json!({"limit": 5})), all.clone(), None).unwrap();
        assert_eq!(
            (&none["game"], &none["sessions"][1]["game"]),
            (&json!(false), &Value::Null)
        );
        let most = session_page(&query(json!({"limit": 999_999})), all.clone(), None).unwrap();
        assert_eq!(ids(&most).len(), PAGE_MAX);
    }
}
