//! What the filter reports: one vocabulary for the log, the API's event
//! list and its event stream.
//!
//! An event never carries a password or a token, and no payload but one: the
//! line of a GM console command, which is what an operator audits.

use std::collections::BTreeMap;
use std::net::IpAddr;

use serde::Serialize;

use crate::accounts::AccountBan;
use crate::chat::{Channel, Mute, MuteKind};
use crate::gate::{Ban, Reject};
use crate::guard::Reason;
use crate::truesro::{BotKind, BotVerdict};

/// Where a refused teleport would have arrived, as the game server said.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Destination {
    /// The zone it would have been kept under.
    pub zone: Option<String>,
    /// The region it would have arrived in.
    pub region: Option<i64>,
    /// An instance world's code, for a portal or a party recall.
    pub world: Option<String>,
}

/// Something that happened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
// The server's events are the largest; events are few, made once and moved
// into the history, so boxing them would buy nothing.
#[allow(clippy::large_enum_variant)]
pub enum Event {
    /// A connection was let in.
    SessionOpened {
        /// The filter's number for the connection.
        session: u64,
        /// The listener it arrived on.
        listener: String,
        /// The client's address.
        ip: IpAddr,
    },
    /// A connection ended.
    SessionClosed {
        /// The filter's number for the connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// Why it ended, e.g. `client_closed`, `server_closed`, `kicked`, or
        /// a violation's reason.
        reason: String,
        /// Frames the client sent.
        client_frames: u64,
        /// Frames the server sent.
        server_frames: u64,
        /// How long it was open, in seconds.
        seconds: u64,
    },
    /// A connection was not let in.
    Rejected {
        /// The listener it arrived on.
        listener: String,
        /// The client's address.
        ip: IpAddr,
        /// Why.
        reason: Reject,
    },
    /// A frame was refused.
    Violation {
        /// The connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// The account, when the connection has logged in.
        username: Option<String>,
        /// The frame's opcode.
        opcode: u16,
        /// Why.
        reason: Reason,
        /// The added rule that refused it, for `inspector`.
        inspector: Option<&'static str>,
        /// What was done: `drop` or `disconnect`.
        action: &'static str,
    },
    /// The server accepted a login.
    Login {
        /// The connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// The account's user name, when the login payload could be read.
        username: Option<String>,
        /// The tag of the device id the client sent (12 hex characters,
        /// never the whole id); `None` for a client that sent none.
        device: Option<String>,
    },
    /// The filter refused a login and did not send it on to the server.
    LoginRefused {
        /// The connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// The account that was tried.
        username: String,
        /// Why: `account_banned`, `account_address`, `account_sessions`,
        /// `address_accounts` or `maintenance`.
        reason: &'static str,
    },
    /// The server refused a login for a wrong name or password.
    LoginFailed {
        /// The connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// The account that was tried, when the login payload could be read.
        username: Option<String>,
    },
    /// A character entered the world.
    CharacterEntered {
        /// The connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// The account.
        username: Option<String>,
        /// The character.
        character: String,
    },
    /// The server answered a client that said it runs a bot, or no longer
    /// does (`docs/protocol/bot_hello.md` in TrueSRO). The filter only
    /// watched: the decision is the server's.
    BotDeclared {
        /// The connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// The account, when the connection has logged in.
        username: Option<String>,
        /// The kind of bot the client declared.
        kind: BotKind,
        /// Whether it said a bot plays (`true`) or no longer does.
        on: bool,
        /// What the server answered.
        verdict: BotVerdict,
    },
    /// The chat rules dropped a chat line. The line is in the chat log when
    /// that is kept, never here.
    ChatRefused {
        /// The connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// The account.
        username: Option<String>,
        /// The character, when it has entered the world.
        character: Option<String>,
        /// The channel the line was for.
        channel: Channel,
        /// Why: `chat_muted`, `chat_word` or `chat_length`.
        reason: &'static str,
    },
    /// A GM console line was sent: noted because `[gm] log` is on, or because
    /// the GM rules dropped it. Whether the server then ran it is the
    /// server's to say; the filter does not read its answer.
    GmCommand {
        /// The connection.
        session: u64,
        /// The client's address.
        ip: IpAddr,
        /// The account.
        username: Option<String>,
        /// The character the request named.
        character: String,
        /// The line as typed, cut at 512 characters.
        line: String,
        /// Why the GM rules dropped it (`gm_account`, `gm_command`); `None`
        /// when it was sent on.
        refused: Option<&'static str>,
    },
    /// A mute was placed.
    Muted {
        /// The mute.
        mute: Mute,
    },
    /// A mute was lifted by an operator.
    Unmuted {
        /// Whether `name` is an account or a character.
        kind: MuteKind,
        /// Who was muted.
        name: String,
        /// Who lifted it.
        by: String,
    },
    /// A mute ran out.
    MuteExpired {
        /// Whether `name` is an account or a character.
        kind: MuteKind,
        /// Who was muted.
        name: String,
    },
    /// An account ban was placed.
    AccountBanned {
        /// The ban.
        ban: AccountBan,
    },
    /// An account ban was lifted by an operator.
    AccountUnbanned {
        /// The account.
        account: String,
        /// Who lifted it.
        by: String,
    },
    /// An account ban ran out.
    AccountBanExpired {
        /// The account.
        account: String,
    },
    /// A ban was placed.
    Banned {
        /// The ban.
        ban: Ban,
    },
    /// A ban was lifted by an operator.
    Unbanned {
        /// Who was banned.
        target: String,
        /// Who lifted it.
        by: String,
    },
    /// A ban ran out.
    BanExpired {
        /// Who was banned.
        target: String,
    },
    /// An operator ended a connection.
    Kicked {
        /// The connection.
        session: u64,
        /// Who ended it.
        by: String,
    },
    /// Maintenance was turned on or off.
    Maintenance {
        /// Whether it is on now.
        on: bool,
        /// Who changed it.
        by: String,
        /// Connections ended because of it.
        kicked: usize,
    },
    /// The configuration was read again and is in force.
    Reloaded {
        /// Who asked.
        by: String,
    },
    /// An operator changed settings in the configuration file through the
    /// API. A `reloaded` follows when the change is in force.
    ConfigEdited {
        /// Who.
        by: String,
        /// What was set or removed, as it was asked (cut at 300 characters).
        changes: String,
    },
    /// An operator published a release or notices for the launcher, or changed
    /// the key they are signed with.
    ReleasesChanged {
        /// Who.
        by: String,
        /// `published`, `notices`, `key`, `key_removed`, `program` or `built`.
        what: &'static str,
        /// The version, the first notice's title, the key's fingerprint or the
        /// systems.
        detail: String,
    },
    /// Something the game server did to a player, read from its own event
    /// feed: a login it refused, a kick, a message or trade it dropped, a
    /// punishment placed or lifted. The words are the server's.
    Server {
        /// What happened: `login_refused`, `kicked`, `chat_dropped`,
        /// `trade_refused`, `rule_refused`, `muted`, `banned`, ...
        kind: String,
        /// Why, as the server's code for it.
        code: String,
        /// What the player was doing, where the server says.
        action: Option<String>,
        /// The character.
        character: Option<String>,
        /// The account.
        account: Option<String>,
        /// The player's address, as the server saw it.
        ip: Option<String>,
        /// The device's tag.
        device: Option<String>,
        /// What the player was shown.
        message: Option<String>,
        /// The client's own text the player was shown, by its key, when the
        /// server sent a code the client words.
        message_key: Option<String>,
        /// What a rule refused: a skill's or item's code name, or a job kind.
        subject: Option<String>,
        /// The skill's or item's id, when a rule refused one.
        subject_id: Option<i64>,
        /// The limit that was reached, for a job limit.
        limit: Option<u64>,
        /// The scoped rule that refused, by its id (TrueSRO round 934,
        /// code `scoped_rule`).
        rule: Option<String>,
        /// The zone the character stood in, where the server says.
        zone: Option<String>,
        /// The region the character stood in, where the server says.
        region: Option<i64>,
        /// Where a refused teleport would have arrived (TrueSRO round 936).
        destination: Option<Destination>,
        /// The reason given with a punishment.
        reason: Option<String>,
        /// Who did it: a GM, a control token's name, or the server.
        by: Option<String>,
        /// When a punishment ends, as the server wrote it.
        until: Option<String>,
        /// Whether a punishment has no end.
        forever: bool,
        /// How many more of the same the server held back before this one.
        suppressed: u64,
        /// When, by the server's clock, as it wrote it.
        time: String,
    },
    /// Something that happened in the game, from the game server's event
    /// feed (TrueSRO round 921): a unique appeared or was killed, a player
    /// killed a player, an exchange, a stall sale, a high plus, a level
    /// gained; and what was given through its control API (a message, silk,
    /// an item).
    Game {
        /// `unique_spawned`, `unique_killed`, `pvp_kill`, `exchange_done`,
        /// `stall_sold`, `plus_reached`, `level_up`, `message_sent`,
        /// `silk_granted` or `item_granted`.
        kind: String,
        /// The server's code for it.
        code: String,
        /// When, by the server's clock, as it wrote it.
        time: String,
        /// The server's other fields, under its names (`character`,
        /// `killer`, `item`, `from`, `to`, ...): text without control
        /// characters and cut short, lists and depth bounded.
        #[serde(flatten)]
        fields: BTreeMap<String, serde_json::Value>,
    },
    /// What a player did with the game server's UI hook (TrueSRO round 949):
    /// picked an entry of the menu, pressed a button in a window, or closed
    /// one. From the server's event feed.
    Ui {
        /// `ui_menu`, `ui_action` or `ui_closed`; `teleported` when the
        /// character arrived by a teleport (TrueSRO round 1181).
        kind: String,
        /// The character.
        character: String,
        /// Its account.
        account: Option<String>,
        /// The menu entry picked, by its id.
        entry: Option<String>,
        /// The window, by its id.
        window: Option<String>,
        /// The button pressed, by its id.
        button: Option<String>,
        /// What the window's inputs held, by their ids.
        inputs: BTreeMap<String, String>,
        /// The row picked in each table or list with one picked, by its id,
        /// counted from 0.
        picks: BTreeMap<String, u64>,
        /// When, by the server's clock, as it wrote it.
        time: String,
    },
    /// Silk per hour paid a round.
    SilkPerHour {
        /// The accounts paid (at most 100 named; `paid` counts them all).
        accounts: Vec<String>,
        /// How many were paid.
        paid: u32,
        /// How much each.
        amount: i64,
        /// To which balance: `silk`, `gift` or `point`.
        balance: &'static str,
        /// Accounts that could not be paid, each with why (at most 10).
        failed: Vec<String>,
    },
    /// The schedule did something, or could not.
    Scheduled {
        /// The plan's number.
        id: u64,
        /// Its name.
        name: String,
        /// `warned`, `started`, `ended`, `missed` (its time went by while
        /// the filter was stopped), `conflict` (another running plan holds
        /// one of its rules) or `failed`.
        step: &'static str,
        /// More: the minutes left at a warning, the plan it conflicted
        /// with, or why it failed.
        detail: Option<String>,
    },
    /// An automation fired, or was held back.
    Automation {
        /// Its number.
        id: u64,
        /// Its name.
        name: String,
        /// `fired`, or `held`: all automations together had fired as often
        /// as they may this minute.
        step: &'static str,
        /// The address of the event that set it off.
        ip: Option<String>,
        /// Its account.
        account: Option<String>,
        /// Its character.
        character: Option<String>,
        /// How many events it took.
        count: u32,
        /// What it did, in words.
        did: Vec<String>,
        /// What it could not do, and why.
        failed: Vec<String>,
        /// The text of its alert, if it has one.
        text: Option<String>,
    },
    /// An operator added, changed or removed an automation.
    AutomationChanged {
        /// Who.
        by: String,
        /// `added`, `changed` or `removed`.
        change: &'static str,
        /// Its number.
        id: u64,
        /// Its name.
        name: String,
    },
    /// An operator gave something to everyone in the world.
    Handout {
        /// Who.
        by: String,
        /// What each got, in words (`100 gift`, `5 x ITEM_CODE +3`).
        what: String,
        /// How many got it now.
        given: u32,
        /// How many had it already (the same hand-out sent again).
        already: u32,
        /// The accounts given to (at most 100 named; `given` counts them).
        accounts: Vec<String>,
        /// Those it could not be given to, each with why (at most 10).
        failed: Vec<String>,
    },
    /// A chat game did something: `started`, `won` (a round), `unanswered`
    /// (a round nobody won), `drawn` (a lottery winner), `ended`,
    /// `stopped`, or `failed` (a prize or a notice the game server did not
    /// take).
    ChatGame {
        /// The game's number.
        id: u64,
        /// Its name.
        name: String,
        /// `trivia`, `number` or `lottery`.
        kind: &'static str,
        /// What happened.
        step: &'static str,
        /// The winner's character, when one won.
        character: Option<String>,
        /// The winner's account.
        account: Option<String>,
        /// More, in words.
        detail: Option<String>,
    },
    /// An operator made, changed, removed, started or stopped a chat game.
    ChatGameChanged {
        /// Who.
        by: String,
        /// `added`, `changed`, `removed`, `started` or `stopped`.
        change: &'static str,
        /// The game's number.
        id: u64,
        /// Its name.
        name: String,
    },
    /// An operator started the rankings over.
    RankingsReset {
        /// Who.
        by: String,
        /// How many characters were counted until then.
        characters: u64,
    },
    /// An operator added, removed or stopped a plan.
    ScheduleChanged {
        /// Who.
        by: String,
        /// `added`, `removed` or `stopped`.
        change: &'static str,
        /// The plan's number.
        id: u64,
        /// Its name.
        name: String,
    },
    /// An operator asked the game server, through its control API, to change
    /// something: a rule, a notice, a kick, a mute, a ban.
    ServerControl {
        /// Who asked.
        by: String,
        /// What: `settings`, `notice`, `schedule`, `kick`, `mute`, `unmute`,
        /// `ban` or `unban`.
        what: &'static str,
        /// What was asked, as it was sent (cut at 300 characters).
        detail: String,
        /// Why it was not done, in the server's words; `None` when it was.
        refused: Option<String>,
    },
}

