//! The OpenSRO messages the filter reads or writes.
//!
//! Every opcode and layout here is taken from OpenSRO's own code, named
//! beside it. Nothing is guessed: a message that is not here is forwarded
//! unread.
//!
//! | opcode | direction | what | OpenSRO source |
//! |---|---|---|---|
//! | `0x0001` | client to server | login: user name, password | `server/internal/session/login.go` |
//! | `0x0002` | server to client | login result: ok byte, reason | `server/internal/session/login.go`, `wire.go` |
//! | `0x6102` | client to server | login, as current clients send it: content id, user name, password, shard id | `server/internal/session/loginack.go` |
//! | `0xA102` | server to client | that login's answer: 1 accepted, 2 refused | `server/internal/session/loginack.go` |
//! | `0x0003` | client to server | register | `server/internal/session/register.go` |
//! | `0x0005` / `0x0006` | question / answer | front-end theme | `server/internal/session/frontendtheme.go` |
//! | `0x0007` / `0x0008` | question / answer | server status | `server/internal/session/serverstatus.go` |
//! | `0x0009` / `0x000A` | question / answer | client packs | `server/internal/clientpacks/manifest.go`, `docs/protocol/asset_packs.md` |
//!
//! A string on OpenSRO's own wire is a `u16` little-endian byte length and
//! then that many UTF-8 bytes (`encodeStrings`, `session/wire.go`).

use std::sync::OnceLock;

use crate::accounts::LoginRefusal;
use serde::Serialize;

/// Client to server: log in. Payload: two strings, the user name and the
/// password.
pub const OP_LOGIN: u16 = 0x0001;
/// Server to client: the login's result. Payload: one byte (0 refused, else
/// accepted), then the reason as a string.
pub const OP_LOGIN_RESULT: u16 = 0x0002;
/// Client to server: register an account.
pub const OP_REGISTER: u16 = 0x0003;
/// Server to client: the registration's result.
pub const OP_REGISTER_RESULT: u16 = 0x0004;
/// Client to server: ask for the front-end theme. Asked before login.
pub const OP_FRONT_END_THEME_REQUEST: u16 = 0x0005;
/// Server to client: the front-end theme.
pub const OP_FRONT_END_THEME: u16 = 0x0006;
/// Client to server: ask for the server's status. Asked before login.
pub const OP_SERVER_STATUS_REQUEST: u16 = 0x0007;
/// Server to client: the server's status.
pub const OP_SERVER_STATUS: u16 = 0x0008;
/// Client to server: ask which asset packs the server requires. Asked
/// before login.
pub const OP_CLIENT_PACKS_REQUEST: u16 = 0x0009;
/// Server to client: the pack manifest.
pub const OP_CLIENT_PACKS: u16 = 0x000A;

/// Client to server: log in, the message current clients send
/// (`server/internal/session/loginack.go`). Payload: `u8` content id, the
/// user name and the password as strings, `u16` shard id.
pub const OP_GATEWAY_LOGIN: u16 = 0x6102;
/// Server to client: the answer to [`OP_GATEWAY_LOGIN`]. Payload: one byte,
/// 1 accepted or 2 refused, then fields the filter does not read.
pub const OP_GATEWAY_LOGIN_ACK: u16 = 0xA102;

/// The opcodes OpenSRO's session code names as sent by a client that has not
/// logged in: both logins, register and the three pre-login questions.
/// Whether a client build sends anything else before login was not measured.
pub const PRE_LOGIN_OPCODES: [u16; 8] = [
    OP_LOGIN,
    OP_GATEWAY_LOGIN,
    OP_REGISTER,
    OP_FRONT_END_THEME_REQUEST,
    OP_SERVER_STATUS_REQUEST,
    OP_CLIENT_PACKS_REQUEST,
    OP_DEVICE_HELLO,
    OP_BOT_HELLO,
];

/// A client saying it runs a bot, before its login or after it:
/// `u8 version, u8 kind, u8 state` (`OpBotHello`,
/// `docs/protocol/bot_hello.md`). The server answers each with `0x000D`, and
/// one it refuses before login it closes itself. The filter lets it through
/// unchanged and never answers it: the policy on bots is the server's. It
/// reads the hello and the answer only to show which connections the server
/// has accepted as bots.
pub const OP_BOT_HELLO: u16 = 0x000C;

/// The server's answer to one [`OP_BOT_HELLO`]: `u8 version, u8 verdict,
/// u8 policy` (`OpBotAnswer`, `docs/protocol/bot_hello.md`). Every hello the
/// server can read gets exactly one, in order; one it cannot read gets none.
pub const OP_BOT_ANSWER: u16 = 0x000D;

/// What kind of bot a client says it runs (`kind` in
/// `docs/protocol/bot_hello.md`). The names are the ones OpenSRO's log,
/// metrics and control API use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum BotKind {
    /// 1: a program of its own with no game client.
    External,
    /// 2: a program beside a running client, acting through it.
    BesideClient,
    /// 3: the client's built-in bot.
    Builtin,
}

impl BotKind {
    /// OpenSRO's name for the kind.
    pub fn as_str(self) -> &'static str {
        match self {
            BotKind::External => "external",
            BotKind::BesideClient => "beside-client",
            BotKind::Builtin => "builtin",
        }
    }
}

/// One readable [`OP_BOT_HELLO`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BotHello {
    /// The kind of bot.
    pub kind: BotKind,
    /// `state`: `true` a bot plays or is about to, `false` it no longer does.
    pub on: bool,
}

/// Reads a bot hello as the server does: `None` for another opcode and for a
/// hello the server ignores and does not answer (a version other than 1, a
/// length other than 3, a kind outside 1..3, a state outside 0..1).
pub fn bot_hello(opcode: u16, payload: &[u8]) -> Option<BotHello> {
    if opcode != OP_BOT_HELLO {
        return None;
    }
    let [1, kind, state] = *payload else {
        return None;
    };
    let kind = match kind {
        1 => BotKind::External,
        2 => BotKind::BesideClient,
        3 => BotKind::Builtin,
        _ => return None,
    };
    let on = match state {
        0 => false,
        1 => true,
        _ => return None,
    };
    Some(BotHello { kind, on })
}

/// The server's verdict on one bot hello (`verdict` in
/// `docs/protocol/bot_hello.md`), under the names OpenSRO's log and metrics
/// use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BotVerdict {
    /// 1: accepted, the state is recorded.
    Accepted,
    /// 2: refused, the server allows no bots.
    Refused,
    /// 3: refused, the server allows only the built-in bot.
    BuiltinOnly,
    /// 4: refused, too many bots from this address.
    AddressLimit,
}

impl BotVerdict {
    /// OpenSRO's name for the verdict.
    pub fn as_str(self) -> &'static str {
        match self {
            BotVerdict::Accepted => "accepted",
            BotVerdict::Refused => "refused",
            BotVerdict::BuiltinOnly => "builtin_only",
            BotVerdict::AddressLimit => "address_limit",
        }
    }
}

/// Reads the verdict of an [`OP_BOT_ANSWER`]: `None` for another opcode, a
/// version other than 1, a length other than 3 or a verdict outside 1..4.
/// The policy byte is not read.
pub fn bot_answer(opcode: u16, payload: &[u8]) -> Option<BotVerdict> {
    if opcode != OP_BOT_ANSWER {
        return None;
    }
    let [1, verdict, _policy] = *payload else {
        return None;
    };
    match verdict {
        1 => Some(BotVerdict::Accepted),
        2 => Some(BotVerdict::Refused),
        3 => Some(BotVerdict::BuiltinOnly),
        4 => Some(BotVerdict::AddressLimit),
        _ => None,
    }
}

/// The client's device id, sent right before its login and never answered:
/// `u8 version, 32-byte id` (`OpDeviceHello`,
/// `server/internal/session/device.go`, `docs/protocol/device_id.md`).
pub const OP_DEVICE_HELLO: u16 = 0x000B;

/// How many hex characters of a device id are shown: OpenSRO's own tag
/// length (`TagLen`, `server/internal/device/device.go`).
pub const DEVICE_TAG_LEN: usize = 12;

/// The tag of the device id in an [`OP_DEVICE_HELLO`] payload: the id's first
/// [`DEVICE_TAG_LEN`] hex characters, which is what OpenSRO's server writes in
/// its own log and GM console (`ID.Tag`). `None` for another opcode and for a
/// hello the server would not read (`DecodeHello`: a version other than 1, a
/// length other than 33, the zero id).
///
/// Only the tag leaves this function. The whole id is never kept, logged or
/// returned: it is what a ban goes by, and the tag is enough to tell two
/// connections of one device apart.
pub fn device_tag(opcode: u16, payload: &[u8]) -> Option<String> {
    if opcode != OP_DEVICE_HELLO || payload.len() != 33 || payload[0] != 1 {
        return None;
    }
    let id = &payload[1..];
    if id.iter().all(|&b| b == 0) {
        return None;
    }
    Some(
        id[..DEVICE_TAG_LEN / 2]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

/// OpenSRO's opcodes by name: `opcode <tab> name <tab> constant <tab> file`,
/// written by `tools/opcode_names.py` from the `Op` constants of OpenSRO's
/// server code. The file's head says from which commit.
const OPCODE_NAMES: &str = include_str!("opcode_names.tsv");

/// Every opcode OpenSRO's server code names, in order, each with a few plain
/// words made from the name of its constant there (`OpStallOpen` is "stall
/// open"). The names are for people reading a list; no rule goes by them. An
/// opcode missing here is one OpenSRO's code does not name, not one that is
/// not sent.
pub fn opcode_names() -> &'static [(u16, &'static str)] {
    static NAMES: OnceLock<Vec<(u16, &'static str)>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut names: Vec<(u16, &'static str)> = OPCODE_NAMES
            .lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let code = fields.next()?.strip_prefix("0x")?;
                let name = fields.next()?;
                Some((u16::from_str_radix(code, 16).ok()?, name))
            })
            .collect();
        names.sort_by_key(|&(code, _)| code);
        names
    })
}

