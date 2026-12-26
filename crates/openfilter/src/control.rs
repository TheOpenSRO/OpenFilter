//! The game server's control API, reached for the operator.
//!
//! OpenSRO's server has an HTTP API of its own for changing its rules while
//! it runs, sending notices, and kicking, muting and banning by what only the
//! server knows: a character, a device (`docs/CONTROL_API.md` in OpenSRO;
//! `server/internal/control`). The filter does not copy any of that. With
//! `[control]` set it passes an operator's request on, under the filter's own
//! token for that API, so the panel is one place for both.
//!
//! What is passed on is held to the routes that document names, and the
//! server's answer is the answer: a refusal from the game's rules is shown to
//! the operator in the server's words.
//!
//! The API speaks plain HTTP, and is meant for loopback. The token is read
//! from its file for each request, is sent in one header, and is never
//! logged or returned.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use openfilter_core::event::Event;
use openfilter_proxy::Hub;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

/// The longest a request may take, connecting included. The server gives a
/// request 10 seconds to run and 15 to be answered.
const DEADLINE: Duration = Duration::from_secs(20);
/// The largest answer read.
const MAX_ANSWER: usize = 8 * 1024 * 1024;

/// Whether a request reads or changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// It reads: any token of the filter's may send it.
    Read,
    /// It changes something: an admin token only. The word is what the
    /// event calls it.
    Change(&'static str),
}

/// A name or id in a route's path: 1 to 64 bytes (OpenSRO's bound), without
/// a control character.
fn named(segment: &str) -> bool {
    !segment.is_empty() && segment.len() <= 64 && !segment.chars().any(char::is_control)
}

/// `path` as it goes on the request line: every byte but the unreserved
/// ones and the slashes percent-encoded, so that a name with a space or a
/// letter outside ASCII cannot break the line.
pub fn wire_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~' | b'/') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The query a request may carry, as the browser encoded it: a read only
/// `q`, `limit`, `offset`, and the region list's `town` and `occupied`
/// (OpenSRO answers 400 to any other), a `DELETE`
/// only `request_id` and `count` (round 924's takes), and nothing else
/// may; printable ASCII without spaces, at most 400 bytes. `None` when it is
/// anything else.
pub fn wire_query<'a>(method: &str, access: Access, query: &'a str) -> Option<&'a str> {
    let allowed: &[&str] = match (method, access) {
        ("GET", Access::Read) => &["q", "limit", "offset", "town", "occupied"],
        ("DELETE", Access::Change(_)) => &["request_id", "count"],
        _ => &[],
    };
    let printable = query.len() <= 400 && query.bytes().all(|b| b.is_ascii_graphic() && b != b'#');
    let known = query
        .split('&')
        .all(|pair| pair.split('=').next().is_some_and(|k| allowed.contains(&k)));
    (printable && known).then_some(query)
}

/// What a request for `path` (below `/v1/`) with `method` is, when it is one
/// of the control API's routes; `None` otherwise, and it is not sent.
pub fn route(method: &str, path: &str) -> Option<Access> {
    use Access::{Change, Read};
    let access = match (method, path) {
        ("GET", "status" | "settings" | "players" | "monsters" | "bans" | "notices/schedule") => {
            Read
        }
        ("PATCH", "settings") => Change("settings"),
        ("POST", "notice") => Change("notice"),
        ("POST" | "PUT", "notices/schedule") => Change("schedule"),
        ("POST", "kick") => Change("kick"),
        ("POST", "mute") => Change("mute"),
        ("POST", "unmute") | ("DELETE", "mute") => Change("unmute"),
        ("POST", "ban") => Change("ban"),
        // Round 921's grants.
        ("POST", "message") => Change("message"),
        ("POST", "silk") => Change("silk"),
        ("POST", "items") => Change("items"),
        ("POST", "unban") | ("DELETE", "ban") => Change("unban"),
        // Round 923's reads (OpenSRO docs/CONTROL_API.md, "Reads").
        ("GET", "capabilities" | "characters" | "guilds" | "unions") => Read,
        // Round 936's regions (OpenSRO docs/CONTROL_API.md, "Regions").
        ("GET", "regions") => Read,
        // Round 949's UI hook (OpenSRO docs/CONTROL_API.md, "The UI hook").
        ("GET", "ui/menu") => Read,
        ("PUT", "ui/menu") => Change("ui_menu"),
        _ => return named_route(method, path),
    };
    Some(access)
}

/// A region's id as OpenSRO takes it: up to five digits, or a dungeon's
/// written as a signed short.
fn region_id(segment: &str) -> bool {
    digits(segment.strip_prefix('-').unwrap_or(segment), 5)
}

/// An id of the UI hook, as OpenSRO takes it: 1 to 32 of `A-Z a-z 0-9 . _ :
/// -` (its `docs/CONTROL_API.md`, "The UI hook").
pub fn ui_id(segment: &str) -> bool {
    (1..=32).contains(&segment.len())
        && segment
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-'))
}

fn digits(segment: &str, most: usize) -> bool {
    !segment.is_empty() && segment.len() <= most && segment.bytes().all(|b| b.is_ascii_digit())
}