impl Event {
    /// The operator who did this, when it is something an operator did: a
    /// ban, a mute or a kick placed or lifted by hand, maintenance, a
    /// reload, a request to the game server. `None` for what players and
    /// the filter's own rules do (an automatic ban is the rules').
    pub fn operator(&self) -> Option<&str> {
        let by = match self {
            Event::Banned { ban } => &ban.by,
            Event::AccountBanned { ban } => &ban.by,
            Event::Muted { mute } => &mute.by,
            Event::Unbanned { by, .. }
            | Event::AccountUnbanned { by, .. }
            | Event::Unmuted { by, .. }
            | Event::Kicked { by, .. }
            | Event::Maintenance { by, .. }
            | Event::Reloaded { by }
            | Event::ConfigEdited { by, .. }
            | Event::ReleasesChanged { by, .. }
            | Event::ScheduleChanged { by, .. }
            | Event::AutomationChanged { by, .. }
            | Event::RankingsReset { by, .. }
            | Event::ChatGameChanged { by, .. }
            | Event::Handout { by, .. }
            | Event::ServerControl { by, .. } => by,
            _ => return None,
        };
        (by != "auto").then_some(by.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_the_operator_of_what_an_operator_did() {
        let kicked = Event::Kicked {
            session: 7,
            by: "owner".into(),
        };
        assert_eq!(kicked.operator(), Some("owner"));
        let ban = |by: &str| Event::Banned {
            ban: Ban {
                target: "203.0.113.7".parse().unwrap(),
                reason: "flood".into(),
                by: by.into(),
                created_unix: 1,
                expires_unix: None,
            },
        };
        assert_eq!(ban("helper").operator(), Some("helper"));
        // The rules' own bans and what players do are nobody's.
        assert_eq!(ban("auto").operator(), None);
        let expired = Event::BanExpired {
            target: "203.0.113.7".into(),
        };
        assert_eq!(expired.operator(), None);
    }

    #[test]
    fn events_are_tagged_objects() {
        let e = Event::Violation {
            session: 7,
            ip: "203.0.113.7".parse().unwrap(),
            username: Some("Pain".into()),
            opcode: 0x7021,
            reason: Reason::OpcodeRate,
            inspector: None,
            action: "drop",
        };
        let v: serde_json::Value = serde_json::to_value(&e).unwrap();
        assert_eq!(v["type"], "violation");
        assert_eq!(v["reason"], "opcode_rate");
        assert_eq!(v["opcode"], 0x7021);
        assert_eq!(v["ip"], "203.0.113.7");

        let e = Event::Rejected {
            listener: "game".into(),
            ip: "::1".parse().unwrap(),
            reason: Reject::ConnectRate,
        };
        let v: serde_json::Value = serde_json::to_value(&e).unwrap();
        assert_eq!(v["type"], "rejected");
        assert_eq!(v["reason"], "connect_rate");
    }

    #[test]
    fn every_reject_has_its_own_name() {
        for r in Reject::ALL {
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                format!("\"{}\"", r.as_str())
            );
        }
    }
}