/// The name of one opcode in [`opcode_names`].
pub fn opcode_name(opcode: u16) -> Option<&'static str> {
    let names = opcode_names();
    names
        .binary_search_by_key(&opcode, |&(code, _)| code)
        .ok()
        .map(|at| names[at].1)
}

/// Appends a string as OpenSRO's wire writes it. The caller keeps `s` under
/// 65,536 bytes.
fn put_string(out: &mut Vec<u8>, s: &[u8]) {
    debug_assert!(s.len() <= usize::from(u16::MAX));
    out.extend_from_slice(&(s.len() as u16).to_le_bytes());
    out.extend_from_slice(s);
}

/// Reads one string from the front of `data`: the string's bytes and what
/// follows them.
fn take_string(data: &[u8]) -> Option<(&[u8], &[u8])> {
    if data.len() < 2 {
        return None;
    }
    let len = usize::from(u16::from_le_bytes([data[0], data[1]]));
    let rest = &data[2..];
    if rest.len() < len {
        return None;
    }
    Some(rest.split_at(len))
}

/// A request to learn a skill, client to server: one string (the character)
/// and the skill's id, a 64-bit number (`LearnSkillRequest`,
/// `server/internal/session/skill.go`).
pub const OP_LEARN_SKILL: u16 = 0x0070;
/// A request to use a skill, client to server: one string (the character),
/// the skill's id and the target's, each a 64-bit number, and since OpenSRO's
/// round 616 an optional target type and point after them
/// (`UseSkillRequest`, the same file).
pub const OP_USE_SKILL: u16 = 0x0072;
/// A request to join a job, client to server: the NPC as a 32-bit number and
/// the job's kind in one byte (`OpJoin`, `server/internal/jobs/wire.go`).
pub const OP_JOB_JOIN: u16 = 0x70E1;

/// The request of a frame the game rules can judge (see [`crate::game`]):
/// using or learning a skill, or joining a job. `None` for any other opcode
/// and for a payload the server's own decoder would refuse as too short.
///
/// Only the front of the payload is read, as far as the id: what follows it
/// is the server's business.
pub fn game_request(opcode: u16, payload: &[u8]) -> Option<crate::game::GameRequest> {
    use crate::game::{GameRequest, JobKind};
    let number = |data: &[u8]| -> Option<i64> {
        let bytes: [u8; 8] = data.get(..8)?.try_into().ok()?;
        Some(i64::from_le_bytes(bytes))
    };
    match opcode {
        OP_LEARN_SKILL => {
            let (_character, rest) = take_string(payload)?;
            Some(GameRequest::LearnSkill(number(rest)?))
        }
        OP_USE_SKILL => {
            let (_character, rest) = take_string(payload)?;
            // The server reads the target's id too, and refuses a request
            // without one.
            number(rest.get(8..)?)?;
            Some(GameRequest::UseSkill(number(rest)?))
        }
        OP_JOB_JOIN => Some(GameRequest::JoinJob(JobKind::of(*payload.get(4)?))),
        _ => None,
    }
}

/// The longest user name [`login_username`] returns, in characters. A longer
/// one is cut: the name is kept for the operator's session list and events,
/// never used to decide.
pub const USERNAME_DISPLAY_MAX: usize = 64;

/// The user name of an [`OP_LOGIN`] payload, for display: exactly two
/// strings and nothing after them, as OpenSRO's server requires
/// (`DecodeLoginRequest`). `None` when the payload is not that shape.
///
/// The password is never returned, kept or logged. Control characters in the
/// name are replaced, so it is safe to print.
pub fn login_username(payload: &[u8]) -> Option<String> {
    let (name, rest) = take_string(payload)?;
    let (_password, rest) = take_string(rest)?;
    if !rest.is_empty() {
        return None;
    }
    Some(display_name(name))
}

/// A user name made safe to show: cut to [`USERNAME_DISPLAY_MAX`] characters,
/// control characters replaced.
fn display_name(name: &[u8]) -> String {
    String::from_utf8_lossy(name)
        .chars()
        .take(USERNAME_DISPLAY_MAX)
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

/// The user name of an [`OP_GATEWAY_LOGIN`] payload, for display: a content
/// id byte, two strings, and exactly the two bytes of the shard id, as
/// OpenSRO's server requires (`DecodeGatewayLoginRequest`). `None` when the
/// payload is not that shape. The password is never returned, kept or logged.
pub fn gateway_login_username(payload: &[u8]) -> Option<String> {
    let (_content_id, rest) = payload.split_first()?;
    let (name, rest) = take_string(rest)?;
    let (_password, rest) = take_string(rest)?;
    if rest.len() != 2 {
        return None;
    }
    Some(display_name(name))
}

/// Whether an [`OP_GATEWAY_LOGIN_ACK`] payload says the login was accepted:
/// its first byte is 1 for accepted and 2 for refused. `None` for an empty
/// payload or any other first byte.
pub fn gateway_login_ack_ok(payload: &[u8]) -> Option<bool> {
    match payload.first() {
        Some(1) => Some(true),
        Some(2) => Some(false),
        _ => None,
    }
}

/// Whether an [`OP_LOGIN_RESULT`] payload says the login was accepted.
/// `None` for an empty payload, which OpenSRO's decoder refuses.
pub fn login_result_ok(payload: &[u8]) -> Option<bool> {
    payload.first().map(|&b| b != 0)
}

/// A character entering the world, by name (`OpStart`,
/// `server/internal/session/lobby.go`): one string.
pub const OP_START: u16 = 0x7001;
/// The answer to [`OP_START`] (`OpStartResult`): `[1]`, or `[2, u16 code]`.
pub const OP_START_RESULT: u16 = 0xB001;
/// A character entering the world, by name (`OpEnterWorld`,
/// `server/internal/session/world.go`): one string and nothing after it.
pub const OP_ENTER_WORLD: u16 = 0x0020;
/// The answer to [`OP_ENTER_WORLD`] (`OpEnterWorldResult`): its first byte is
/// not zero when the character entered.
pub const OP_ENTER_WORLD_RESULT: u16 = 0x0021;
/// A chat line from a client (`OpChatSend`,
/// `server/internal/session/chat.go`): `u8 type, u8 index, string target,
/// string message`.
pub const OP_CHAT_SEND: u16 = 0x00A5;
/// A global chat line from a client (`OpChatGlobal`, the same file): the
/// 8-byte inventory slot of the item that pays for it, then the message.
pub const OP_CHAT_GLOBAL: u16 = 0x00A8;
/// The chat type OpenSRO's server gives a global line (`ChatGlobal`).
pub const CHAT_TYPE_GLOBAL: u8 = 0x06;

/// The longest chat text kept for the chat log, in characters. A longer one
/// is cut for the log; the frame itself is forwarded or refused whole.
pub const CHAT_TEXT_DISPLAY_MAX: usize = 512;

/// Text made safe to show: cut to `max` characters, control characters
/// replaced.
fn display_text(text: &[u8], max: usize) -> String {
    String::from_utf8_lossy(text)
        .chars()
        .take(max)
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// The character named by an [`OP_START`] or [`OP_ENTER_WORLD`] payload, for
/// display. `None` for another opcode or a payload that is not one string.
pub fn entering_character(opcode: u16, payload: &[u8]) -> Option<String> {
    if opcode != OP_START && opcode != OP_ENTER_WORLD {
        return None;
    }
    let (name, rest) = take_string(payload)?;
    if name.is_empty() || !rest.is_empty() {
        return None;
    }
    Some(display_name(name))
}

/// Whether an [`OP_START_RESULT`] or [`OP_ENTER_WORLD_RESULT`] payload says
/// the character entered. `None` for another opcode or an empty payload.
pub fn entered_world(opcode: u16, payload: &[u8]) -> Option<bool> {
    let first = *payload.first()?;
    match opcode {
        OP_START_RESULT => match first {
            1 => Some(true),
            2 => Some(false),
            _ => None,
        },
        OP_ENTER_WORLD_RESULT => Some(first != 0),
        _ => None,
    }
}

/// One chat line a client sent, as read from the wire for the chat rules and
/// the chat log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatSent {
    /// OpenSRO's chat type byte; [`CHAT_TYPE_GLOBAL`] for an
    /// [`OP_CHAT_GLOBAL`].
    pub kind: u8,
    /// Who a whisper is for; empty otherwise.
    pub target: String,
    /// The text, made safe to show.
    pub text: String,
}

/// A GM console line, client to server: `string name, string line`, then the
/// 8-byte id of the monster the client has selected (`OpGMCommand`,
/// `GMCommandRequest`, `server/internal/session/gm.go`).
pub const OP_GM_COMMAND: u16 = 0x00F1;

/// A GM console line a client sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GmCommand {
    /// The character the request names, made safe to show.
    pub character: String,
    /// The line as typed, made safe to show.
    pub line: String,
    /// The command: the line's first word as OpenSRO's server takes it
    /// (`Run`, `server/internal/gm/gm.go`: trimmed, one leading `/`
    /// removed, split at white space, lowered). Bytes that are not
    /// UTF-8 show as U+FFFD. Empty for a line of white space.
    pub word: String,
}