/// The routes that name something in their path: round 923's reads and
/// round 924's writes (OpenSRO `docs/CONTROL_API.md`, "Reads" and
/// "Writes"), and a scheduled notice.
fn named_route(method: &str, path: &str) -> Option<Access> {
    use Access::{Change, Read};
    let parts: Vec<&str> = path.split('/').collect();
    if !parts.iter().all(|p| named(p)) {
        return None;
    }
    let access = match (method, parts.as_slice()) {
        ("GET", ["characters" | "guilds" | "unions", _])
        | ("GET", ["characters", _, "items"])
        | ("GET", ["accounts" | "guilds", _, "storage"]) => Read,
        ("GET", ["regions", id]) if region_id(id) => Read,
        ("GET", ["players", _, "ui"]) => Read,
        ("PUT" | "DELETE", ["players", _, "ui", "windows" | "hud", id]) if ui_id(id) => {
            Change("ui")
        }
        ("PATCH", ["characters", _]) => Change("character"),
        // Round 1181's auto-equip.
        ("POST", ["characters", _, "autoequip"]) => Change("character"),
        ("POST", ["accounts" | "guilds", _, "storage", "items"]) => Change("storage"),
        ("PATCH", ["guilds", _]) => Change("guild"),
        ("DELETE", ["characters", _, "items", bag, slot])
            if matches!(
                *bag,
                "inventory" | "bag" | "equipment" | "job_slot" | "avatar"
            ) && digits(slot, 3) =>
        {
            Change("take")
        }
        ("DELETE", ["accounts" | "guilds", _, "storage", "items", slot]) if digits(slot, 3) => {
            Change("take")
        }
        ("DELETE", ["guilds", _, "members", _]) => Change("guild_kick"),
        ("POST", ["guilds", _, "master"]) => Change("guild_master"),
        ("DELETE", ["guilds", _]) => Change("guild_disband"),
        ("DELETE", ["unions", id, "guilds", _]) if digits(id, 10) => Change("union_expel"),
        ("POST", ["unions", id, "leader"]) if digits(id, 10) => Change("union_leader"),
        ("DELETE", ["unions", id]) if digits(id, 10) => Change("union_break"),
        ("DELETE", ["notices", "schedule", id]) if digits(id, 10) => Change("schedule"),
        _ => return None,
    };
    Some(access)
}

/// Why a request got no answer from the server.
#[derive(Debug, PartialEq, Eq)]
pub enum ControlError {
    /// The filter's token for the API could not be read from its file.
    Token(String),
    /// The server could not be reached, or did not answer in time.
    Unreachable(String),
    /// What came back was not an HTTP answer.
    Answer(String),
}

/// The server's answer.
#[derive(Debug, PartialEq, Eq)]
pub struct Answer {
    /// The HTTP status.
    pub status: u16,
    /// The body: JSON, by the API's own rule.
    pub body: Vec<u8>,
}

/// Where the control API is, and the file its token is in.
#[derive(Clone, Debug)]
pub struct Control {
    /// `host:port`.
    addr: String,
    token_file: PathBuf,
}

/// The `host:port` of a `[control] url`. It is `http://host:port`, with
/// nothing after it but an optional `/`: the API has no TLS, and its paths
/// are its own.
pub fn parse_url(url: &str) -> Result<String, String> {
    let rest = url.strip_prefix("http://").ok_or_else(|| {
        "it must start with http:// (the control API has no TLS; keep it on loopback)".to_string()
    })?;
    let addr = rest.strip_suffix('/').unwrap_or(rest);
    let (host, port) = addr
        .rsplit_once(':')
        .ok_or_else(|| "it needs a port, as in http://127.0.0.1:9470".to_string())?;
    let host_ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']'));
    if !host_ok || port.parse::<u16>().map_or(true, |p| p == 0) {
        return Err(format!(
            "{url:?} is not http://host:port, as in http://127.0.0.1:9470"
        ));
    }
    Ok(addr.to_string())
}