/// The GM console line of an [`OP_GM_COMMAND`] payload, in the shape OpenSRO's
/// server requires (`DecodeGMCommandRequest`: two strings, then at least the
/// 8 bytes of the selected monster). `None` for another opcode, another
/// shape, and for the empty line every client sends when it enters the world
/// to ask whether its account is a GM: that is not a command.
pub fn gm_command(opcode: u16, payload: &[u8]) -> Option<GmCommand> {
    if opcode != OP_GM_COMMAND {
        return None;
    }
    let (name, rest) = take_string(payload)?;
    let (line, rest) = take_string(rest)?;
    if rest.len() < 8 || line.is_empty() {
        return None;
    }
    let typed = String::from_utf8_lossy(line);
    let typed = typed.trim();
    let word = typed
        .strip_prefix('/')
        .unwrap_or(typed)
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_lowercase();
    Some(GmCommand {
        character: display_name(name),
        line: display_text(line, CHAT_TEXT_DISPLAY_MAX),
        word,
    })
}

/// The chat line of an [`OP_CHAT_SEND`] or [`OP_CHAT_GLOBAL`] payload, in the
/// shape OpenSRO's server requires (`DecodeChatSendRequest`,
/// `DecodeChatGlobalRequest`). `None` for another opcode or another shape:
/// the server refuses those itself.
pub fn chat_sent(opcode: u16, payload: &[u8]) -> Option<ChatSent> {
    match opcode {
        OP_CHAT_SEND => {
            let (&kind, rest) = payload.split_first()?;
            let (_index, rest) = rest.split_first()?;
            let (target, rest) = take_string(rest)?;
            let (text, rest) = take_string(rest)?;
            if !rest.is_empty() {
                return None;
            }
            Some(ChatSent {
                kind,
                target: display_name(target),
                text: display_text(text, CHAT_TEXT_DISPLAY_MAX),
            })
        }
        OP_CHAT_GLOBAL => {
            let rest = payload.get(8..)?;
            let (text, rest) = take_string(rest)?;
            if !rest.is_empty() {
                return None;
            }
            Some(ChatSent {
                kind: CHAT_TYPE_GLOBAL,
                target: String::new(),
                text: display_text(text, CHAT_TEXT_DISPLAY_MAX),
            })
        }
        _ => None,
    }
}

/// The error code of an [`OP_GATEWAY_LOGIN_ACK`] that refuses a login for a
/// wrong name or password (`LoginErrPassword`, `loginack.go`).
const LOGIN_ERR_PASSWORD: u8 = 1;
/// The account is blocked; a block kind follows (`LoginErrBlocked`).
const LOGIN_ERR_BLOCKED: u8 = 2;
/// The account is already connected (`LoginErrAlreadyConnected`).
const LOGIN_ERR_ALREADY_CONNECTED: u8 = 3;
/// The gateway's generic failure (`LoginErrFailed`).
const LOGIN_ERR_FAILED: u8 = 6;
/// Too many accounts from the address (`LoginErrIPLimit`).
const LOGIN_ERR_IP_LIMIT: u8 = 8;
/// The block kind that carries a reason and an end time
/// (`LoginBlockPunished`).
const LOGIN_BLOCK_PUNISHED: u8 = 1;
/// The block kind for a server under inspection (`LoginBlockInspection`).
const LOGIN_BLOCK_INSPECTION: u8 = 2;
/// What OpenSRO's server writes in an [`OP_LOGIN_RESULT`] when it is under
/// inspection (`LoginRefusedInspection`,
/// `server/internal/session/serverstatus.go`).
const LEGACY_INSPECTION: &str =
    "Cannot connect to the server because the server is now in inspection.";
/// What OpenSRO's server writes in an [`OP_LOGIN_RESULT`] for a wrong name
/// or password (`LegacyReason`, `server/internal/session/loginservice.go`).
const LEGACY_WRONG_PASSWORD: &[u8] = b"invalid username or password";

/// Whether an [`OP_GATEWAY_LOGIN_ACK`] payload refuses the login for a wrong
/// name or password: `[2, 1, ..]`. Any other refusal (full, blocked, already
/// connected) is not a wrong guess.
pub fn gateway_login_ack_wrong_password(payload: &[u8]) -> bool {
    payload.len() >= 2 && payload[0] == 2 && payload[1] == LOGIN_ERR_PASSWORD
}

/// Whether an [`OP_LOGIN_RESULT`] payload refuses the login for a wrong name
/// or password. The older answer carries only words, so this goes by the
/// words OpenSRO's server writes (`LegacyReason`): a server that words it
/// differently is not counted.
pub fn login_result_wrong_password(payload: &[u8]) -> bool {
    let Some((&0, rest)) = payload.split_first() else {
        return false;
    };
    take_string(rest).is_some_and(|(reason, _)| reason.starts_with(LEGACY_WRONG_PASSWORD))
}

/// The longest ban reason sent to a client, in bytes.
pub const REFUSAL_REASON_MAX: usize = 200;

/// A wall-clock time, in UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Civil {
    year: u16,
    month: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
}

/// What "until lifted" is written as where the wire needs an end time.
const NEVER: Civil = Civil {
    year: 9999,
    month: 12,
    day: 31,
    hour: 23,
    minute: 59,
    second: 59,
};

/// Unix seconds as a date and time in UTC, by the proleptic Gregorian
/// calendar. A time past the year 9999 is [`NEVER`].
fn civil(unix: u64) -> Civil {
    let days = unix / 86_400;
    let secs = unix % 86_400;
    // Days since 0000-03-01, then the era of 400 years it falls in.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + u64::from(month <= 2);
    if year > 9999 {
        return NEVER;
    }
    Civil {
        year: year as u16,
        month: month as u16,
        day: day as u16,
        hour: (secs / 3_600) as u16,
        minute: (secs % 3_600 / 60) as u16,
        second: (secs % 60) as u16,
    }
}

/// A ban's reason as the wire carries it: printable ASCII, at most
/// [`REFUSAL_REASON_MAX`] bytes. The client's strings on this message are
/// single-byte, so a character outside ASCII is sent as `?`.
fn refusal_reason(reason: &str) -> Vec<u8> {
    reason
        .chars()
        .take(REFUSAL_REASON_MAX)
        .map(|c| {
            if c.is_ascii() && !c.is_ascii_control() {
                c as u8
            } else {
                b'?'
            }
        })
        .collect()
}

/// The answer the filter gives a login it refuses itself: the opcode and
/// payload OpenSRO's server would answer `request_opcode` with for the same
/// outcome, so the client shows its own message for it.
///
/// For [`OP_GATEWAY_LOGIN`] (`LoginAck.Encode`, `loginack.go`):
///
/// | refusal | payload |
/// |---|---|
/// | banned | `[2, 2, 1, reason, end time]`: blocked, with the reason and when it ends |
/// | maintenance | `[2, 2, 2]`: blocked, the server is under inspection |
/// | not from this address | `[2, 6]`: the generic failure |
/// | too many logins of the account | `[2, 3]`: already connected |
/// | too many accounts from the address | `[2, 8]`: the per-address limit |
///
/// The end time is six `u16` (year, month, day, hour, minute, second) and a
/// `u32` fraction, in UTC; OpenSRO's server sends its own local time there.
/// A ban until lifted is sent as ending 9999-12-31.
///
/// For [`OP_LOGIN`]: `[0, reason]`, the reason in words
/// (`LoginResult`, `login.go`).
pub fn login_refusal_answer(request_opcode: u16, refusal: &LoginRefusal) -> (u16, Vec<u8>) {
    if request_opcode == OP_GATEWAY_LOGIN {
        let mut out = vec![2u8];
        match refusal {
            LoginRefusal::Banned {
                reason,
                expires_unix,
            } => {
                out.extend_from_slice(&[LOGIN_ERR_BLOCKED, LOGIN_BLOCK_PUNISHED]);
                put_string(&mut out, &refusal_reason(reason));
                let end = expires_unix.map_or(NEVER, civil);
                for field in [
                    end.year, end.month, end.day, end.hour, end.minute, end.second,
                ] {
                    out.extend_from_slice(&field.to_le_bytes());
                }
                out.extend_from_slice(&0u32.to_le_bytes());
            }
            LoginRefusal::Maintenance => {
                out.extend_from_slice(&[LOGIN_ERR_BLOCKED, LOGIN_BLOCK_INSPECTION]);
            }
            LoginRefusal::AddressNotAllowed => out.push(LOGIN_ERR_FAILED),
            LoginRefusal::TooManySessions => out.push(LOGIN_ERR_ALREADY_CONNECTED),
            LoginRefusal::TooManyAccounts => out.push(LOGIN_ERR_IP_LIMIT),
        }
        return (OP_GATEWAY_LOGIN_ACK, out);
    }
    let words = match refusal {
        LoginRefusal::Banned {
            reason,
            expires_unix,
        } => {
            let mut words = String::from("account blocked");
            let reason = String::from_utf8_lossy(&refusal_reason(reason)).into_owned();
            if !reason.is_empty() {
                words.push_str(": ");
                words.push_str(&reason);
            }
            if let Some(at) = expires_unix {
                let end = civil(*at);
                words.push_str(&format!(
                    " (until {:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC)",
                    end.year, end.month, end.day, end.hour, end.minute, end.second
                ));
            }
            words
        }
        LoginRefusal::Maintenance => LEGACY_INSPECTION.to_string(),
        LoginRefusal::AddressNotAllowed => "login failed".to_string(),
        LoginRefusal::TooManySessions => "this account is already connected".to_string(),
        LoginRefusal::TooManyAccounts => {
            "too many accounts are connected from your address".to_string()
        }
    };
    let mut out = vec![0u8];
    put_string(&mut out, words.as_bytes());
    (OP_LOGIN_RESULT, out)
}

/// The front-end theme an operator brands the client's login screen with:
/// the [`OP_FRONT_END_THEME`] payload.
///
/// Every value is a name the client resolves inside a fixed folder of its
/// own, so each is held to the pattern OpenSRO's server holds it to
/// (`NewFrontEndTheme`). An empty field means "not set": the client uses its
/// own default.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Theme {
    /// The title intro: a short name (letters, digits, `_`, `-`), or the
    /// archive path `script\intro\<name>.txt`.
    pub intro: String,
    /// The title music's file name, ending `.ogg`.
    pub bgm: String,
    /// A logo file name inside the client's `custom/frontend/` folder,
    /// ending `.png` or `.ddj`.
    pub logo: String,
    /// One line of text for the bottom band, at most 200 characters.
    pub copyright: String,
    /// The top band's art, named as `logo` is.
    pub band_top: String,
    /// The bottom band's art, named as `logo` is.
    pub band_bottom: String,
}

/// The most characters a theme's copyright line holds.
pub const THEME_COPYRIGHT_MAX_CHARS: usize = 200;

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

fn strip_suffix_ignore_case<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let cut = s.len().checked_sub(suffix.len())?;
    if !s.is_char_boundary(cut) {
        return None;
    }
    let (head, tail) = s.split_at(cut);
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

fn strip_prefix_ignore_case<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    if s.len() < prefix.len() || !s.is_char_boundary(prefix.len()) {
        return None;
    }
    let (head, tail) = s.split_at(prefix.len());
    head.eq_ignore_ascii_case(prefix).then_some(tail)
}

fn valid_intro(s: &str) -> bool {
    // ^[A-Za-z0-9_-]{1,64}$
    if (1..=64).contains(&s.len()) && s.chars().all(is_word) {
        return true;
    }
    // (?i)^script\\intro\\([A-Za-z0-9_ -]{1,64})\.txt$
    let Some(rest) = strip_prefix_ignore_case(s, "script\\intro\\") else {
        return false;
    };
    let Some(name) = strip_suffix_ignore_case(rest, ".txt") else {
        return false;
    };
    (1..=64).contains(&name.len()) && name.chars().all(|c| is_word(c) || c == ' ')
}

fn valid_bgm(s: &str) -> bool {
    // (?i)^[A-Za-z0-9_ .-]{1,64}\.ogg$, and no ".."
    let Some(stem) = strip_suffix_ignore_case(s, ".ogg") else {
        return false;
    };
    (1..=64).contains(&stem.len())
        && stem.chars().all(|c| is_word(c) || c == ' ' || c == '.')
        && !s.contains("..")
}

fn valid_image(s: &str) -> bool {
    // (?i)^[A-Za-z0-9_-]{1,64}\.(png|ddj)$
    let stem = strip_suffix_ignore_case(s, ".png").or_else(|| strip_suffix_ignore_case(s, ".ddj"));
    match stem {
        Some(stem) => (1..=64).contains(&stem.len()) && stem.chars().all(is_word),
        None => false,
    }
}

impl Theme {
    /// Why this theme cannot be served (`Ok` when it can). OpenSRO's server
    /// drops a bad value with a warning; a filter's configuration is refused
    /// instead, so an operator's typing error is seen at once.
    pub fn validate(&self) -> Result<(), String> {
        if !self.intro.is_empty() && !valid_intro(&self.intro) {
            return Err(format!(
                "intro {:?} is not a valid intro name (letters, digits, _ and - only, or script\\intro\\<name>.txt)",
                self.intro
            ));
        }
        if !self.bgm.is_empty() && !valid_bgm(&self.bgm) {
            return Err(format!(
                "bgm {:?} is not a valid music file name (letters, digits, space, _ . -, ending .ogg, no \"..\")",
                self.bgm
            ));
        }
        for (key, value) in [
            ("logo", &self.logo),
            ("band_top", &self.band_top),
            ("band_bottom", &self.band_bottom),
        ] {
            if !value.is_empty() && !valid_image(value) {
                return Err(format!(
                    "{key} {value:?} is not a valid image file name (letters, digits, _ and -, ending .png or .ddj)"
                ));
            }
        }
        if self.copyright.chars().any(|c| c.is_control()) {
            return Err("copyright holds a control character; it is one line of text".to_string());
        }
        if self.copyright != self.copyright.trim() {
            return Err("copyright starts or ends with white space".to_string());
        }
        let n = self.copyright.chars().count();
        if n > THEME_COPYRIGHT_MAX_CHARS {
            return Err(format!(
                "copyright is {n} characters; the most is {THEME_COPYRIGHT_MAX_CHARS}"
            ));
        }
        Ok(())
    }

    /// The theme as the wire's JSON object: exactly these nine keys, in this
    /// order, the two reserved ones null (`frontEndThemeJSON`).
    fn json(&self) -> String {
        let mut out = String::from("{\"v\":1");
        for (key, value) in [
            ("intro", &self.intro),
            ("bgm", &self.bgm),
            ("logo", &self.logo),
            ("copyright", &self.copyright),
            ("band_top", &self.band_top),
            ("band_bottom", &self.band_bottom),
        ] {
            out.push_str(",\"");
            out.push_str(key);
            out.push_str("\":");
            json_string(&mut out, value);
        }
        out.push_str(",\"charselect\":null,\"create\":null}");
        out
    }

    /// The [`OP_FRONT_END_THEME`] payload: a `u16` little-endian byte length,
    /// then that many bytes of JSON. Refuses a theme [`Theme::validate`]
    /// refuses, so nothing unsafe reaches a client.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.validate()?;
        let json = self.json();
        let mut out = Vec::with_capacity(2 + json.len());
        // A valid theme is six names of at most 77 bytes and 200 characters.
        put_string(&mut out, json.as_bytes());
        Ok(out)
    }
}

/// Appends `s` as a JSON string.
fn json_string(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

/// The most packs a manifest names.
pub const MAX_PACKS: usize = 32;
/// The longest pack name, in bytes.
pub const MAX_PACK_NAME_LEN: usize = 64;
/// The longest pack URL, in bytes.
pub const MAX_PACK_URL_LEN: usize = 512;
/// The largest pack: 4 GiB.
pub const MAX_PACK_SIZE: u64 = 4 << 30;
/// The most a manifest's packs total: 16 GiB.
pub const MAX_PACKS_TOTAL: u64 = 16 << 30;

/// The client's base archives (`assetfs.BaseNames`). A pack may not carry
/// one of these names: the client would read it as a base archive.
pub const BASE_ARCHIVE_NAMES: [&str; 5] = ["Data", "Map", "Media", "Music", "Particles"];

const MANIFEST_VERSION: u8 = 1;
const FLAG_REQUIRED: u8 = 1 << 0;
const FLAG_LOCAL_EXTRAS: u8 = 1 << 1;

/// One required pack as the manifest names it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    /// A file name ending `.pk3` or `.zip`, with no folder.
    pub name: String,
    /// The file's size in bytes.
    pub size: u64,
    /// The SHA-256 of the whole file.
    pub sha256: [u8; 32],
    /// Where the client downloads it from. Empty: only from the listener at
    /// [`PackManifest::http_port`] on the host the client connected to.
    pub url: String,
}

/// The [`OP_CLIENT_PACKS`] payload: the asset packs a client must load
/// (`clientpacks.Manifest`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PackManifest {
    /// The server names its packs: the client layers exactly these over its
    /// base archives. Clear: no packs are named and the client keeps its own.
    pub required: bool,
    /// The client may also keep its own packs and its `custom/` folder.
    pub local_extras: bool,
    /// The port of the pack listener on the host the client connected to
    /// (0: none).
    pub http_port: u16,
    /// The packs, lowest layer first.
    pub packs: Vec<Pack>,
}

/// Why `name` cannot be a pack's name (`None` when it can): ASCII letters,
/// digits, `_`, `-` and `.`, not starting with a dot, ending `.pk3` or `.zip`
/// in any case, at most 64 bytes, no `..`, and not a base archive's name
/// (`clientpacks.ValidName`).
pub fn pack_name_problem(name: &str) -> Option<String> {
    if name.is_empty() || name.len() > MAX_PACK_NAME_LEN {
        return Some(format!("a pack name is 1-{MAX_PACK_NAME_LEN} bytes"));
    }
    // ^[A-Za-z0-9_-][A-Za-z0-9_.-]{0,59}\.(?i:pk3|zip)$
    let stem =
        strip_suffix_ignore_case(name, ".pk3").or_else(|| strip_suffix_ignore_case(name, ".zip"));
    let shape_ok = match stem {
        Some(stem) => {
            let mut chars = stem.chars();
            let first_ok = chars.next().is_some_and(is_word);
            first_ok && stem.len() <= 60 && chars.all(|c| is_word(c) || c == '.')
        }
        None => false,
    };
    if !shape_ok {
        return Some(
            "a pack name is letters, digits, _ - and . (not first), ending .pk3 or .zip"
                .to_string(),
        );
    }
    if name.contains("..") {
        return Some("a pack name may not hold \"..\"".to_string());
    }
    let stem = &name[..name.len() - 4];
    if BASE_ARCHIVE_NAMES
        .iter()
        .any(|base| base.eq_ignore_ascii_case(stem))
    {
        return Some(format!("{name:?} is a base archive's name, not a pack's"));
    }
    None
}

/// Why `raw` cannot be a pack's URL (`None` when it can): `http://` or
/// `https://`, printable ASCII without spaces, a host, no user name or
/// password, no fragment, at most 512 bytes (`clientpacks.ValidURL`).
pub fn pack_url_problem(raw: &str) -> Option<String> {
    if raw.len() > MAX_PACK_URL_LEN {
        return Some(format!("a URL is at most {MAX_PACK_URL_LEN} bytes"));
    }
    if raw.bytes().any(|b| b <= 0x20 || b >= 0x7f) {
        return Some("a URL is printable ASCII without spaces".to_string());
    }
    let rest = strip_prefix_ignore_case(raw, "https://")
        .or_else(|| strip_prefix_ignore_case(raw, "http://"));
    let Some(rest) = rest else {
        return Some("a URL is http:// or https://".to_string());
    };
    if raw.contains('#') {
        return Some("a URL may not carry a fragment".to_string());
    }
    let authority = rest.split(['/', '?']).next().unwrap_or("");
    if authority.contains('@') {
        return Some("a URL may not carry a user name or password".to_string());
    }
    // The host is the authority without its port; an IPv6 host is bracketed.
    let host = if let Some(v6) = authority.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return Some("a URL names a host".to_string());
    }
    None
}