/// Whether a `[control] url`'s host is this machine.
pub fn is_loopback(addr: &str) -> bool {
    let host = addr.rsplit_once(':').map_or(addr, |(host, _)| host);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

/// The token in `text`, a token file's contents: its first line that is not
/// empty and not a `#` comment. `Err` when there is none, or it holds a
/// character that could not be a token's (a space, a control character),
/// which also keeps a line break out of the header it is sent in.
fn token_of(text: &str) -> Result<&str, String> {
    let token = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .ok_or_else(|| "the file holds no token".to_string())?;
    if !token.chars().all(|c| c.is_ascii_graphic()) {
        return Err("the token holds a space or a character that is not printable".to_string());
    }
    Ok(token)
}

impl Control {
    /// A client for the API at `url`, with its token in `token_file`.
    pub fn new(url: &str, token_file: PathBuf) -> Result<Control, String> {
        Ok(Control {
            addr: parse_url(url)?,
            token_file,
        })
    }

    /// The file the token is read from.
    pub fn token_file(&self) -> &Path {
        &self.token_file
    }

    /// Sends one request and returns the server's answer. `path` is below
    /// `/v1/` and has been through [`route`].
    pub async fn call(
        &self,
        method: &str,
        path: &str,
        body: Option<&[u8]>,
    ) -> Result<Answer, ControlError> {
        let text = tokio::fs::read_to_string(&self.token_file)
            .await
            .map_err(|e| ControlError::Token(e.to_string()))?;
        let token = token_of(&text).map_err(ControlError::Token)?;

        let mut request = format!(
            "{method} /v1/{path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {token}\r\n\
             Accept: application/json\r\nConnection: close\r\n",
            self.addr
        )
        .into_bytes();
        let body = body.unwrap_or(&[]);
        if method != "GET" {
            request.extend_from_slice(
                format!(
                    "Content-Type: application/json\r\nContent-Length: {}\r\n",
                    body.len()
                )
                .as_bytes(),
            );
        }
        request.extend_from_slice(b"\r\n");
        request.extend_from_slice(body);

        let exchange = async {
            let mut stream = TcpStream::connect(&self.addr).await?;
            stream.write_all(&request).await?;
            let mut raw = Vec::new();
            (&mut stream)
                .take(MAX_ANSWER as u64 + 1)
                .read_to_end(&mut raw)
                .await?;
            Ok::<Vec<u8>, std::io::Error>(raw)
        };
        let raw = match timeout(DEADLINE, exchange).await {
            Err(_) => return Err(ControlError::Unreachable("no answer in time".to_string())),
            Ok(Err(e)) => return Err(ControlError::Unreachable(e.to_string())),
            Ok(Ok(raw)) => raw,
        };
        if raw.len() > MAX_ANSWER {
            return Err(ControlError::Answer("the answer is too large".to_string()));
        }
        parse_answer(&raw).map_err(ControlError::Answer)
    }
}

/// How long the server is asked to hold an empty page of its event feed
/// open, in seconds. Below [`DEADLINE`].
const FEED_WAIT: u32 = 15;
/// The most events asked for at once.
const FEED_PAGE: u32 = 200;

/// One page of the server's event feed (`GET /v1/events`).
#[derive(Debug)]
pub struct FeedPage {
    /// The server process the ids belong to: 16 hex digits.
    pub boot: String,
    /// The id to ask after next.
    pub next: u64,
    /// The server started again, or the place asked after is gone.
    pub reset: bool,
    /// Events the server had already let go of.
    pub missed: u64,
    /// The events, oldest first.
    pub events: Vec<Event>,
}

/// A text field of a feed event, without control characters, cut at 300.
fn feed_text(event: &serde_json::Value, key: &str) -> Option<String> {
    let text: String = event
        .get(key)?
        .as_str()?
        .chars()
        .filter(|c| !c.is_control())
        .take(300)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// The feed's kinds that are facts of play or grants (OpenSRO round 921,
/// docs/CONTROL_API.md "The kinds"): each becomes a `game` event rather than
/// a `server` one, so that what follows the server's refusals and
/// punishments is not handed every level gained.
pub const GAME_KINDS: [&str; 18] = [
    "unique_spawned",
    "unique_killed",
    "pvp_kill",
    "exchange_done",
    "stall_sold",
    "plus_reached",
    "level_up",
    "message_sent",
    "silk_granted",
    "item_granted",
    // Round 924's writes.
    "character_changed",
    "item_taken",
    "storage_changed",
    "guild_changed",
    "guild_member_kicked",
    "guild_master_changed",
    "guild_disbanded",
    "union_changed",
];

/// The most fields of a game event kept, and of each object in it.
const GAME_FIELDS_MAX: usize = 32;
/// The most entries of a list in a game event kept (an exchange's items).
const GAME_LIST_MAX: usize = 50;
/// How deep a game event's objects are followed.
const GAME_DEPTH_MAX: u8 = 4;

/// A feed value as kept: text without control characters and cut at 300,
/// lists, objects and depth bounded.
fn clean(value: &serde_json::Value, depth: u8) -> serde_json::Value {
    use serde_json::Value;
    match value {
        Value::String(s) => {
            Value::String(s.chars().filter(|c| !c.is_control()).take(300).collect())
        }
        Value::Array(list) if depth < GAME_DEPTH_MAX => Value::Array(
            list.iter()
                .take(GAME_LIST_MAX)
                .map(|v| clean(v, depth + 1))
                .collect(),
        ),
        Value::Object(map) if depth < GAME_DEPTH_MAX => Value::Object(
            map.iter()
                .take(GAME_FIELDS_MAX)
                .map(|(k, v)| (k.chars().take(40).collect(), clean(v, depth + 1)))
                .collect(),
        ),
        Value::Array(_) | Value::Object(_) => Value::Null,
        other => other.clone(),
    }
}

/// The feed's kinds that are a player's use of the UI hook (OpenSRO round
/// 949, docs/CONTROL_API.md "The kinds"), and the teleport of a player whose
/// client has it (round 1181).
pub const UI_KINDS: [&str; 4] = ["ui_menu", "ui_action", "ui_closed", "teleported"];

/// The most inputs and picks of a window read from one event: a window
/// holds at most 32 blocks (OpenSRO's `document_parts`).
const UI_PARTS_MAX: usize = 32;

/// A player's use of the UI hook; `None` when the event names no character
/// or an id is not one the hook takes.
fn ui_event(e: &serde_json::Value, kind: String) -> Option<Event> {
    let id = |key: &str| feed_text(e, key).filter(|id| ui_id(id));
    let parts = |key: &str| e.get(key).and_then(|v| v.as_object());
    let inputs = parts("inputs")
        .map(|map| {
            map.iter()
                .filter(|(k, _)| ui_id(k))
                .take(UI_PARTS_MAX)
                .filter_map(|(k, v)| {
                    // What the player typed: without control characters, at
                    // most the 64 an input holds (the hook's `input_chars`).
                    let text: String = v
                        .as_str()?
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(64)
                        .collect();
                    Some((k.clone(), text))
                })
                .collect()
        })
        .unwrap_or_default();
    let picks = parts("picks")
        .map(|map| {
            map.iter()
                .filter(|(k, _)| ui_id(k))
                .take(UI_PARTS_MAX)
                .filter_map(|(k, v)| Some((k.clone(), v.as_u64()?)))
                .collect()
        })
        .unwrap_or_default();
    Some(Event::Ui {
        kind,
        character: feed_text(e, "character")?,
        account: feed_text(e, "account"),
        entry: id("entry"),
        window: id("window"),
        button: id("button"),
        inputs,
        picks,
        time: feed_text(e, "time").unwrap_or_default(),
    })
}

/// A game event of the feed, with its fields as the server wrote them.
fn game_event(e: &serde_json::Value, kind: String) -> Event {
    let fields = e
        .as_object()
        .map(|map| {
            map.iter()
                // The feed's own bookkeeping, and the name the event's own
                // type is written under.
                .filter(|(k, _)| !matches!(k.as_str(), "id" | "kind" | "code" | "time" | "type"))
                .take(GAME_FIELDS_MAX)
                .map(|(k, v)| (k.chars().take(40).collect(), clean(v, 0)))
                .collect()
        })
        .unwrap_or_default();
    Event::Game {
        kind,
        code: feed_text(e, "code").unwrap_or_default(),
        time: feed_text(e, "time").unwrap_or_default(),
        fields,
    }
}

/// Reads a page of the event feed. An event without a kind is left out.
pub fn read_feed(body: &[u8]) -> Result<FeedPage, String> {
    let page: serde_json::Value =
        serde_json::from_slice(body).map_err(|_| "the event feed's answer is not JSON")?;
    let boot = page
        .get("boot")
        .and_then(|b| b.as_str())
        .filter(|b| b.len() == 16 && b.bytes().all(|c| c.is_ascii_hexdigit()))
        .ok_or("the event feed's answer has no boot id")?
        .to_string();
    let next = page
        .get("next")
        .and_then(|n| n.as_u64())
        .ok_or("the event feed's answer has no next id")?;
    let events = page
        .get("events")
        .and_then(|e| e.as_array())
        .map(|list| {
            list.iter()
                .filter_map(|e| {
                    let kind = feed_text(e, "kind")?;
                    if GAME_KINDS.contains(&kind.as_str()) {
                        return Some(game_event(e, kind));
                    }
                    if UI_KINDS.contains(&kind.as_str()) {
                        return ui_event(e, kind);
                    }
                    Some(Event::Server {
                        kind,
                        code: feed_text(e, "code").unwrap_or_default(),
                        action: feed_text(e, "action"),
                        character: feed_text(e, "character"),
                        account: feed_text(e, "account"),
                        ip: feed_text(e, "ip"),
                        device: feed_text(e, "device"),
                        message: feed_text(e, "message"),
                        message_key: feed_text(e, "message_key"),
                        subject: feed_text(e, "subject"),
                        subject_id: e.get("subject_id").and_then(|i| i.as_i64()),
                        limit: e.get("limit").and_then(|l| l.as_u64()),
                        rule: feed_text(e, "rule"),
                        zone: feed_text(e, "zone"),
                        region: e.get("region").and_then(|r| r.as_i64()),
                        destination: e.get("destination").and_then(|d| {
                            d.is_object().then(|| openfilter_core::event::Destination {
                                zone: feed_text(d, "zone"),
                                region: d.get("region").and_then(|r| r.as_i64()),
                                world: feed_text(d, "world"),
                            })
                        }),
                        reason: feed_text(e, "reason"),
                        by: feed_text(e, "by"),
                        until: feed_text(e, "until"),
                        forever: e.get("forever").and_then(|f| f.as_bool()) == Some(true),
                        suppressed: e.get("suppressed").and_then(|s| s.as_u64()).unwrap_or(0),
                        time: feed_text(e, "time").unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(FeedPage {
        boot,
        next,
        reset: page.get("reset").and_then(|r| r.as_bool()) == Some(true),
        missed: page.get("missed").and_then(|m| m.as_u64()).unwrap_or(0),
        events,
    })
}

/// Follows the server's event feed until `until` completes, and reports
/// each event as the filter's own (`Event::Server`). It starts from what
/// happens next, not from what the server still holds. A server that cannot
/// be reached, or has no feed, is asked again later.
pub async fn follow(control: Control, hub: Arc<Hub>, until: impl std::future::Future<Output = ()>) {
    tokio::pin!(until);
    let mut after = "latest".to_string();
    let mut boot: Option<String> = None;
    // The last trouble said, so the log says it once.
    let mut trouble = String::new();
    loop {
        let mut path = format!("events?after={after}&limit={FEED_PAGE}&wait={FEED_WAIT}");
        if let Some(boot) = &boot {
            path.push_str(&format!("&boot={boot}"));
        }
        let asked = std::time::Instant::now();
        let outcome = tokio::select! {
            () = &mut until => return,
            outcome = control.call("GET", &path, None) => outcome,
        };
        let (problem, pause) = match outcome {
            Ok(answer) if answer.status == 200 => match read_feed(&answer.body) {
                Ok(page) => {
                    if page.reset && boot.is_some() {
                        tracing::info!("the game server's event feed started over");
                    }
                    if page.missed > 0 {
                        tracing::warn!(
                            missed = page.missed,
                            "the game server let go of events before they were read"
                        );
                    }
                    if !trouble.is_empty() {
                        tracing::info!("following the game server's events again");
                        trouble.clear();
                    }
                    let none = page.events.is_empty();
                    for event in page.events {
                        hub.emit(event);
                    }
                    after = page.next.to_string();
                    boot = Some(page.boot);
                    // A server that answers an empty page at once is not
                    // asked in a tight loop.
                    if none && asked.elapsed() < Duration::from_secs(1) {
                        (String::new(), Duration::from_secs(1))
                    } else {
                        continue;
                    }
                }
                Err(why) => (why, Duration::from_secs(60)),
            },
            Ok(answer) if answer.status == 404 => (
                "the game server has no event feed (it came with OpenSRO v0.1.675)".to_string(),
                Duration::from_secs(300),
            ),
            Ok(answer) if answer.status == 401 => (
                "the game server did not accept the filter's control token".to_string(),
                Duration::from_secs(60),
            ),
            Ok(answer) => (
                format!("the game server's event feed answered {}", answer.status),
                Duration::from_secs(30),
            ),
            Err(ControlError::Token(why)) => (
                format!("the control token could not be read: {why}"),
                Duration::from_secs(60),
            ),
            Err(ControlError::Unreachable(why) | ControlError::Answer(why)) => (
                format!("the game server's control API: {why}"),
                Duration::from_secs(10),
            ),
        };
        if !problem.is_empty() && problem != trouble {
            tracing::warn!("not following the game server's events: {problem}");
            trouble = problem;
        }
        tokio::select! {
            () = &mut until => return,
            () = tokio::time::sleep(pause) => {}
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Undoes HTTP's chunked coding.
fn dechunk(mut data: &[u8]) -> Result<Vec<u8>, String> {
    let cut = || "the answer's chunked body is cut short".to_string();
    let mut out = Vec::new();
    loop {
        let line_end = find(data, b"\r\n").ok_or_else(cut)?;
        let line = std::str::from_utf8(&data[..line_end]).map_err(|_| cut())?;
        let size = line.split(';').next().unwrap_or("").trim();
        let size = usize::from_str_radix(size, 16)
            .map_err(|_| "the answer's chunk size is not a number".to_string())?;
        data = &data[line_end + 2..];
        if size == 0 {
            return Ok(out);
        }
        if data.len() < size + 2 {
            return Err(cut());
        }
        out.extend_from_slice(&data[..size]);
        data = &data[size + 2..];
    }
}

/// Reads a whole HTTP/1.x answer, as received up to the end of the
/// connection.
fn parse_answer(raw: &[u8]) -> Result<Answer, String> {
    let head_end = find(raw, b"\r\n\r\n").ok_or("it is not an HTTP answer")?;
    let head = std::str::from_utf8(&raw[..head_end]).map_err(|_| "it is not an HTTP answer")?;
    let body = &raw[head_end + 4..];
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|line| line.strip_prefix("HTTP/1."))
        .and_then(|rest| rest.split(' ').nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .filter(|code| (100..600).contains(code))
        .ok_or("it is not an HTTP answer")?;
    let mut length: Option<usize> = None;
    let mut chunked = false;
    for line in lines {
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            length = Some(
                value
                    .parse()
                    .map_err(|_| "its Content-Length is not a number")?,
            );
        } else if name.eq_ignore_ascii_case("transfer-encoding") {
            chunked = value.to_ascii_lowercase().contains("chunked");
        }
    }
    let body = if chunked {
        dechunk(body)?
    } else {
        match length {
            Some(n) if n > body.len() => return Err("the answer is cut short".to_string()),
            Some(n) => body[..n].to_vec(),
            None => body.to_vec(),
        }
    };
    Ok(Answer { status, body })
}

/// One request to the control API made by the filter itself, for `by` (a
/// plan or an automation): the answer's body when the server accepts it,
/// else why not, in words an operator can act on. A request that changes
/// something is recorded as a `server_control` event under `by`, as an
/// operator's would be.
pub async fn request(
    hub: &Hub,
    control: Option<&Control>,
    by: &str,
    what: &'static str,
    method: &str,
    path: &str,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value, String> {
    let control =
        control.ok_or("the game server's control API is not set up ([control])".to_string())?;
    let sent = body.as_ref().map(|b| b.to_string());
    let result = match control
        .call(method, path, sent.as_deref().map(str::as_bytes))
        .await
    {
        Ok(answer) if (200..300).contains(&answer.status) => {
            Ok(serde_json::from_slice(&answer.body).unwrap_or(serde_json::Value::Null))
        }
        Ok(answer) if answer.status == 401 => Err(
            "the game server did not accept the filter's control token ([control] token_file)"
                .to_string(),
        ),
        Ok(answer) => Err(crate::api::control_message(&answer.body)
            .unwrap_or_else(|| format!("the game server answered {}", answer.status))),
        Err(ControlError::Token(_)) => Err(
            "the filter's token for the game server's control API could not be read".to_string(),
        ),
        Err(ControlError::Unreachable(why)) => Err(format!(
            "the game server's control API did not answer: {why}"
        )),
        Err(ControlError::Answer(why)) => Err(format!(
            "the game server's control API answered something else: {why}"
        )),
    };
    if method != "GET" {
        let mut detail = format!("{method} {path}");
        if let Some(sent) = &sent {
            detail.push(' ');
            detail.extend(sent.chars().filter(|c| !c.is_control()));
        }
        hub.emit(Event::ServerControl {
            by: by.to_string(),
            what,
            detail: detail.chars().take(300).collect(),
            refused: result.as_ref().err().cloned(),
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::net::TcpListener;

    #[test]
    fn only_the_documented_routes_are_passed_on() {
        assert_eq!(route("GET", "status"), Some(Access::Read));
        assert_eq!(route("GET", "regions"), Some(Access::Read));
        assert_eq!(route("GET", "regions/25000"), Some(Access::Read));
        assert_eq!(route("GET", "regions/-32767"), Some(Access::Read));
        assert_eq!(route("GET", "regions/jangan"), None);
        assert_eq!(route("GET", "regions/123456"), None);
        assert_eq!(route("PATCH", "regions/25000"), None);
        assert_eq!(route("GET", "players"), Some(Access::Read));
        assert_eq!(route("GET", "monsters"), Some(Access::Read));
        assert_eq!(route("POST", "monsters"), None);
        assert_eq!(route("GET", "notices/schedule"), Some(Access::Read));
        assert_eq!(route("PATCH", "settings"), Some(Access::Change("settings")));
        assert_eq!(route("POST", "notice"), Some(Access::Change("notice")));
        assert_eq!(route("POST", "silk"), Some(Access::Change("silk")));
        for read in [
            "capabilities",
            "characters",
            "characters/Aria",
            "characters/Aria/items",
            "accounts/alice/storage",
            "guilds",
            "guilds/7",
            "guilds/Lions/storage",
            "unions",
            "unions/3",
        ] {
            assert_eq!(route("GET", read), Some(Access::Read), "{read}");
        }
        for not in [
            "characters/",
            "characters/Aria/bank",
            "accounts/alice",
            "characters/a/b/items",
            "guilds/Lions/storage/x",
        ] {
            assert_eq!(route("GET", not), None, "{not}");
        }
        assert_eq!(
            route("GET", &format!("characters/{}", "x".repeat(65))),
            None
        );
        assert_eq!(route("POST", "characters/Aria"), None);
        for (method, path, what) in [
            ("PUT", "ui/menu", "ui_menu"),
            ("PUT", "players/Aria/ui/windows/of.status", "ui"),
            ("DELETE", "players/Aria/ui/hud/next-event", "ui"),
            ("PATCH", "characters/Aria", "character"),
            ("POST", "accounts/alice/storage/items", "storage"),
            ("POST", "guilds/Lions/storage/items", "storage"),
            ("PATCH", "guilds/7", "guild"),
            ("DELETE", "characters/Aria/items/inventory/12", "take"),
            ("DELETE", "characters/Aria/items/job_slot/8", "take"),
            ("DELETE", "characters/Aria/items/avatar/2", "take"),
            ("DELETE", "accounts/alice/storage/items/0", "take"),
            ("DELETE", "guilds/Lions/storage/items/3", "take"),
            ("DELETE", "guilds/Lions/members/Bram", "guild_kick"),
            ("POST", "guilds/Lions/master", "guild_master"),
            ("DELETE", "guilds/Lions", "guild_disband"),
            ("DELETE", "unions/3/guilds/Tigers", "union_expel"),
            ("POST", "unions/3/leader", "union_leader"),
            ("DELETE", "unions/3", "union_break"),
            ("DELETE", "notices/schedule/12", "schedule"),
        ] {
            assert_eq!(
                route(method, path),
                Some(Access::Change(what)),
                "{method} {path}"
            );
        }
        for (method, path) in [
            ("DELETE", "characters/Aria/items/pets/1"),
            ("DELETE", "characters/Aria/items/inventory/x"),
            ("DELETE", "unions/three"),
            ("DELETE", "characters/Aria"),
            ("PATCH", "accounts/alice"),
            ("DELETE", "notices/schedule/"),
        ] {
            assert_eq!(route(method, path), None, "{method} {path}");
        }
        let take = Access::Change("take");
        assert_eq!(
            wire_query("DELETE", take, "request_id=a-1&count=2"),
            Some("request_id=a-1&count=2")
        );
        assert_eq!(wire_query("DELETE", take, "q=a"), None);
        assert_eq!(
            wire_query("PATCH", Access::Change("guild"), "request_id=a"),
            None
        );
        assert_eq!(
            wire_path("characters/Ária Ü/items"),
            "characters/%C3%81ria%20%C3%9C/items"
        );
        assert_eq!(wire_path("guilds/Lions"), "guilds/Lions");
        assert_eq!(
            wire_query("GET", Access::Read, "q=ar&limit=50&offset=0"),
            Some("q=ar&limit=50&offset=0")
        );
        assert_eq!(
            wire_query("GET", Access::Read, "q=%C3%81r"),
            Some("q=%C3%81r")
        );
        assert_eq!(wire_query("GET", Access::Read, "q=a b"), None);
        assert_eq!(wire_query("GET", Access::Read, "q=a&sort=name"), None);
        assert_eq!(
            wire_query("GET", Access::Read, "town=true&occupied=false"),
            Some("town=true&occupied=false")
        );
        assert_eq!(wire_query("GET", Access::Read, &"q=a".repeat(200)), None);
        assert_eq!(route("POST", "items"), Some(Access::Change("items")));
        assert_eq!(route("POST", "message"), Some(Access::Change("message")));
        assert_eq!(
            route("PUT", "notices/schedule"),
            Some(Access::Change("schedule"))
        );
        assert_eq!(
            route("DELETE", "notices/schedule/12"),
            Some(Access::Change("schedule"))
        );
        assert_eq!(route("DELETE", "ban"), Some(Access::Change("unban")));
        assert_eq!(route("POST", "unmute"), Some(Access::Change("unmute")));
        for (method, path) in [
            ("POST", "status"),
            ("GET", "notice"),
            ("GET", "../v2/anything"),
            ("GET", "settings?x=1"),
            ("DELETE", "notices/schedule/"),
            ("DELETE", "notices/schedule/1/2"),
            ("DELETE", "notices/schedule/1 HTTP/1.1\r\nX: y"),
            ("DELETE", "settings"),
            ("GET", ""),
            ("TRACE", "status"),
        ] {
            assert_eq!(route(method, path), None, "{method} {path}");
        }
    }

    #[test]
    fn reads_the_address_out_of_the_url() {
        assert_eq!(
            parse_url("http://127.0.0.1:9470").unwrap(),
            "127.0.0.1:9470"
        );
        assert_eq!(
            parse_url("http://localhost:9470/").unwrap(),
            "localhost:9470"
        );
        assert_eq!(parse_url("http://[::1]:9470").unwrap(), "[::1]:9470");
        for bad in [
            "https://127.0.0.1:9470",
            "127.0.0.1:9470",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:9470/v1",
            "http://user@host:9470",
            "http://:9470",
        ] {
            assert!(parse_url(bad).is_err(), "{bad}");
        }
        assert!(is_loopback("127.0.0.1:9470"));
        assert!(is_loopback("localhost:9470"));
        assert!(is_loopback("[::1]:9470"));
        assert!(!is_loopback("203.0.113.9:9470"));
        assert!(!is_loopback("game.example:9470"));
    }

    #[test]
    fn takes_the_token_from_its_file() {
        assert_eq!(
            token_of("# ours\n\n  abcDEF0123456789  \n"),
            Ok("abcDEF0123456789")
        );
        assert!(token_of("# nothing\n").is_err());
        assert!(token_of("two words").is_err());
        assert!(token_of("tab\there").is_err());
    }

    #[test]
    fn reads_an_answer_with_a_length_chunked_or_to_the_end() {
        let with_length = b"HTTP/1.1 409 Conflict\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}extra";
        assert_eq!(
            parse_answer(with_length),
            Ok(Answer {
                status: 409,
                body: b"{}".to_vec()
            })
        );
        let chunked =
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{\"a\"\r\n3;x=y\r\n:1}\r\n0\r\n\r\n";
        assert_eq!(parse_answer(chunked).unwrap().body, b"{\"a\":1}");
        let to_end = b"HTTP/1.0 200 OK\r\n\r\n[1]";
        assert_eq!(parse_answer(to_end).unwrap().body, b"[1]");

        assert!(parse_answer(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\n{}").is_err());
        assert!(
            parse_answer(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\n{").is_err()
        );
        assert!(parse_answer(b"SSH-2.0-OpenSSH\r\n\r\n").is_err());
        assert!(parse_answer(b"").is_err());
    }

    /// A stand-in for the server's API: reads one request, keeps it, answers.
    async fn stand_in(answer: &'static [u8]) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let task = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 2048];
            loop {
                let n = stream.read(&mut buf).await.unwrap();
                got.extend_from_slice(&buf[..n]);
                let Some(head_end) = find(&got, b"\r\n\r\n") else {
                    continue;
                };
                let head = String::from_utf8_lossy(&got[..head_end]).to_ascii_lowercase();
                let length: usize = head
                    .split("content-length: ")
                    .nth(1)
                    .and_then(|rest| rest.split("\r\n").next())
                    .map_or(0, |n| n.parse().unwrap());
                if got.len() >= head_end + 4 + length {
                    break;
                }
            }
            stream.write_all(answer).await.unwrap();
            got
        });
        (addr, task)
    }

    fn token_file(name: &str, text: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "openfilter-control-{name}-{}.txt",
            std::process::id()
        ));
        std::fs::write(&path, text).unwrap();
        path
    }

    #[tokio::test]
    async fn sends_the_request_with_its_token_and_returns_the_answer() {
        let (addr, server) = stand_in(
            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"ok\":true}",
        )
        .await;
        let file = token_file("send", "s3cr3t-token-of-the-filter\n");
        let control = Control::new(&format!("http://{addr}"), file.clone()).unwrap();
        let answer = control
            .call("POST", "notice", Some(br#"{"text":"hello"}"#))
            .await
            .unwrap();
        assert_eq!(answer.status, 200);
        assert_eq!(answer.body, b"{\"ok\":true}");

        let sent = String::from_utf8(server.await.unwrap()).unwrap();
        assert!(sent.starts_with("POST /v1/notice HTTP/1.1\r\n"), "{sent}");
        assert!(sent.contains("\r\nAuthorization: Bearer s3cr3t-token-of-the-filter\r\n"));
        assert!(sent.contains(&format!("\r\nHost: {addr}\r\n")));
        assert!(sent.contains("\r\nContent-Length: 16\r\n"));
        assert!(sent.ends_with("\r\n\r\n{\"text\":\"hello\"}"));
        let _ = std::fs::remove_file(file);
    }

    const PAGE: &str = r#"{"boot":"0123456789abcdef","next":7,"reset":false,"missed":0,"events":[
        {"id":6,"time":"2026-12-15T08:00:00Z","kind":"login_refused","code":"device_limit","account":"mule3","ip":"198.51.100.7","device":"a0b1c2d3e4f5","message":"Too many accounts\non this PC.","suppressed":2},
        {"id":7,"time":"2026-12-15T08:00:05Z","kind":"banned","code":"ban","character":"Bram","account":"bram1","by":"control:openfilter","reason":"botting","forever":true,"serial":9},
        {"id":8,"time":"x"},
        {"id":9,"time":"2026-12-15T08:00:09Z","kind":"rule_refused","code":"blocked_skill","action":"skill_use","character":"Bram","subject":"SKILL_EXAMPLE_01","subject_id":7001,"message_key":"UIIT_EXAMPLE","by":"server"},
        {"id":10,"time":"2026-12-15T08:00:10Z","kind":"rule_refused","code":"job_limit_ip","action":"job_suit","character":"Mule","subject":"thief","limit":2},
        {"id":11,"time":"2026-12-15T08:00:11Z","kind":"rule_refused","code":"scoped_rule","rule":"safe-towns","action":"pk","character":"Bram","subject":"Mule","zone":"jangan","region":25000,"x":10.5,"z":3.25,"message":"Not in town."},
        {"id":12,"time":"2026-12-15T08:00:12Z","kind":"rule_refused","code":"scoped_rule","rule":"no-gates-at-night","action":"teleport_gate","character":"Bram","zone":"jangan","region":25000,"destination":{"zone":"donwhang","region":26265,"local":{"region":26265,"x":1.0,"z":2.0}}}]}"#;

    #[test]
    fn game_facts_are_game_events_with_the_servers_fields() {
        let page = read_feed(
            br#"{"boot":"0123456789abcdef","next":3,"events":[
            {"id":1,"time":"2026-12-15T23:00:00Z","kind":"pvp_kill","code":"murder","type":"x",
             "killer":{"character":"Aria","account":"bob"},"victim":{"character":"Bram"},
             "zone":"jangan","region":24998,"x":1.5,"z":-3},
            {"id":2,"time":"2026-12-15T23:00:01Z","kind":"level_up","code":"level","character":"Aria\u0007","account":"bob","from":31,"to":33},
            {"id":3,"time":"2026-12-15T23:00:02Z","kind":"exchange_done","code":"exchange",
             "sides":[{"character":"A","gold":5,"items":[{"id":1,"code":"ITEM_A","plus":0,"count":1,"deep":{"deeper":{"deepest":1}}}]}]}]}"#,
        )
        .unwrap();
        let kill = serde_json::to_value(&page.events[0]).unwrap();
        assert_eq!(kill["type"], "game");
        assert_eq!(kill["kind"], "pvp_kill");
        assert_eq!(kill["code"], "murder");
        assert_eq!(kill["killer"]["account"], "bob");
        assert_eq!(kill["victim"]["character"], "Bram");
        assert_eq!(kill["region"], 24998);
        assert_eq!(kill.get("id"), None);
        let level = serde_json::to_value(&page.events[1]).unwrap();
        assert_eq!(level["character"], "Aria");
        assert_eq!(level["to"], 33);
        let trade = serde_json::to_value(&page.events[2]).unwrap();
        assert_eq!(trade["sides"][0]["items"][0]["code"], "ITEM_A");
        // Past the depth kept, an object is dropped.
        assert_eq!(
            trade["sides"][0]["items"][0]["deep"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn a_players_use_of_the_ui_hook_is_a_ui_event() {
        let page = read_feed(
            br#"{"boot":"0123456789abcdef","next":4,"events":[
            {"id":1,"time":"2026-12-16T20:00:00Z","kind":"ui_menu","code":"player","character":"Aria","account":"bob","account_id":7,"entry":"of.status"},
            {"id":2,"time":"2026-12-16T20:00:01Z","kind":"ui_action","code":"player","character":"Aria","account":"bob","window":"of.rankings","button":"refresh",
             "inputs":{"name":"Li\u0007ons","bad id":"x"},"picks":{"reward":1,"side":"no"}},
            {"id":3,"time":"2026-12-16T20:00:02Z","kind":"ui_closed","code":"player","character":"Aria","window":"../etc"},
            {"id":4,"time":"2026-12-16T20:00:03Z","kind":"ui_menu","code":"player","entry":"of.status"}]}"#,
        )
        .unwrap();
        // The one that names no character is left out.
        assert_eq!(page.events.len(), 3);
        let menu = serde_json::to_value(&page.events[0]).unwrap();
        assert_eq!(menu["type"], "ui");
        assert_eq!(menu["kind"], "ui_menu");
        assert_eq!(menu["character"], "Aria");
        assert_eq!(menu["entry"], "of.status");
        let action = serde_json::to_value(&page.events[1]).unwrap();
        assert_eq!(action["window"], "of.rankings");
        assert_eq!(action["button"], "refresh");
        // What was typed loses its control characters; an id the hook
        // would not take, and a pick that is not a row, are dropped.
        assert_eq!(action["inputs"], serde_json::json!({"name": "Lions"}));
        assert_eq!(action["picks"], serde_json::json!({"reward": 1}));
        let closed = serde_json::to_value(&page.events[2]).unwrap();
        assert_eq!(closed["window"], serde_json::Value::Null);

        assert_eq!(route("GET", "ui/menu"), Some(Access::Read));
        assert_eq!(route("GET", "players/Aria/ui"), Some(Access::Read));
        assert_eq!(route("PUT", "players/Aria/ui/windows/bad id"), None);
        assert_eq!(route("POST", "players/Aria/ui/windows/a"), None);
        assert!(ui_id("of.status") && ui_id("a:b_c-1"));
        assert!(!ui_id("") && !ui_id("a/b") && !ui_id(&"x".repeat(33)));
    }

    #[test]
    fn reads_a_page_of_the_event_feed() {
        let page = read_feed(PAGE.as_bytes()).unwrap();
        assert_eq!(page.boot, "0123456789abcdef");
        assert_eq!(page.next, 7);
        assert!(!page.reset);
        // The one without a kind is left out.
        assert_eq!(page.events.len(), 6);
        let first = serde_json::to_value(&page.events[0]).unwrap();
        assert_eq!(first["type"], "server");
        assert_eq!(first["kind"], "login_refused");
        assert_eq!(first["code"], "device_limit");
        assert_eq!(first["device"], "a0b1c2d3e4f5");
        assert_eq!(first["message"], "Too many accountson this PC.");
        assert_eq!(first["suppressed"], 2);
        assert_eq!(first["forever"], false);
        let second = serde_json::to_value(&page.events[1]).unwrap();
        assert_eq!(second["character"], "Bram");
        assert_eq!(second["forever"], true);
        assert_eq!(second["by"], "control:openfilter");
        assert_eq!(second["subject"], serde_json::Value::Null);
        // A rule's refusal says what it refused.
        let skill = serde_json::to_value(&page.events[2]).unwrap();
        assert_eq!(skill["code"], "blocked_skill");
        assert_eq!(skill["action"], "skill_use");
        assert_eq!(skill["subject"], "SKILL_EXAMPLE_01");
        assert_eq!(skill["subject_id"], 7001);
        assert_eq!(skill["message_key"], "UIIT_EXAMPLE");
        let job = serde_json::to_value(&page.events[3]).unwrap();
        assert_eq!(job["subject"], "thief");
        assert_eq!(job["limit"], 2);
        assert_eq!(job["subject_id"], serde_json::Value::Null);
        assert_eq!(job["rule"], serde_json::Value::Null);
        let scoped = serde_json::to_value(&page.events[4]).unwrap();
        assert_eq!(scoped["code"], "scoped_rule");
        assert_eq!(scoped["rule"], "safe-towns");
        assert_eq!(scoped["action"], "pk");
        assert_eq!(scoped["zone"], "jangan");
        assert_eq!(scoped["region"], 25000);
        assert_eq!(scoped["destination"], serde_json::Value::Null);
        let gate = serde_json::to_value(&page.events[5]).unwrap();
        assert_eq!(gate["action"], "teleport_gate");
        assert_eq!(gate["destination"]["zone"], "donwhang");
        assert_eq!(gate["destination"]["region"], 26265);
        assert_eq!(gate["destination"].get("local"), None);

        assert!(read_feed(b"[]").is_err());
        assert!(read_feed(br#"{"boot":"../../etc","next":1}"#).is_err());
        assert!(read_feed(br#"{"boot":"0123456789abcdef"}"#).is_err());
    }

    #[tokio::test]
    async fn follows_the_feed_from_where_it_left_off() {
        use openfilter_core::gate::GateConfig;
        use openfilter_core::policy::Policy;
        use std::sync::Mutex;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let asked = Arc::new(Mutex::new(Vec::<String>::new()));
        let kept = Arc::clone(&asked);
        let server = tokio::spawn(async move {
            let mut held = Vec::new();
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut got = Vec::new();
                let mut buf = [0u8; 2048];
                while find(&got, b"\r\n\r\n").is_none() {
                    let n = stream.read(&mut buf).await.unwrap();
                    got.extend_from_slice(&buf[..n]);
                }
                let line = String::from_utf8_lossy(&got)
                    .lines()
                    .next()
                    .unwrap()
                    .to_string();
                let first = {
                    let mut asked = kept.lock().unwrap();
                    asked.push(line);
                    asked.len() == 1
                };
                if first {
                    let answer = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{PAGE}",
                        PAGE.len()
                    );
                    stream.write_all(answer.as_bytes()).await.unwrap();
                } else {
                    // A long poll with nothing new: held open.
                    held.push(stream);
                }
            }
        });

        let file = token_file("feed", "s3cr3t-token-of-the-filter\n");
        let control = Control::new(&format!("http://{addr}"), file.clone()).unwrap();
        let hub = Hub::new(Policy::default(), GateConfig::default(), None).unwrap();
        let follower = tokio::spawn(follow(
            control,
            Arc::clone(&hub),
            std::future::pending::<()>(),
        ));

        let mut seen = serde_json::Value::Null;
        for _ in 0..100 {
            seen = serde_json::to_value(hub.recent_events(10)).unwrap();
            if seen.as_array().unwrap().len() == 2 && asked.lock().unwrap().len() == 2 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
        let seen = seen.to_string();
        assert!(seen.contains("\"login_refused\""), "{seen}");
        assert!(seen.contains("\"banned\""), "{seen}");
        let asked = asked.lock().unwrap().clone();
        assert_eq!(
            asked,
            [
                "GET /v1/events?after=latest&limit=200&wait=15 HTTP/1.1",
                "GET /v1/events?after=7&limit=200&wait=15&boot=0123456789abcdef HTTP/1.1",
            ]
        );
        follower.abort();
        server.abort();
        let _ = std::fs::remove_file(file);
    }

    #[tokio::test]
    async fn says_what_went_wrong_without_the_token() {
        // Nothing listens here.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        drop(listener);
        let file = token_file("down", "s3cr3t-token-of-the-filter\n");
        let control = Control::new(&format!("http://{addr}"), file.clone()).unwrap();
        let err = control.call("GET", "status", None).await.unwrap_err();
        assert!(matches!(err, ControlError::Unreachable(_)), "{err:?}");
        assert!(!format!("{err:?}").contains("s3cr3t"));
        let _ = std::fs::remove_file(&file);

        // No token file: nothing is sent.
        let err = control.call("GET", "status", None).await.unwrap_err();
        assert!(matches!(err, ControlError::Token(_)), "{err:?}");
        let empty = token_file("empty", "# no token yet\n");
        let control = Control::new(&format!("http://{addr}"), empty.clone()).unwrap();
        assert!(matches!(
            control.call("GET", "status", None).await.unwrap_err(),
            ControlError::Token(_)
        ));
        let _ = std::fs::remove_file(empty);
    }
}