impl PackManifest {
    /// Why this manifest cannot go on the wire (`Ok` when it can)
    /// (`Manifest.Check`).
    pub fn check(&self) -> Result<(), String> {
        if !self.required {
            if !self.packs.is_empty() || self.local_extras || self.http_port != 0 {
                return Err(
                    "a manifest that names no packs carries no packs, extras or port".to_string(),
                );
            }
            return Ok(());
        }
        if self.packs.len() > MAX_PACKS {
            return Err(format!("{} packs, at most {MAX_PACKS}", self.packs.len()));
        }
        let mut seen: Vec<String> = Vec::with_capacity(self.packs.len());
        let mut total: u64 = 0;
        for p in &self.packs {
            if let Some(why) = pack_name_problem(&p.name) {
                return Err(format!("pack {:?}: {why}", p.name));
            }
            let key = p.name.to_ascii_lowercase();
            if seen.contains(&key) {
                return Err(format!("pack {:?} named twice (case ignored)", p.name));
            }
            seen.push(key);
            if p.size < 1 || p.size > MAX_PACK_SIZE {
                return Err(format!(
                    "pack {:?}: size {}, want 1-{MAX_PACK_SIZE}",
                    p.name, p.size
                ));
            }
            total += p.size;
            if !p.url.is_empty() {
                if let Some(why) = pack_url_problem(&p.url) {
                    return Err(format!("pack {:?}: URL {:?}: {why}", p.name, p.url));
                }
            } else if self.http_port == 0 {
                return Err(format!(
                    "pack {:?} has no URL and no pack listener is named",
                    p.name
                ));
            }
        }
        if total > MAX_PACKS_TOTAL {
            return Err(format!(
                "the packs total {total} bytes, at most {MAX_PACKS_TOTAL}"
            ));
        }
        Ok(())
    }

    /// The payload, all little-endian (`Manifest.Encode`):
    ///
    /// ```text
    /// u8 version (1) | u8 flags | u16 http_port | u8 count |
    /// count x ( u8 name_len | name | u64 size | sha256[32] | u16 url_len | url )
    /// ```
    ///
    /// Refuses a manifest [`PackManifest::check`] refuses.
    pub fn encode(&self) -> Result<Vec<u8>, String> {
        self.check()?;
        let mut flags = 0u8;
        if self.required {
            flags |= FLAG_REQUIRED;
        }
        if self.local_extras {
            flags |= FLAG_LOCAL_EXTRAS;
        }
        let mut out = vec![MANIFEST_VERSION, flags];
        out.extend_from_slice(&self.http_port.to_le_bytes());
        // check() bounds the count at 32, a name at 64 and a URL at 512.
        out.push(self.packs.len() as u8);
        for p in &self.packs {
            out.push(p.name.len() as u8);
            out.extend_from_slice(p.name.as_bytes());
            out.extend_from_slice(&p.size.to_le_bytes());
            out.extend_from_slice(&p.sha256);
            put_string(&mut out, p.url.as_bytes());
        }
        Ok(out)
    }

    /// Parses a payload strictly: version 1, no unknown flag bit, no
    /// trailing byte, and everything [`PackManifest::check`] asks
    /// (`clientpacks.Decode`).
    pub fn decode(data: &[u8]) -> Result<Self, String> {
        if data.len() < 5 {
            return Err("truncated header".to_string());
        }
        if data[0] != MANIFEST_VERSION {
            return Err(format!("version {}, want {MANIFEST_VERSION}", data[0]));
        }
        let flags = data[1];
        let unknown = flags & !(FLAG_REQUIRED | FLAG_LOCAL_EXTRAS);
        if unknown != 0 {
            return Err(format!("unknown flag bits 0x{unknown:02x}"));
        }
        let count = usize::from(data[4]);
        if count > MAX_PACKS {
            return Err(format!("{count} packs, at most {MAX_PACKS}"));
        }
        let mut m = PackManifest {
            required: flags & FLAG_REQUIRED != 0,
            local_extras: flags & FLAG_LOCAL_EXTRAS != 0,
            http_port: u16::from_le_bytes([data[2], data[3]]),
            packs: Vec::with_capacity(count),
        };
        let mut rest = &data[5..];
        for i in 0..count {
            let Some((&name_len, after)) = rest.split_first() else {
                return Err(format!("pack {i}: truncated name length"));
            };
            let name_len = usize::from(name_len);
            if after.len() < name_len {
                return Err(format!("pack {i}: truncated name"));
            }
            let (name, after) = after.split_at(name_len);
            let name = std::str::from_utf8(name)
                .map_err(|_| format!("pack {i}: the name is not UTF-8"))?
                .to_string();
            if after.len() < 8 + 32 {
                return Err(format!("pack {i}: truncated size or hash"));
            }
            let (size, after) = after.split_at(8);
            let size = u64::from_le_bytes(size.try_into().expect("8 bytes"));
            let (hash, after) = after.split_at(32);
            let sha256: [u8; 32] = hash.try_into().expect("32 bytes");
            let Some((url, after)) = take_string(after) else {
                return Err(format!("pack {i}: truncated URL"));
            };
            let url = std::str::from_utf8(url)
                .map_err(|_| format!("pack {i}: the URL is not UTF-8"))?
                .to_string();
            m.packs.push(Pack {
                name,
                size,
                sha256,
                url,
            });
            rest = after;
        }
        if !rest.is_empty() {
            return Err(format!("{} trailing byte(s)", rest.len()));
        }
        m.check()?;
        Ok(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn login(name: &[u8], password: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        put_string(&mut out, name);
        put_string(&mut out, password);
        out
    }

    fn string(s: &str) -> Vec<u8> {
        let mut out = Vec::new();
        put_string(&mut out, s.as_bytes());
        out
    }

    #[test]
    fn reads_the_character_entering_the_world() {
        for opcode in [OP_START, OP_ENTER_WORLD] {
            assert_eq!(
                entering_character(opcode, &string("Pain")),
                Some("Pain".to_string())
            );
            // Anything after the name, or no name, is not that message.
            let mut extra = string("Pain");
            extra.push(0);
            assert_eq!(entering_character(opcode, &extra), None);
            assert_eq!(entering_character(opcode, &string("")), None);
            assert_eq!(entering_character(opcode, &[4, 0, b'P']), None);
        }
        assert_eq!(entering_character(OP_LOGIN, &string("Pain")), None);

        assert_eq!(entered_world(OP_START_RESULT, &[1]), Some(true));
        assert_eq!(entered_world(OP_START_RESULT, &[2, 5, 0]), Some(false));
        assert_eq!(entered_world(OP_START_RESULT, &[9]), None);
        assert_eq!(entered_world(OP_ENTER_WORLD_RESULT, &[1, 0, 0]), Some(true));
        assert_eq!(
            entered_world(OP_ENTER_WORLD_RESULT, &[0, 3, 0]),
            Some(false)
        );
        assert_eq!(entered_world(OP_ENTER_WORLD_RESULT, &[]), None);
        assert_eq!(entered_world(OP_LOGIN_RESULT, &[1]), None);
    }

    #[test]
    fn reads_skill_and_job_requests_as_the_server_does() {
        use crate::game::{GameRequest, JobKind};
        let mut learn = Vec::new();
        put_string(&mut learn, b"Nagato");
        learn.extend(1201i64.to_le_bytes());
        assert_eq!(
            game_request(OP_LEARN_SKILL, &learn),
            Some(GameRequest::LearnSkill(1201))
        );
        // The server ignores what follows the id of a learn request.
        learn.push(9);
        assert_eq!(
            game_request(OP_LEARN_SKILL, &learn),
            Some(GameRequest::LearnSkill(1201))
        );
        assert_eq!(
            game_request(OP_LEARN_SKILL, &learn[..learn.len() - 2]),
            None
        );

        let mut cast = Vec::new();
        put_string(&mut cast, b"Nagato");
        cast.extend(77i64.to_le_bytes());
        // Without the target's id the server refuses it: not a request.
        assert_eq!(game_request(OP_USE_SKILL, &cast), None);
        cast.extend(4004i64.to_le_bytes());
        assert_eq!(
            game_request(OP_USE_SKILL, &cast),
            Some(GameRequest::UseSkill(77))
        );
        // With the target type and a ground point after it.
        cast.push(2);
        cast.extend([0u8; 12]);
        assert_eq!(
            game_request(OP_USE_SKILL, &cast),
            Some(GameRequest::UseSkill(77))
        );
        assert_eq!(game_request(OP_USE_SKILL, &[5, 0, b'x']), None);

        let join = |kind: u8| {
            let mut payload = 31u32.to_le_bytes().to_vec();
            payload.push(kind);
            payload
        };
        assert_eq!(
            game_request(OP_JOB_JOIN, &join(2)),
            Some(GameRequest::JoinJob(Some(JobKind::Thief)))
        );
        assert_eq!(
            game_request(OP_JOB_JOIN, &join(9)),
            Some(GameRequest::JoinJob(None))
        );
        assert_eq!(game_request(OP_JOB_JOIN, &join(2)[..4]), None);
        assert_eq!(game_request(OP_CHAT_SEND, &cast), None);
        // The names the table gives these opcodes are the ones read here.
        assert_eq!(opcode_name(OP_LEARN_SKILL), Some("learn skill"));
        assert_eq!(opcode_name(OP_USE_SKILL), Some("use skill"));
        assert_eq!(opcode_name(OP_JOB_JOIN), Some("jobs join"));
    }

    #[test]
    fn names_the_opcodes_as_opensro_does() {
        // Every line of the table is read, and no opcode is there twice.
        let lines = OPCODE_NAMES
            .lines()
            .filter(|line| !line.starts_with('#'))
            .count();
        let names = opcode_names();
        assert_eq!(names.len(), lines);
        assert!(names.len() > 400);
        assert!(names.windows(2).all(|pair| pair[0].0 < pair[1].0));
        assert!(names.iter().all(|(_, name)| !name.is_empty()));
        // The numbers this file names itself are the table's.
        assert_eq!(opcode_name(OP_LOGIN), Some("login"));
        assert_eq!(opcode_name(OP_GATEWAY_LOGIN), Some("gateway login"));
        assert_eq!(opcode_name(OP_DEVICE_HELLO), Some("device hello"));
        assert_eq!(opcode_name(OP_BOT_HELLO), Some("bot hello"));
        assert_eq!(opcode_name(OP_BOT_ANSWER), Some("bot answer"));
        assert_eq!(opcode_name(OP_CHAT_SEND), Some("chat send"));
        assert_eq!(opcode_name(OP_GM_COMMAND), Some("gm command"));
        assert_eq!(opcode_name(0x7777), None);
    }

    #[test]
    fn reads_a_bot_hello_and_its_answer_as_the_server_does() {
        // The vectors of OpenSRO's document.
        assert_eq!(
            bot_hello(OP_BOT_HELLO, &[1, 1, 1]),
            Some(BotHello {
                kind: BotKind::External,
                on: true
            })
        );
        assert_eq!(
            bot_hello(OP_BOT_HELLO, &[1, 3, 0]),
            Some(BotHello {
                kind: BotKind::Builtin,
                on: false
            })
        );
        assert_eq!(BotKind::BesideClient.as_str(), "beside-client");
        assert_eq!(
            serde_json::to_string(&BotKind::BesideClient).unwrap(),
            r#""beside-client""#
        );
        // What the server ignores is no hello.
        for bad in [
            &[2u8, 1, 1][..],
            &[1, 0, 1],
            &[1, 4, 1],
            &[1, 1, 2],
            &[1, 1],
            &[1, 1, 1, 0],
            &[],
        ] {
            assert_eq!(bot_hello(OP_BOT_HELLO, bad), None, "{bad:?}");
        }
        assert_eq!(bot_hello(OP_DEVICE_HELLO, &[1, 1, 1]), None);

        assert_eq!(
            bot_answer(OP_BOT_ANSWER, &[1, 1, 1]),
            Some(BotVerdict::Accepted)
        );
        assert_eq!(
            bot_answer(OP_BOT_ANSWER, &[1, 3, 2]),
            Some(BotVerdict::BuiltinOnly)
        );
        assert_eq!(
            bot_answer(OP_BOT_ANSWER, &[1, 2, 3]),
            Some(BotVerdict::Refused)
        );
        assert_eq!(
            bot_answer(OP_BOT_ANSWER, &[1, 4, 1]),
            Some(BotVerdict::AddressLimit)
        );
        assert_eq!(BotVerdict::AddressLimit.as_str(), "address_limit");
        for bad in [&[2u8, 1, 1][..], &[1, 0, 1], &[1, 5, 1], &[1, 1], &[]] {
            assert_eq!(bot_answer(OP_BOT_ANSWER, bad), None, "{bad:?}");
        }
        assert_eq!(bot_answer(OP_BOT_HELLO, &[1, 1, 1]), None);
    }

    #[test]
    fn reads_a_device_hello_as_its_tag() {
        let mut hello = vec![1u8];
        hello.extend((0u8..32).map(|i| i.wrapping_mul(17).wrapping_add(0xA0)));
        assert_eq!(
            device_tag(OP_DEVICE_HELLO, &hello).as_deref(),
            Some("a0b1c2d3e4f5")
        );
        // What the server would not read is no device.
        let mut other_version = hello.clone();
        other_version[0] = 2;
        assert_eq!(device_tag(OP_DEVICE_HELLO, &other_version), None);
        assert_eq!(device_tag(OP_DEVICE_HELLO, &hello[..32]), None);
        let mut long = hello.clone();
        long.push(0);
        assert_eq!(device_tag(OP_DEVICE_HELLO, &long), None);
        let mut zero = vec![1u8];
        zero.extend([0u8; 32]);
        assert_eq!(device_tag(OP_DEVICE_HELLO, &zero), None);
        assert_eq!(device_tag(OP_DEVICE_HELLO, &[]), None);
        assert_eq!(device_tag(OP_LOGIN, &hello), None);
    }

    #[test]
    fn reads_a_gm_console_line() {
        let request = |line: &[u8]| {
            let mut p = string("Nagato");
            p.extend_from_slice(&(line.len() as u16).to_le_bytes());
            p.extend_from_slice(line);
            p.extend_from_slice(&0i64.to_le_bytes());
            p
        };
        let got = gm_command(OP_GM_COMMAND, &request(b"/Give 1203 5")).unwrap();
        assert_eq!(got.character, "Nagato");
        assert_eq!(got.line, "/Give 1203 5");
        assert_eq!(got.word, "give");
        // As the server reads it: trimmed, then one slash goes.
        let word = |line: &[u8]| gm_command(OP_GM_COMMAND, &request(line)).unwrap().word;
        assert_eq!(word(b"heal"), "heal");
        assert_eq!(word(b"//heal"), "/heal");
        assert_eq!(word(b" /heal "), "heal");
        assert_eq!(word(b"/ heal"), "heal");
        assert_eq!(word(b"   "), "");
        assert_eq!(word(b"/"), "");
        assert_eq!(
            gm_command(OP_GM_COMMAND, &request(b"/g\xffve"))
                .unwrap()
                .word,
            "g\u{fffd}ve"
        );
        // The probe every client sends is not a command.
        assert_eq!(gm_command(OP_GM_COMMAND, &request(b"")), None);
        // Short of the selected monster, the server refuses it itself.
        let whole = request(b"/heal");
        assert_eq!(gm_command(OP_GM_COMMAND, &whole[..whole.len() - 1]), None);
        assert_eq!(gm_command(OP_CHAT_SEND, &whole), None);
    }

    #[test]
    fn reads_a_chat_line() {
        let mut payload = vec![0x02, 7];
        payload.extend(string("Konan"));
        payload.extend(string("hello\nthere"));
        assert_eq!(
            chat_sent(OP_CHAT_SEND, &payload),
            Some(ChatSent {
                kind: 0x02,
                target: "Konan".into(),
                text: "hello there".into(),
            })
        );
        payload.push(0);
        assert_eq!(chat_sent(OP_CHAT_SEND, &payload), None);
        assert_eq!(chat_sent(OP_CHAT_SEND, &[1]), None);

        let mut global = 13i64.to_le_bytes().to_vec();
        global.extend(string("selling sword"));
        assert_eq!(
            chat_sent(OP_CHAT_GLOBAL, &global),
            Some(ChatSent {
                kind: CHAT_TYPE_GLOBAL,
                target: String::new(),
                text: "selling sword".into(),
            })
        );
        assert_eq!(chat_sent(OP_CHAT_GLOBAL, &global[..7]), None);
        assert_eq!(chat_sent(OP_LOGIN, &global), None);

        // A long line is cut for the log.
        let mut long = vec![0x01, 0];
        long.extend(string(""));
        long.extend(string(&"x".repeat(2000)));
        assert_eq!(
            chat_sent(OP_CHAT_SEND, &long).unwrap().text.chars().count(),
            CHAT_TEXT_DISPLAY_MAX
        );
    }

    #[test]
    fn reads_the_user_name_of_a_login() {
        assert_eq!(
            login_username(&login(b"Pain", b"hunter2")).as_deref(),
            Some("Pain")
        );
        assert_eq!(login_username(&login(b"", b"")).as_deref(), Some(""));
    }

    #[test]
    fn refuses_a_login_of_another_shape() {
        let good = login(b"Pain", b"hunter2");
        // One string only, a cut payload, a trailing byte.
        assert_eq!(login_username(&good[..6]), None);
        assert_eq!(login_username(&good[..good.len() - 1]), None);
        let mut trailing = good.clone();
        trailing.push(0);
        assert_eq!(login_username(&trailing), None);
        assert_eq!(login_username(&[]), None);
        assert_eq!(login_username(&[5]), None);
        // A declared length past the end.
        assert_eq!(login_username(&[0xFF, 0xFF, b'a']), None);
    }

    #[test]
    fn a_user_name_is_safe_to_print() {
        let name = login_username(&login(b"a\x1b[31m\nb\x00", b"p")).unwrap();
        assert!(name.chars().all(|c| !c.is_control()), "{name:?}");
        let long = login_username(&login(&[b'x'; 500], b"p")).unwrap();
        assert_eq!(long.chars().count(), USERNAME_DISPLAY_MAX);
        // Bytes that are not UTF-8 do not make it fail.
        assert!(login_username(&login(&[0xFF, 0xFE], b"p")).is_some());
    }

    #[test]
    fn reads_a_login_result() {
        // encodeOKReason: the ok byte, then the reason string.
        assert_eq!(login_result_ok(&[1, 0, 0]), Some(true));
        assert_eq!(login_result_ok(&[0, 3, 0, b'b', b'a', b'd']), Some(false));
        assert_eq!(login_result_ok(&[]), None);
    }

    fn gateway_login(name: &[u8], password: &[u8]) -> Vec<u8> {
        let mut p = vec![22u8];
        put_string(&mut p, name);
        put_string(&mut p, password);
        p.extend_from_slice(&64u16.to_le_bytes());
        p
    }

    #[test]
    fn reads_the_user_name_of_the_current_login() {
        let good = gateway_login(b"Pain", b"hunter2");
        assert_eq!(gateway_login_username(&good).as_deref(), Some("Pain"));
        // The shard id must end it: one byte short, or one byte more, is not
        // a login the server would read.
        assert_eq!(gateway_login_username(&good[..good.len() - 1]), None);
        let mut trailing = good.clone();
        trailing.push(0);
        assert_eq!(gateway_login_username(&trailing), None);
        assert_eq!(gateway_login_username(&[]), None);
        assert_eq!(gateway_login_username(&[22]), None);
        // The older login's payload is not this one's, nor the reverse.
        assert_eq!(gateway_login_username(&login(b"Pain", b"hunter2")), None);
        assert_eq!(login_username(&good), None);
        let odd = gateway_login_username(&gateway_login(b"a\nb", b"p")).unwrap();
        assert_eq!(odd, "a?b");
    }

    #[test]
    fn reads_the_current_logins_answer() {
        assert_eq!(
            gateway_login_ack_ok(&[1, 0, 0, 0, 0, 0, 0, 0, 0]),
            Some(true)
        );
        assert_eq!(
            gateway_login_ack_ok(&[2, 1, 3, 0, 0, 0, 1, 0, 0, 0]),
            Some(false)
        );
        assert_eq!(gateway_login_ack_ok(&[]), None);
        assert_eq!(gateway_login_ack_ok(&[0]), None);
        assert_eq!(gateway_login_ack_ok(&[3]), None);
    }

    #[test]
    fn tells_a_wrong_password_from_another_refusal() {
        // [2, 1, u32 max, u32 used]: a wrong password.
        assert!(gateway_login_ack_wrong_password(&[
            2, 1, 3, 0, 0, 0, 1, 0, 0, 0
        ]));
        // Full, blocked, already connected: not a guess.
        assert!(!gateway_login_ack_wrong_password(&[2, 5]));
        assert!(!gateway_login_ack_wrong_password(&[2, 2, 2]));
        assert!(!gateway_login_ack_wrong_password(&[2, 3]));
        assert!(!gateway_login_ack_wrong_password(&[1, 1, 0, 0, 0]));
        assert!(!gateway_login_ack_wrong_password(&[2]));
        assert!(!gateway_login_ack_wrong_password(&[]));

        let result = |ok: u8, reason: &str| {
            let mut out = vec![ok];
            put_string(&mut out, reason.as_bytes());
            out
        };
        assert!(login_result_wrong_password(&result(
            0,
            "invalid username or password"
        )));
        assert!(login_result_wrong_password(&result(
            0,
            "invalid username or password (3 of 3 attempts: disconnected)"
        )));
        assert!(!login_result_wrong_password(&result(
            0,
            "this account is already connected"
        )));
        assert!(!login_result_wrong_password(&result(
            1,
            "invalid username or password"
        )));
        assert!(!login_result_wrong_password(&[0]));
        assert!(!login_result_wrong_password(&[]));
    }

    #[test]
    fn turns_unix_seconds_into_a_date() {
        let at = |unix| {
            let c = civil(unix);
            (c.year, c.month, c.day, c.hour, c.minute, c.second)
        };
        assert_eq!(at(0), (1970, 1, 1, 0, 0, 0));
        assert_eq!(at(86_399), (1970, 1, 1, 23, 59, 59));
        assert_eq!(at(951_782_400), (2000, 2, 29, 0, 0, 0));
        assert_eq!(at(951_868_800), (2000, 3, 1, 0, 0, 0));
        assert_eq!(at(1_709_164_800), (2024, 2, 29, 0, 0, 0));
        assert_eq!(at(1_735_689_599), (2024, 12, 31, 23, 59, 59));
        assert_eq!(at(1_735_689_600), (2025, 1, 1, 0, 0, 0));
        assert_eq!(at(4_102_444_800), (2100, 1, 1, 0, 0, 0));
        assert_eq!(at(253_402_300_799), (9999, 12, 31, 23, 59, 59));
        assert_eq!(at(253_402_300_800), (9999, 12, 31, 23, 59, 59));
        assert_eq!(at(u64::MAX), (9999, 12, 31, 23, 59, 59));
    }

    #[test]
    fn answers_a_refused_current_login_as_the_server_would() {
        let banned = LoginRefusal::Banned {
            reason: "botting".into(),
            expires_unix: Some(1_735_689_600),
        };
        let (opcode, payload) = login_refusal_answer(OP_GATEWAY_LOGIN, &banned);
        assert_eq!(opcode, OP_GATEWAY_LOGIN_ACK);
        let mut want = vec![2, 2, 1, 7, 0];
        want.extend_from_slice(b"botting");
        for field in [2025u16, 1, 1, 0, 0, 0] {
            want.extend_from_slice(&field.to_le_bytes());
        }
        want.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(payload, want);
        assert_eq!(gateway_login_ack_ok(&payload), Some(false));
        assert!(!gateway_login_ack_wrong_password(&payload));

        let forever = LoginRefusal::Banned {
            reason: String::new(),
            expires_unix: None,
        };
        let (_, payload) = login_refusal_answer(OP_GATEWAY_LOGIN, &forever);
        let mut want = vec![2, 2, 1, 0, 0];
        for field in [9999u16, 12, 31, 23, 59, 59] {
            want.extend_from_slice(&field.to_le_bytes());
        }
        want.extend_from_slice(&[0, 0, 0, 0]);
        assert_eq!(payload, want);

        for (refusal, want) in [
            (LoginRefusal::AddressNotAllowed, vec![2u8, 6]),
            (LoginRefusal::TooManySessions, vec![2, 3]),
            (LoginRefusal::TooManyAccounts, vec![2, 8]),
            (LoginRefusal::Maintenance, vec![2, 2, 2]),
        ] {
            assert_eq!(
                login_refusal_answer(OP_GATEWAY_LOGIN, &refusal),
                (OP_GATEWAY_LOGIN_ACK, want)
            );
        }
    }

    #[test]
    fn answers_a_refused_older_login_in_words() {
        let words = |refusal: &LoginRefusal| {
            let (opcode, payload) = login_refusal_answer(OP_LOGIN, refusal);
            assert_eq!(opcode, OP_LOGIN_RESULT);
            assert_eq!(login_result_ok(&payload), Some(false));
            assert!(!login_result_wrong_password(&payload));
            let (reason, rest) = take_string(&payload[1..]).unwrap();
            assert!(rest.is_empty());
            String::from_utf8(reason.to_vec()).unwrap()
        };
        assert_eq!(
            words(&LoginRefusal::Banned {
                reason: "botting".into(),
                expires_unix: Some(1_735_689_600),
            }),
            "account blocked: botting (until 2025-01-01 00:00:00 UTC)"
        );
        assert_eq!(
            words(&LoginRefusal::Banned {
                reason: String::new(),
                expires_unix: None,
            }),
            "account blocked"
        );
        assert_eq!(words(&LoginRefusal::AddressNotAllowed), "login failed");
        assert_eq!(
            words(&LoginRefusal::Maintenance),
            "Cannot connect to the server because the server is now in inspection."
        );
        assert_eq!(
            words(&LoginRefusal::TooManySessions),
            "this account is already connected"
        );
        assert_eq!(
            words(&LoginRefusal::TooManyAccounts),
            "too many accounts are connected from your address"
        );
    }

    #[test]
    fn a_ban_reason_is_sent_as_printable_ascii_and_cut() {
        assert_eq!(refusal_reason("caf\u{e9} \u{1F600}\ttab"), b"caf? ??tab");
        assert_eq!(refusal_reason(&"x".repeat(500)).len(), REFUSAL_REASON_MAX);
    }

    #[test]
    fn encodes_a_theme_as_opensro_does() {
        let theme = Theme {
            intro: "roc".into(),
            bgm: "maintheme_cut.ogg".into(),
            logo: "logo.png".into(),
            copyright: "(c) 2026 \"My Server\"".into(),
            band_top: "top.ddj".into(),
            band_bottom: String::new(),
        };
        let payload = theme.encode().unwrap();
        let len = usize::from(u16::from_le_bytes([payload[0], payload[1]]));
        assert_eq!(len, payload.len() - 2);
        let json = std::str::from_utf8(&payload[2..]).unwrap();
        assert_eq!(
            json,
            "{\"v\":1,\"intro\":\"roc\",\"bgm\":\"maintheme_cut.ogg\",\"logo\":\"logo.png\",\
             \"copyright\":\"(c) 2026 \\\"My Server\\\"\",\"band_top\":\"top.ddj\",\
             \"band_bottom\":\"\",\"charselect\":null,\"create\":null}"
        );
        // And it is JSON a parser reads back.
        let v: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(v["copyright"], "(c) 2026 \"My Server\"");
        assert_eq!(v["charselect"], serde_json::Value::Null);
    }

    #[test]
    fn the_default_theme_is_all_empty() {
        let payload = Theme::default().encode().unwrap();
        assert_eq!(
            &payload[2..],
            b"{\"v\":1,\"intro\":\"\",\"bgm\":\"\",\"logo\":\"\",\"copyright\":\"\",\"band_top\":\"\",\"band_bottom\":\"\",\"charselect\":null,\"create\":null}"
        );
    }

    #[test]
    fn theme_names_cannot_leave_their_folder() {
        let ok = |t: Theme| t.validate().is_ok();
        let intro = |s: &str| Theme {
            intro: s.into(),
            ..Theme::default()
        };
        let bgm = |s: &str| Theme {
            bgm: s.into(),
            ..Theme::default()
        };
        let logo = |s: &str| Theme {
            logo: s.into(),
            ..Theme::default()
        };

        assert!(ok(intro("roc")));
        assert!(ok(intro("china_whatf")));
        assert!(ok(intro("script\\intro\\my intro.txt")));
        assert!(ok(intro("SCRIPT\\INTRO\\roc.TXT")));
        for bad in [
            "..",
            "a/b",
            "a\\b",
            "script\\intro\\..\\x.txt",
            "script\\intro\\a.b.txt",
            "script\\intro\\.txt",
            "c:roc",
            "a b",
            &"x".repeat(65),
        ] {
            assert!(!ok(intro(bad)), "intro {bad:?} was accepted");
        }

        assert!(ok(bgm("maintheme_cut.ogg")));
        assert!(ok(bgm("My Theme v1.2.OGG")));
        for bad in ["a.mp3", ".ogg", "..ogg", "a..b.ogg", "a/b.ogg", "a\\b.ogg"] {
            assert!(!ok(bgm(bad)), "bgm {bad:?} was accepted");
        }

        assert!(ok(logo("logo.png")));
        assert!(ok(logo("band-1.DDJ")));
        for bad in [
            "logo.jpg", "a.b.png", "../a.png", "a b.png", ".png", "a\\b.ddj",
        ] {
            assert!(!ok(logo(bad)), "logo {bad:?} was accepted");
        }
    }

    #[test]
    fn theme_copyright_is_one_bounded_line() {
        let c = |s: String| Theme {
            copyright: s,
            ..Theme::default()
        };
        assert!(c("x".repeat(200)).validate().is_ok());
        assert!(c("é".repeat(200)).validate().is_ok());
        assert!(c("x".repeat(201)).validate().is_err());
        assert!(c("two\nlines".into()).validate().is_err());
        assert!(c(" padded".into()).validate().is_err());
        assert!(c("x".repeat(201)).encode().is_err());
    }

    fn hex(s: &str) -> Vec<u8> {
        let digits: Vec<u8> = s
            .bytes()
            .filter(|b| b.is_ascii_hexdigit())
            .map(|b| (b as char).to_digit(16).unwrap() as u8)
            .collect();
        assert_eq!(digits.len() % 2, 0);
        digits.chunks(2).map(|p| p[0] << 4 | p[1]).collect()
    }

    const COUNTING_HASH: [u8; 32] = [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
        25, 26, 27, 28, 29, 30, 31,
    ];

    /// The vectors of OpenSRO's `client/scripts/net/testdata/
    /// client_packs_golden.json`, which its server and its client are both
    /// held to: (fields, hex).
    fn golden() -> Vec<(PackManifest, &'static str)> {
        vec![
            (PackManifest::default(), "01 | 00 | 0000 | 00"),
            (
                PackManifest {
                    required: true,
                    ..PackManifest::default()
                },
                "01 | 01 | 0000 | 00",
            ),
            (
                PackManifest {
                    required: true,
                    local_extras: false,
                    http_port: 15780,
                    packs: vec![Pack {
                        name: "z_test.pk3".into(),
                        size: 1234,
                        sha256: COUNTING_HASH,
                        url: String::new(),
                    }],
                },
                "01 | 01 | a43d | 01 | 0a 7a5f746573742e706b33 | d204000000000000 | 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f | 0000",
            ),
            (
                PackManifest {
                    required: true,
                    local_extras: true,
                    http_port: 0,
                    packs: vec![
                        Pack {
                            name: "a.zip".into(),
                            size: 1,
                            sha256: [0xFF; 32],
                            url: "https://cdn.example.com/p/a.zip".into(),
                        },
                        Pack {
                            name: "Z_Akatsuki.PK3".into(),
                            size: 590825,
                            sha256: [0x11; 32],
                            url: "http://192.168.1.5:15780/packs/Z_Akatsuki.PK3".into(),
                        },
                    ],
                },
                "01 | 03 | 0000 | 02 | 05 612e7a6970 | 0100000000000000 | ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff | 1f00 68747470733a2f2f63646e2e6578616d706c652e636f6d2f702f612e7a6970 | 0e 5a5f416b617473756b692e504b33 | e903090000000000 | 1111111111111111111111111111111111111111111111111111111111111111 | 2d00 687474703a2f2f3139322e3136382e312e353a31353738302f7061636b732f5a5f416b617473756b692e504b33",
            ),
            (
                PackManifest {
                    required: true,
                    local_extras: false,
                    http_port: 8080,
                    packs: vec![Pack {
                        name: "big-1.0.pk3".into(),
                        size: 4294967296,
                        sha256: COUNTING_HASH,
                        url: "https://github.com/o/r/releases/download/v1/big-1.0.pk3".into(),
                    }],
                },
                "01 | 01 | 901f | 01 | 0b 6269672d312e302e706b33 | 0000000001000000 | 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f | 3700 68747470733a2f2f6769746875622e636f6d2f6f2f722f72656c65617365732f646f776e6c6f61642f76312f6269672d312e302e706b33",
            ),
        ]
    }

    #[test]
    fn manifest_matches_opensros_golden_vectors() {
        for (fields, text) in golden() {
            let bytes = hex(text);
            assert_eq!(fields.encode().unwrap(), bytes, "encoding {fields:?}");
            assert_eq!(PackManifest::decode(&bytes).unwrap(), fields);
        }
    }

    #[test]
    fn manifest_refuses_opensros_error_vectors() {
        let one = "0100000000000000 | 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f | 0000";
        let bad = [
            ("version 2", "02 | 00 | 0000 | 00".to_string()),
            ("an unknown flag bit", "01 | 04 | 0000 | 00".to_string()),
            ("no packs named, yet a port", "01 | 00 | a43d | 00".to_string()),
            ("no packs named, yet local extras", "01 | 02 | 0000 | 00".to_string()),
            (
                "no packs named, yet a pack",
                "01 | 00 | a43d | 01 | 0a 7a5f746573742e706b33 | d204000000000000 | 000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f | 0000".to_string(),
            ),
            ("a trailing byte", "01 | 00 | 0000 | 00 | 00".to_string()),
            ("a truncated header", "01 01 a43d".to_string()),
            ("33 packs", "01 | 01 | a43d | 21".to_string()),
            (
                "a name with a folder",
                format!("01 | 01 | a43d | 01 | 07 612f622e706b33 | {one}"),
            ),
            (
                "a name with a backslash",
                format!("01 | 01 | a43d | 01 | 07 615c622e706b33 | {one}"),
            ),
            (
                "a name climbing out",
                format!("01 | 01 | a43d | 01 | 05 2e2e706b33 | {one}"),
            ),
        ];
        for (name, text) in bad {
            assert!(
                PackManifest::decode(&hex(&text)).is_err(),
                "{name}: decoded"
            );
        }
    }

    #[test]
    fn pack_names() {
        for good in [
            "z_test.pk3",
            "a.zip",
            "Z_Akatsuki.PK3",
            "big-1.0.pk3",
            "-a.pk3",
        ] {
            assert_eq!(pack_name_problem(good), None, "{good}");
        }
        let long_ok = format!("{}.pk3", "a".repeat(60));
        assert_eq!(pack_name_problem(&long_ok), None);
        let too_long = format!("{}.pk3", "a".repeat(61));
        for bad in [
            "",
            ".pk3",
            ".hidden.pk3",
            "a/b.pk3",
            "a\\b.pk3",
            "a..b.pk3",
            "a b.pk3",
            "a.pk2",
            "a.pk3.exe",
            "c:a.pk3",
            "Data.pk3",
            "media.ZIP",
            "particles.pk3",
            "é.pk3",
            too_long.as_str(),
        ] {
            assert!(pack_name_problem(bad).is_some(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn pack_urls() {
        for good in [
            "https://cdn.example.com/p/a.zip",
            "http://192.168.1.5:15780/packs/a.pk3",
            "HTTPS://example.com",
            "http://[2001:db8::1]:8080/a.pk3",
            "https://example.com/a.pk3?sig=abc",
        ] {
            assert_eq!(pack_url_problem(good), None, "{good}");
        }
        let long = format!("https://example.com/{}", "a".repeat(600));
        for bad in [
            "",
            "ftp://example.com/a.pk3",
            "example.com/a.pk3",
            "https://",
            "https:///a.pk3",
            "https://user:pw@example.com/a.pk3",
            "https://example.com/a.pk3#frag",
            "https://example.com/a b.pk3",
            "https://exämple.com/a.pk3",
            "https://:8080/a.pk3",
            long.as_str(),
        ] {
            assert!(pack_url_problem(bad).is_some(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn manifest_checks() {
        let pack = |name: &str, size: u64| Pack {
            name: name.into(),
            size,
            sha256: [7; 32],
            url: String::new(),
        };
        let with = |packs: Vec<Pack>| PackManifest {
            required: true,
            local_extras: false,
            http_port: 15780,
            packs,
        };
        assert!(with(vec![pack("a.pk3", 1)]).check().is_ok());
        // Two names equal when case is ignored.
        assert!(with(vec![pack("a.pk3", 1), pack("A.PK3", 1)])
            .check()
            .is_err());
        // Size 0 and over 4 GiB.
        assert!(with(vec![pack("a.pk3", 0)]).check().is_err());
        assert!(with(vec![pack("a.pk3", MAX_PACK_SIZE + 1)])
            .check()
            .is_err());
        // More than 16 GiB together.
        let five: Vec<Pack> = (0..5)
            .map(|i| pack(&format!("p{i}.pk3"), MAX_PACK_SIZE))
            .collect();
        assert!(with(five).check().is_err());
        // No URL and no listener.
        let mut m = with(vec![pack("a.pk3", 1)]);
        m.http_port = 0;
        assert!(m.check().is_err());
        // 33 packs.
        let many: Vec<Pack> = (0..33).map(|i| pack(&format!("p{i}.pk3"), 1)).collect();
        assert!(with(many).check().is_err());
        let most: Vec<Pack> = (0..32).map(|i| pack(&format!("p{i}.pk3"), 1)).collect();
        assert!(with(most).encode().is_ok());
    }
}
