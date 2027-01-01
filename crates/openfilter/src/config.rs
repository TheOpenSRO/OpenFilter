//! The configuration file: what an operator writes, and what the filter
//! makes of it.
//!
//! The file is TOML. Every table refuses a key it does not know, so a typing
//! error stops the filter at start instead of silently leaving a limit off.
//! `openfilter.example.toml` in the repository shows every key.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::alerts::Alert;
use crate::control::Control;
use openfilter_core::accounts::{AccountsConfig, FailurePolicy, Restriction};
use openfilter_core::bucket::Rate;
use openfilter_core::chat::ChatConfig;
use openfilter_core::gate::GateConfig;
use openfilter_core::gm::{command_name, GmConfig, GmLimit};
use openfilter_core::net::{parse_cidr_list, Cidr, CidrSet};
use openfilter_core::policy::{Action, OpcodeRule, Penalty, Policy, StrikePolicy};
use openfilter_core::truesro::Theme;
use openfilter_proxy::{ListenerConfig, Mode, UNIX_PREFIX};
use serde::{Deserialize, Serialize};

/// An opcode as the file writes it: a number, or text such as `"0x7021"`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "RawOp", into = "String")]
pub struct Op(pub u16);

#[derive(Deserialize)]
#[serde(untagged)]
enum RawOp {
    Number(i64),
    Text(String),
}

impl TryFrom<RawOp> for Op {
    type Error = String;

    fn try_from(raw: RawOp) -> Result<Self, Self::Error> {
        let n: i64 = match &raw {
            RawOp::Number(n) => *n,
            RawOp::Text(s) => {
                let s = s.trim();
                let parsed = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
                    Some(hex) => i64::from_str_radix(hex, 16),
                    None => s.parse::<i64>(),
                };
                parsed.map_err(|_| format!("{s:?} is not an opcode (write 0x7021 or 28705)"))?
            }
        };
        u16::try_from(n)
            .map(Op)
            .map_err(|_| format!("opcode {n} is outside 0..=65535"))
    }
}

impl From<Op> for String {
    fn from(op: Op) -> String {
        op.to_string()
    }
}

impl fmt::Display for Op {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "0x{:04X}", self.0)
    }
}

/// Local archives, separate from the packs sent to game clients.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AssetsSection {
    /// Archive directory, relative to the configuration file or absolute.
    pub dir: PathBuf,
}

/// The whole file.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// The game listeners.
    #[serde(default, rename = "listener")]
    pub listeners: Vec<ListenerSection>,
    /// Who is let in.
    #[serde(default)]
    pub gate: GateSection,
    /// The limits every connection is held to.
    #[serde(default)]
    pub session: SessionSection,
    /// The strike rule.
    pub strikes: Option<StrikesSection>,
    /// The rules that go by account.
    #[serde(default)]
    pub accounts: AccountsSection,
    /// Rules for chat.
    #[serde(default)]
    pub chat: ChatSection,
    /// Rules for the GM console.
    #[serde(default)]
    pub gm: GmSection,
    /// `[game]`, which is no more: the game server has these rules itself.
    /// A file that still has it is refused, with where they went.
    #[serde(default, skip_serializing)]
    pub game: Option<toml::Value>,
    /// The game server's control API (omit: the filter does not use it).
    pub control: Option<ControlSection>,
    /// Silk paid for time in the game (amount 0: off).
    #[serde(default)]
    pub silk_per_hour: openfilter_core::reward::SilkPerHour,
    /// What the filter shows inside the game (off unless turned on).
    #[serde(default)]
    pub ingame: openfilter_core::ingame::InGame,
    /// Webhooks that chosen events are posted to.
    #[serde(default, rename = "alert")]
    pub alerts: Vec<AlertSection>,
    /// Per-opcode rules.
    #[serde(default, rename = "opcode")]
    pub opcodes: Vec<OpcodeSection>,
    /// The front-end theme the filter serves.
    pub theme: Option<ThemeSection>,
    /// Optional local archives for operator tools.
    pub assets: Option<AssetsSection>,
    /// The asset packs the filter names and serves.
    pub packs: Option<PacksSection>,
    /// The releases the launcher installs, and the host for them.
    pub releases: Option<ReleasesSection>,
    /// The API and the web panel.
    #[serde(default)]
    pub admin: AdminSection,
    /// Where the filter keeps what outlives a restart.
    #[serde(default)]
    pub state: StateSection,
    /// The game server's own settings, written out by `openfilter server-env`.
    pub server: Option<ServerSection>,
    /// Logging.
    #[serde(default)]
    pub log: LogSection,
}

/// One `[[listener]]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ListenerSection {
    /// The listener's name.
    pub name: String,
    /// The address players connect to.
    pub bind: SocketAddr,
    /// The game server's address, `host:port`, or `unix:/path` for a Unix
    /// socket on the same machine.
    pub upstream: String,
    /// `truesro` (frames are read) or `opaque` (bytes are relayed unread).
    #[serde(default = "default_mode")]
    pub mode: Mode,
    /// Send a PROXY protocol v2 header to the server.
    #[serde(default)]
    pub proxy_header: bool,
    /// How many shared links carry the players to a `unix:` server; 0 gives
    /// each player a connection of its own.
    #[serde(default)]
    pub shared_links: usize,
    /// Seconds connecting to the server may take.
    #[serde(default = "default_connect_timeout")]
    pub connect_timeout_secs: u64,
    /// Seconds one write may block.
    #[serde(default = "default_write_timeout")]
    pub write_timeout_secs: u64,
}

fn default_mode() -> Mode {
    Mode::Truesro
}

fn default_connect_timeout() -> u64 {
    5
}

fn default_write_timeout() -> u64 {
    10
}

/// `[gate]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GateSection {
    /// The most connections open at once.
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
    /// The most connections open at once from one address (0: no limit).
    #[serde(default)]
    pub max_per_ip: u32,
    /// Addresses many players share (a net cafe, a school): held to the
    /// `shared_max_per_ip` limits here and in `[accounts]` instead.
    #[serde(default)]
    pub shared: Vec<Cidr>,
    /// The most connections open at once from one shared address (0: no
    /// limit).
    #[serde(default)]
    pub shared_max_per_ip: u32,
    /// How often one address may open a connection.
    pub connect_rate: Option<Rate>,
    /// Addresses the per-address limits, the deny list and bans do not
    /// apply to.
    #[serde(default)]
    pub allow: Vec<Cidr>,
    /// Addresses never let in.
    #[serde(default)]
    pub deny: Vec<Cidr>,
    /// Files of more addresses never let in, one address or range a line:
    /// block lists. Read when the file is loaded, and again at a reload.
    #[serde(default)]
    pub deny_files: Vec<PathBuf>,
    /// What `deny_files` held when the configuration was loaded.
    #[serde(skip)]
    pub deny_loaded: Vec<Cidr>,
}

fn default_max_connections() -> u32 {
    10_000
}

impl Default for GateSection {
    fn default() -> Self {
        GateSection {
            max_connections: default_max_connections(),
            max_per_ip: 0,
            shared: Vec::new(),
            shared_max_per_ip: 0,
            connect_rate: None,
            allow: Vec::new(),
            deny: Vec::new(),
            deny_files: Vec::new(),
            deny_loaded: Vec::new(),
        }
    }
}

/// `[session]`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSection {
    /// The largest payload any frame may carry (default: a frame's own
    /// limit, 32,767).
    pub max_payload: Option<usize>,
    /// Frames a connection may send, all opcodes together.
    pub frames: Option<Rate>,
    /// Bytes a connection may send.
    pub bytes: Option<Rate>,
    /// What is done with a frame past either limit: `drop` (default) or
    /// `disconnect`.
    pub on_rate: Option<Penalty>,
    /// What is done with an opcode that has no `[[opcode]]` rule: `forward`
    /// (default), `drop` or `disconnect`.
    pub unlisted: Option<Action>,
    /// The opcodes a connection may send before its login is accepted.
    pub pre_login_opcodes: Option<Vec<Op>>,
    /// The most frames a connection may send before its login is accepted.
    pub pre_login_max_frames: Option<u32>,
    /// Seconds a connection may stay open without an accepted login.
    pub pre_login_timeout_secs: Option<u64>,
    /// Seconds a connection may send nothing.
    pub idle_timeout_secs: Option<u64>,
    /// End a connection whose login payload the server could not read.
    #[serde(default)]
    pub strict_login: bool,
}

/// `[strikes]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StrikesSection {
    /// Strikes that end the connection.
    pub limit: u32,
    /// Seconds a strike counts.
    pub window_secs: u64,
    /// Seconds the address is banned for (0: not banned).
    #[serde(default)]
    pub ban_secs: u64,
}

/// `[accounts]`: the rules that go by the account a connection logs in as.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AccountsSection {
    /// Connections one account may be logged in on at once (0: no limit).
    #[serde(default)]
    pub max_sessions: u32,
    /// Different accounts logged in from one address at once (0: no limit).
    #[serde(default)]
    pub max_per_ip: u32,
    /// Different accounts logged in at once from one of `[gate] shared`
    /// (0: no limit).
    #[serde(default)]
    pub shared_max_per_ip: u32,
    /// Accounts that may log in only from the addresses named.
    #[serde(default)]
    pub restricted: Vec<RestrictedSection>,
    /// What is done about an address that keeps sending wrong passwords.
    pub login_failures: Option<LoginFailuresSection>,
    /// The accounts that may still log in while maintenance is on.
    #[serde(default)]
    pub maintenance_accounts: Vec<String>,
}

/// `[chat]`: what is done with the chat players send.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ChatSection {
    /// Keep public chat (all, global, stall) for the chat log.
    #[serde(default)]
    pub log: bool,
    /// Keep private chat (whisper, party, guild, union, academy) too. It
    /// does nothing without `log`.
    #[serde(default)]
    pub log_private: bool,
    /// Words and phrases a line may not contain, matched without regard to
    /// case anywhere in the text. A line with one is dropped.
    #[serde(default)]
    pub blocked_words: Vec<String>,
    /// The most characters a line may have (0: no limit of the filter's).
    #[serde(default)]
    pub max_chars: usize,
    /// How often one connection may send the same line: a line sent more
    /// than `limit` times within `window_secs` is dropped.
    pub repeat: Option<RepeatSection>,
    /// Drop a line that holds a web address.
    #[serde(default)]
    pub block_links: bool,
    /// Sites a line may name all the same, like `example.org`: the site and
    /// what is under it.
    #[serde(default)]
    pub allowed_links: Vec<String>,
}

/// `[chat] repeat`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RepeatSection {
    /// Times the same line goes through within the window.
    pub limit: u32,
    /// The window, in seconds.
    pub window_secs: u64,
}

/// `[gm]`: a second lock on the GM console, in front of the server's own.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GmSection {
    /// Note every GM command line in an event.
    #[serde(default)]
    pub log: bool,
    /// When not empty: only these accounts may send a GM command. A command
    /// from any other account is dropped.
    #[serde(default)]
    pub accounts: Vec<String>,
    /// Commands nobody may send, with or without the `/`.
    #[serde(default)]
    pub blocked_commands: Vec<String>,
    /// Accounts that may send only the commands listed for them.
    #[serde(default)]
    pub limited: Vec<GmLimitedSection>,
}

/// `[control]`: the game server's control API, which the panel and the
/// filter's API pass an operator's requests on to (see `control`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ControlSection {
    /// Where it listens: `http://host:port`, the server's `-control-addr`.
    pub url: String,
    /// The file holding the filter's token for it: the secret alone, on a
    /// line of its own. Never the token itself in this file.
    pub token_file: PathBuf,
}

/// One `[[alert]]`: a webhook that chosen events are posted to (see
/// `alerts`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AlertSection {
    /// What the alert is called in the log and the panel.
    pub name: String,
    /// The file holding the webhook's address, alone on a line. Never the
    /// address itself in this file: whoever has it can post there.
    pub url_file: PathBuf,
    /// `discord` (the default) or `json`.
    pub format: Option<String>,
    /// The kinds of event to post, by their API names (omit: bans, mutes,
    /// kicks, maintenance, GM commands and what the game server reports).
    pub events: Option<Vec<String>>,
    /// The least seconds between two posts (2 to 3600; omit: 5). Events in
    /// between are gathered into the next post.
    pub min_interval_secs: Option<u64>,
}

/// One `[[gm.limited]]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GmLimitedSection {
    /// The accounts.
    pub accounts: Vec<String>,
    /// The commands they may send, with or without the `/`.
    pub commands: Vec<String>,
}

/// One `[[accounts.restricted]]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct RestrictedSection {
    /// The accounts.
    pub accounts: Vec<String>,
    /// The addresses they may log in from.
    pub allow: Vec<Cidr>,
}

/// `[accounts.login_failures]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LoginFailuresSection {
    /// Wrong passwords from one address that ban it.
    pub limit: u32,
    /// Seconds a wrong password counts.
    pub window_secs: u64,
    /// Seconds the address is banned for.
    pub ban_secs: u64,
}

/// One `[[opcode]]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OpcodeSection {
    /// The opcode.
    pub opcode: Op,
    /// A label for people; the filter does not read it.
    pub name: Option<String>,
    /// `forward` (default), `drop` or `disconnect`.
    pub action: Option<Action>,
    /// How often the opcode may be sent, per connection.
    pub rate: Option<Rate>,
    /// A cooldown: the opcode may be sent once, then again only this many
    /// seconds later. The same as a `rate` of one at once and one every so
    /// many seconds; give one or the other.
    pub cooldown_secs: Option<u32>,
    /// What is done past the rate: `drop` (default) or `disconnect`.
    pub on_rate: Option<Penalty>,
    /// The smallest payload, in bytes.
    pub min_payload: Option<usize>,
    /// The largest payload, in bytes.
    pub max_payload: Option<usize>,
    /// What is done with another size: `disconnect` (default) or `drop`.
    pub on_size: Option<Penalty>,
    /// Strikes one violation counts (default 1).
    pub strikes: Option<u32>,
}

/// `[theme]`: the front-end theme the filter answers with.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ThemeSection {
    /// The title intro.
    #[serde(default)]
    pub intro: String,
    /// The title music.
    #[serde(default)]
    pub bgm: String,
    /// The logo.
    #[serde(default)]
    pub logo: String,
    /// The copyright line.
    #[serde(default)]
    pub copyright: String,
    /// The top band's art.
    #[serde(default)]
    pub band_top: String,
    /// The bottom band's art.
    #[serde(default)]
    pub band_bottom: String,
}

/// `[packs]`: the asset packs the filter names and serves.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PacksSection {
    /// The folder of `.pk3` / `.zip` packs every client must load.
    pub dir: PathBuf,
    /// Where the filter serves them from (omit to serve none; then
    /// `base_url` is needed).
    pub listen: Option<SocketAddr>,
    /// The port clients are told, when it differs from `listen`'s (a port
    /// forward).
    pub public_port: Option<u16>,
    /// A base URL each pack's name is appended to: a CDN.
    pub base_url: Option<String>,
    /// Let clients keep their own packs and `custom/` folder too.
    #[serde(default)]
    pub local_extras: bool,
    /// Downloads served at once.
    #[serde(default = "default_max_downloads")]
    pub max_downloads: u32,
    /// Downloads one address may have at once.
    #[serde(default = "default_downloads_per_ip")]
    pub max_downloads_per_ip: u32,
    /// Requests one address may make a minute.
    #[serde(default = "default_requests_per_minute")]
    pub requests_per_minute: u32,
}

/// `[releases]`: the game's releases for the launcher, and the host launchers
/// download from.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ReleasesSection {
    /// The folder everything is kept in. `host` in it is what launchers need.
    #[serde(default = "default_releases_dir")]
    pub dir: PathBuf,
    /// Whether the filter serves launchers itself. `false` when another web
    /// server hands out `<dir>/host`.
    #[serde(default = "yes")]
    pub serve: bool,
    /// Where. Without it: port 443 with a certificate, 15781 without.
    pub listen: Option<SocketAddr>,
    /// The certificate and those that vouch for it (PEM), for HTTPS. Looked at
    /// again every ten minutes, so a renewed one is used without a restart.
    pub certificate: Option<PathBuf>,
    /// Its private key (PEM).
    pub key: Option<PathBuf>,
    /// Only launchers with a certificate from one of these authorities (PEM)
    /// get in: mTLS.
    pub client_authorities: Option<PathBuf>,
    /// Lets releases go out without a signature. Launchers refuse them unless
    /// they were built to take them.
    #[serde(default)]
    pub allow_unsigned: bool,
    /// How long pieces of the release before are kept, for players who are
    /// still downloading it.
    #[serde(default = "default_grace_minutes")]
    pub grace_minutes: u32,
    /// Downloads served at once.
    #[serde(default = "default_release_downloads")]
    pub max_downloads: u32,
    /// Downloads one address may have at once. A launcher makes eight.
    #[serde(default = "default_release_downloads_per_ip")]
    pub max_downloads_per_ip: u32,
    /// Where the panel fetches OpenLauncher's own programs from; empty for
    /// nowhere.
    #[serde(default = "default_programs_url")]
    pub programs_url: String,
    /// The public keys (armored) their list must be signed with, instead of
    /// TrueSRO's.
    pub programs_keys: Option<PathBuf>,
}

fn default_programs_url() -> String {
    "https://github.com/TrueSRO/OpenLauncher/releases/latest/download".into()
}

impl ReleasesSection {
    /// Where launchers are served, if the filter does that.
    pub fn address(&self) -> Option<SocketAddr> {
        let port = if self.certificate.is_some() {
            443
        } else {
            15781
        };
        let usual = SocketAddr::from(([0, 0, 0, 0], port));
        self.serve.then(|| self.listen.unwrap_or(usual))
    }
}

fn default_releases_dir() -> PathBuf {
    "releases".into()
}

fn yes() -> bool {
    true
}

fn default_grace_minutes() -> u32 {
    60
}

fn default_release_downloads() -> u32 {
    1024
}

fn default_release_downloads_per_ip() -> u32 {
    32
}

fn default_max_downloads() -> u32 {
    16
}

fn default_downloads_per_ip() -> u32 {
    2
}

fn default_requests_per_minute() -> u32 {
    60
}

/// What a token may do.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// Read everything, change nothing.
    Read,
    /// Read and change.
    Admin,
    /// Only the public reads under `/api/v1/site/`: the online count, the
    /// rankings, the uniques and what is planned, without accounts or
    /// addresses. For a server's website.
    Site,
}

/// One `[[admin.token]]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TokenSection {
    /// Who the token belongs to: the name events record.
    pub name: String,
    /// The SHA-256 of the token, in hex. The token itself is never stored.
    pub sha256: String,
    /// `admin` (default), `read` or `site`.
    #[serde(default = "default_role")]
    pub role: Role,
}

fn default_role() -> Role {
    Role::Admin
}

/// `[admin]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AdminSection {
    /// Where the API and the panel listen (omit to turn both off).
    pub listen: Option<SocketAddr>,
    /// The addresses that may reach them at all.
    #[serde(default = "default_admin_allow")]
    pub allow: Vec<Cidr>,
    /// The tokens.
    #[serde(default, rename = "token")]
    pub tokens: Vec<TokenSection>,
}

fn default_admin_allow() -> Vec<Cidr> {
    vec![
        "127.0.0.1".parse().expect("a literal address"),
        "::1".parse().expect("a literal address"),
    ]
}

impl Default for AdminSection {
    fn default() -> Self {
        AdminSection {
            listen: None,
            allow: default_admin_allow(),
            tokens: Vec::new(),
        }
    }
}

/// `[state]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct StateSection {
    /// The folder for the bans file.
    #[serde(default = "default_state_dir")]
    pub dir: PathBuf,
    /// Remember each account's addresses, PCs and characters across
    /// restarts, in `players.json`. Turned off, what was remembered is
    /// deleted.
    #[serde(default = "default_true")]
    pub remember_players: bool,
    /// How many days an address, PC, character or account is remembered
    /// after it was last seen.
    #[serde(default = "default_remember_days")]
    pub remember_days: u64,
}

/// The longest `remember_days` may be: ten years.
pub const REMEMBER_DAYS_MAX: u64 = 3650;

fn default_state_dir() -> PathBuf {
    PathBuf::from("state")
}

fn default_true() -> bool {
    true
}

fn default_remember_days() -> u64 {
    180
}

impl Default for StateSection {
    fn default() -> Self {
        StateSection {
            dir: default_state_dir(),
            remember_players: true,
            remember_days: default_remember_days(),
        }
    }
}

impl StateSection {
    /// For how many days players are remembered; `None` when they are not.
    pub fn remember(&self) -> Option<u64> {
        self.remember_players.then_some(self.remember_days)
    }
}

/// `[server]`: the game server's own settings (see `serverenv`).
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerSection {
    /// Experience gain for a character not in a party, in percent (100 is
    /// 1x). Skill points follow it unless `sp_ratio` is set.
    pub exp_ratio: Option<u32>,
    /// The same for a character in a party.
    pub exp_ratio_party: Option<u32>,
    /// Skill-point gain for a character not in a party, in percent (omit:
    /// it follows `exp_ratio`).
    pub sp_ratio: Option<u32>,
    /// The same for a character in a party (omit: it follows
    /// `exp_ratio_party`).
    pub sp_ratio_party: Option<u32>,
    /// The level a character needs to use the global chatting item (0: none).
    pub global_chat_min_level: Option<u32>,
    /// The level both sides of an exchange need (0: none).
    pub exchange_min_level: Option<u32>,
    /// The level a character needs to open a stall (0: none).
    pub stall_min_level: Option<u32>,
    /// The level a character needs to register or join a party-matching
    /// entry (0: none).
    pub party_match_min_level: Option<u32>,
    /// The level a character needs to form a party (the server's default: 5).
    pub party_create_min_level: Option<u32>,
    /// Seconds between two global messages of one character (0: none).
    pub global_chat_delay_secs: Option<u32>,
    /// Seconds between two exchange requests of one character (0: none).
    pub exchange_delay_secs: Option<u32>,
    /// Seconds between two stalls opened by one character (0: none).
    pub stall_delay_secs: Option<u32>,
    /// The logout countdown in seconds (the server's default: 5).
    pub logout_secs: Option<u32>,
    /// The logout countdown with trade goods on the transport (the server's
    /// default: 60).
    pub logout_trade_secs: Option<u32>,
    /// The highest plus an elixir can reach (the server's default and
    /// ceiling: 250).
    pub max_plus: Option<u32>,
    /// The level experience stops at (0: the level table's own).
    pub level_cap: Option<u32>,
    /// Accounts logged in from one device id at once (0: no limit). The id
    /// is what the client says it is.
    pub max_accounts_per_device: Option<u32>,
    /// Refuse a login whose client sent no device id.
    pub require_device_id: Option<bool>,
    /// Bots that declare themselves: `allowed`, `builtin` (only the
    /// client's own) or `refused`. It does not detect a bot that hides.
    pub bot_policy: Option<String>,
    /// Declared bots playing from one address at once (0: no limit).
    pub max_bots_per_ip: Option<u32>,
    /// Item drop chance, in percent.
    pub drop_item_ratio: Option<u32>,
    /// Gold dropped, in percent.
    pub drop_gold_ratio: Option<u32>,
    /// The server's capacity.
    pub max_players: Option<u32>,
    /// Accounts logged in from one address at once (0: no limit).
    pub max_users_per_ip: Option<u32>,
    /// Wrong passwords an account name may have before it is blocked.
    pub login_failure_tolerance: Option<u32>,
    /// Minutes that block lasts.
    pub login_failure_block_min: Option<u32>,
    /// The bag's size in slots.
    pub inventory_size: Option<u32>,
    /// Silk each account is given once.
    pub starting_silk: Option<u32>,
    /// The accounts allowed to run GM commands.
    pub gm_accounts: Option<Vec<String>>,
    /// Under inspection: every login but a GM's is refused.
    pub inspection: Option<bool>,
    /// Open-world player killing.
    pub player_killing: Option<bool>,
    /// Every gate teleport is free.
    pub teleport_free: Option<bool>,
    /// Any other `TRUESRO_*` setting, by its own name.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// `[log]`.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LogSection {
    /// `error`, `warn`, `info` (default), `debug` or `trace`.
    #[serde(default = "default_log_level")]
    pub level: String,
    /// A file every event is appended to, one JSON object a line (omit:
    /// events are kept in memory only).
    pub events_file: Option<PathBuf>,
    /// The size the events file may reach, in megabytes, before it is
    /// renamed to `<name>.1` (replacing the one before) and started again.
    /// The chat file is held to the same size.
    #[serde(default = "default_events_max_mb")]
    pub events_max_mb: u64,
    /// A file every logged chat line is appended to, one JSON object a line
    /// (omit: the chat log is kept in memory only). What is logged is set in
    /// `[chat]`.
    pub chat_file: Option<PathBuf>,
    /// How many days the game log keeps (`state/gamelog/`, a file a UTC
    /// day); 0 keeps none. At most 3650.
    #[serde(default = "default_game_days")]
    pub game_days: u32,
    /// The most a day of the game log may hold, in megabytes: past it that
    /// day's later events are not kept, and the filter says so once.
    #[serde(default = "default_game_day_max_mb")]
    pub game_day_max_mb: u64,
}

fn default_events_max_mb() -> u64 {
    64
}

fn default_game_days() -> u32 {
    90
}

fn default_game_day_max_mb() -> u64 {
    256
}

fn default_log_level() -> String {
    "info".to_string()
}

impl Default for LogSection {
    fn default() -> Self {
        LogSection {
            level: default_log_level(),
            events_file: None,
            events_max_mb: default_events_max_mb(),
            chat_file: None,
            game_days: default_game_days(),
            game_day_max_mb: default_game_day_max_mb(),
        }
    }
}

/// Why a configuration cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

fn err<T>(msg: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError(msg.into()))
}

impl Config {
    /// Parses the file's text.
    pub fn parse(text: &str) -> Result<Config, ConfigError> {
        let config: Config = toml::from_str(text).map_err(|e| ConfigError(e.to_string()))?;
        if config.game.is_some() {
            return err(
                "[game] is no more: block skills, items and jobs in the game server's own \
                 settings (blocked_skills, blocked_jobs, on the panel's Game server page), \
                 then take [game] out of this file",
            );
        }
        if !(1..=REMEMBER_DAYS_MAX).contains(&config.state.remember_days) {
            return err(format!(
                "[state] remember_days: 1 to {REMEMBER_DAYS_MAX}; to remember nobody, set remember_players = false"
            ));
        }
        Ok(config)
    }

    /// Reads and parses a file. Relative paths in it are made relative to
    /// the file's own folder.
    pub fn load(path: &Path) -> Result<Config, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ConfigError(format!("{}: {e}", path.display())))?;
        let mut config =
            Config::parse(&text).map_err(|e| ConfigError(format!("{}: {e}", path.display())))?;
        let base = path.parent().unwrap_or(Path::new(""));
        if config.state.dir.is_relative() {
            config.state.dir = base.join(&config.state.dir);
        }
        if let Some(packs) = &mut config.packs {
            if packs.dir.is_relative() {
                packs.dir = base.join(&packs.dir);
            }
        }
        if let Some(releases) = &mut config.releases {
            let paths = [
                Some(&mut releases.dir),
                releases.certificate.as_mut(),
                releases.key.as_mut(),
                releases.client_authorities.as_mut(),
                releases.programs_keys.as_mut(),
            ];
            for path in paths.into_iter().flatten().filter(|p| p.is_relative()) {
                *path = base.join(&*path);
            }
        }
        if let Some(control) = &mut config.control {
            if control.token_file.is_relative() {
                control.token_file = base.join(&control.token_file);
            }
        }
        for alert in &mut config.alerts {
            if alert.url_file.is_relative() {
                alert.url_file = base.join(&alert.url_file);
            }
        }
        for log in [&mut config.log.events_file, &mut config.log.chat_file]
            .into_iter()
            .flatten()
        {
            if log.is_relative() {
                *log = base.join(&*log);
            }
        }
        let mut denied = Vec::new();
        for file in &mut config.gate.deny_files {
            if file.is_relative() {
                *file = base.join(&*file);
            }
            let text = std::fs::read_to_string(&*file)
                .map_err(|e| ConfigError(format!("[gate] deny_files: {}: {e}", file.display())))?;
            let list = parse_cidr_list(&text)
                .map_err(|e| ConfigError(format!("[gate] deny_files: {}: {e}", file.display())))?;
            // Everybody is a typing error, not a block list.
            if list.iter().any(|c| c.prefix() == 0) {
                return err(format!(
                    "[gate] deny_files: {}: a /0 range is every address",
                    file.display()
                ));
            }
            denied.extend(list);
        }
        config.gate.deny_loaded = denied;

        Ok(config)
    }

    /// The gate's settings.
    pub fn gate(&self) -> Result<GateConfig, ConfigError> {
        let gate = GateConfig {
            max_connections: self.gate.max_connections,
            max_per_ip: self.gate.max_per_ip,
            shared: self.gate.shared.clone(),
            shared_max_per_ip: self.gate.shared_max_per_ip,
            connect_rate: self.gate.connect_rate,
            allow: self.gate.allow.clone(),
            deny: self.gate.deny.clone(),
            deny_lists: CidrSet::new(&self.gate.deny_loaded),
        };
        gate.validate()
            .map_err(|e| ConfigError(format!("[gate]: {e}")))?;
        Ok(gate)
    }

    /// The chat rules of `[chat]`.
    pub fn chat(&self) -> Result<ChatConfig, ConfigError> {
        let chat = ChatConfig {
            log: self.chat.log,
            log_private: self.chat.log_private,
            blocked_words: self.chat.blocked_words.clone(),
            max_chars: self.chat.max_chars,
            repeat: self
                .chat
                .repeat
                .as_ref()
                .map(|r| openfilter_core::chat::Repeat {
                    limit: r.limit,
                    window_secs: r.window_secs,
                }),
            block_links: self.chat.block_links,
            allowed_links: self.chat.allowed_links.clone(),
        };
        chat.validate()
            .map_err(|why| ConfigError(format!("[chat]: {why}")))?;
        Ok(chat)
    }

    /// The client for the game server's control API, when `[control]` is set.
    pub fn control(&self) -> Result<Option<Control>, ConfigError> {
        let Some(section) = &self.control else {
            return Ok(None);
        };
        Control::new(&section.url, section.token_file.clone())
            .map(Some)
            .map_err(|why| ConfigError(format!("[control] url: {why}")))
    }

    /// The alerts of `[[alert]]`, checked.
    pub fn alerts(&self) -> Result<Vec<Alert>, ConfigError> {
        let mut alerts: Vec<Alert> = Vec::new();
        for section in &self.alerts {
            let alert = Alert::new(
                &section.name,
                section.url_file.clone(),
                section.format.as_deref(),
                section.events.as_deref(),
                section.min_interval_secs,
            )
            .map_err(|why| ConfigError(format!("[[alert]] \"{}\": {why}", section.name)))?;
            if alerts.iter().any(|a| a.name == alert.name) {
                return err(format!(
                    "[[alert]]: two alerts are called \"{}\"",
                    alert.name
                ));
            }
            alerts.push(alert);
        }
        Ok(alerts)
    }

    /// The GM console rules of `[gm]`.
    pub fn gm(&self) -> Result<GmConfig, ConfigError> {
        let commands = |what: &str, written: &[String]| {
            written
                .iter()
                .map(|c| {
                    command_name(c).ok_or_else(|| {
                        ConfigError(format!(
                            "[gm] {what}: {c:?} is not a command name (letters, digits, _ and -)"
                        ))
                    })
                })
                .collect::<Result<Vec<String>, ConfigError>>()
        };
        let mut limited = Vec::new();
        for l in &self.gm.limited {
            limited.push(GmLimit {
                accounts: l.accounts.clone(),
                commands: commands("limited commands", &l.commands)?,
            });
        }
        let gm = GmConfig {
            log: self.gm.log,
            accounts: self.gm.accounts.clone(),
            blocked_commands: commands("blocked_commands", &self.gm.blocked_commands)?,
            limited,
        };
        gm.validate()
            .map_err(|why| ConfigError(format!("[gm]: {why}")))?;
        Ok(gm)
    }

    /// The account rules of `[accounts]`.
    pub fn accounts(&self) -> Result<AccountsConfig, ConfigError> {
        let a = &self.accounts;
        let accounts = AccountsConfig {
            max_sessions: a.max_sessions,
            max_per_ip: a.max_per_ip,
            shared: self.gate.shared.clone(),
            shared_max_per_ip: a.shared_max_per_ip,
            restricted: a
                .restricted
                .iter()
                .map(|r| Restriction {
                    accounts: r.accounts.clone(),
                    allow: r.allow.clone(),
                })
                .collect(),
            login_failures: a.login_failures.as_ref().map(|f| FailurePolicy {
                limit: f.limit,
                window_secs: f.window_secs,
                ban_secs: f.ban_secs,
            }),
            maintenance_accounts: a.maintenance_accounts.clone(),
        };
        accounts
            .validate()
            .map_err(|e| ConfigError(format!("[accounts]: {e}")))?;
        Ok(accounts)
    }

    /// The theme the filter serves, if the file has one.
    pub fn theme(&self) -> Option<Theme> {
        self.theme.as_ref().map(|t| Theme {
            intro: t.intro.clone(),
            bgm: t.bgm.clone(),
            logo: t.logo.clone(),
            copyright: t.copyright.clone(),
            band_top: t.band_top.clone(),
            band_bottom: t.band_bottom.clone(),
        })
    }

    /// The policy. `packs_answer` is the pack manifest's payload when the
    /// filter names packs: it is built from the folder's files once, at
    /// start, and carried over a reload.
    pub fn policy(&self, packs_answer: Option<Vec<u8>>) -> Result<Policy, ConfigError> {
        let s = &self.session;
        let mut rules: HashMap<u16, OpcodeRule> = HashMap::new();
        for section in &self.opcodes {
            let default = OpcodeRule::default();
            let rate = match (section.rate, section.cooldown_secs) {
                (Some(_), Some(_)) => {
                    return err(format!(
                        "[[opcode]]: {} has both a rate and cooldown_secs; give one",
                        section.opcode
                    ))
                }
                (rate, None) => rate,
                (None, Some(secs)) if (1..=86_400).contains(&secs) => Some(Rate {
                    burst: 1,
                    per_second: 1.0 / f64::from(secs),
                }),
                (None, Some(secs)) => {
                    return err(format!(
                        "[[opcode]]: {} cooldown_secs = {secs}: it must be 1 to 86400",
                        section.opcode
                    ))
                }
            };
            let rule = OpcodeRule {
                action: section.action.unwrap_or(default.action),
                rate,
                on_rate: section.on_rate.unwrap_or(default.on_rate),
                min_payload: section.min_payload.unwrap_or(default.min_payload),
                max_payload: section.max_payload.unwrap_or(default.max_payload),
                on_size: section.on_size.unwrap_or(default.on_size),
                strikes: section.strikes.unwrap_or(default.strikes),
            };
            if rules.insert(section.opcode.0, rule).is_some() {
                return err(format!(
                    "[[opcode]]: {} has two rules; an opcode has one",
                    section.opcode
                ));
            }
        }
        let edge_theme = match self.theme() {
            Some(theme) => Some(
                theme
                    .encode()
                    .map_err(|e| ConfigError(format!("[theme]: {e}")))?,
            ),
            None => None,
        };
        let secs = |v: Option<u64>| v.map(|s| s.saturating_mul(1000));
        let policy = Policy {
            max_payload: s.max_payload.unwrap_or(openfilter_wire::MAX_PAYLOAD),
            session_frames: s.frames,
            session_bytes: s.bytes,
            on_session_rate: s.on_rate.unwrap_or(Penalty::Drop),
            rules,
            unlisted: s.unlisted.unwrap_or(Action::Forward),
            pre_auth_opcodes: s
                .pre_login_opcodes
                .as_ref()
                .map(|ops| ops.iter().map(|op| op.0).collect()),
            pre_auth_max_frames: s.pre_login_max_frames,
            pre_auth_timeout_ms: secs(s.pre_login_timeout_secs),
            idle_timeout_ms: secs(s.idle_timeout_secs),
            strict_login: s.strict_login,
            strikes: self.strikes.as_ref().map(|k| StrikePolicy {
                limit: k.limit,
                window_ms: k.window_secs.saturating_mul(1000),
                ban_secs: k.ban_secs,
            }),
            edge_theme,
            edge_packs: packs_answer,
        };
        policy.validate().map_err(ConfigError)?;
        Ok(policy)
    }

    /// The listeners, each with the address it binds.
    pub fn listeners(&self) -> Result<Vec<(SocketAddr, ListenerConfig)>, ConfigError> {
        let mut out = Vec::new();
        let mut names: Vec<&str> = Vec::new();
        for l in &self.listeners {
            let ok_name = !l.name.is_empty()
                && l.name.len() <= 32
                && l.name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if !ok_name {
                return err(format!(
                    "[[listener]]: name {:?} must be 1-32 letters, digits, _ or -",
                    l.name
                ));
            }
            if names.contains(&l.name.as_str()) {
                return err(format!(
                    "[[listener]]: two listeners are named {:?}",
                    l.name
                ));
            }
            names.push(&l.name);
            let socket = l.upstream.strip_prefix(UNIX_PREFIX);
            if let Some(path) = socket {
                let why = if !cfg!(unix) {
                    Some("this system has no Unix sockets")
                } else if !path.starts_with('/') || path.len() > 103 {
                    Some("a Unix socket needs an absolute path of at most 103 bytes")
                } else if !l.proxy_header {
                    Some("a Unix socket needs proxy_header = true, or the server knows no player's address")
                } else {
                    None
                };
                if let Some(why) = why {
                    return err(format!("[[listener]] {}: upstream {path:?}: {why}", l.name));
                }
            }
            if l.shared_links > 0 && socket.is_none() {
                return err(format!(
                    "[[listener]] {}: shared_links needs a Unix socket as upstream",
                    l.name
                ));
            }
            if l.shared_links > 64 {
                return err(format!(
                    "[[listener]] {}: shared_links is at most 64",
                    l.name
                ));
            }
            let port_ok = l
                .upstream
                .rsplit_once(':')
                .is_some_and(|(host, port)| !host.is_empty() && port.parse::<u16>().is_ok());
            if socket.is_none() && !port_ok {
                return err(format!(
                    "[[listener]] {}: upstream {:?} is not host:port",
                    l.name, l.upstream
                ));
            }
            if l.connect_timeout_secs == 0 || l.write_timeout_secs == 0 {
                return err(format!(
                    "[[listener]] {}: a timeout must be above 0",
                    l.name
                ));
            }
            out.push((
                l.bind,
                ListenerConfig {
                    name: l.name.clone(),
                    upstream: l.upstream.clone(),
                    mode: l.mode,
                    proxy_header: l.proxy_header,
                    shared_links: l.shared_links,
                    connect_timeout: Duration::from_secs(l.connect_timeout_secs),
                    write_timeout: Duration::from_secs(l.write_timeout_secs),
                },
            ));
        }
        Ok(out)
    }

    /// Checks everything that can be checked without touching the network
    /// or the pack folder. Returns what the operator should be told but
    /// that does not stop the filter.
    pub fn validate(&self) -> Result<Vec<String>, ConfigError> {
        let mut warnings = Vec::new();
        self.silk_per_hour
            .validate()
            .map_err(|why| ConfigError(format!("[silk_per_hour] {why}")))?;
        if self.silk_per_hour.on() && self.control.is_none() {
            warnings.push(
                "[silk_per_hour] pays through the game server's control API: without [control] nobody is paid"
                    .to_string(),
            );
        }
        self.ingame
            .validate()
            .map_err(|why| ConfigError(format!("[ingame] {why}")))?;
        if self.ingame.enabled && self.control.is_none() {
            warnings.push(
                "[ingame] shows its windows through the game server's control API: without [control] nothing is shown"
                    .to_string(),
            );
        }
        if self.listeners.is_empty() {
            return err("no [[listener]]: the filter would listen for nothing");
        }
        let listeners = self.listeners()?;
        self.gate()?;
        self.policy(None)?;
        let chat = self.chat()?;
        if chat.log_private && !chat.log {
            warnings.push("[chat]: log_private does nothing without log = true".to_string());
        }
        if chat != ChatConfig::default() && self.listeners.iter().all(|l| l.mode == Mode::Opaque) {
            warnings.push(
                "[chat]: every listener is opaque, so no chat is read and no chat rule applies"
                    .to_string(),
            );
        }
        self.control()?;
        self.alerts()?;
        if let Some(section) = &self.control {
            let addr = crate::control::parse_url(&section.url).unwrap_or_default();
            if !crate::control::is_loopback(&addr) {
                warnings.push(format!(
                    "[control]: {} is not this machine, and the control API has no TLS: the token crosses the network in the clear. Reach it through a tunnel instead",
                    section.url
                ));
            }
        }
        let gm = self.gm()?;
        if gm != GmConfig::default() && self.listeners.iter().all(|l| l.mode == Mode::Opaque) {
            warnings.push(
                "[gm]: every listener is opaque, so no GM command is read and no GM rule applies"
                    .to_string(),
            );
        }
        let accounts = self.accounts()?;
        // The shared addresses are the gate's: listing them is no account rule.
        let has_account_rules = AccountsConfig {
            shared: Vec::new(),
            ..accounts.clone()
        } != AccountsConfig::default();
        if has_account_rules && self.listeners.iter().all(|l| l.mode == Mode::Opaque) {
            warnings.push(
                "[accounts]: every listener is opaque, so no login is read and no account rule applies"
                    .to_string(),
            );
        }
        if accounts.max_per_ip > 0
            && self
                .server
                .as_ref()
                .and_then(|s| s.max_users_per_ip)
                .unwrap_or(0)
                > 0
        {
            warnings.push(
                "[accounts] max_per_ip and [server] max_users_per_ip are both set: the server's own limit sees players' addresses only with proxy_header on, and the lower of the two is what holds"
                    .to_string(),
            );
        }

        let mut bound: Vec<SocketAddr> = listeners.iter().map(|(addr, _)| *addr).collect();
        if let Some(addr) = self.admin.listen {
            bound.push(addr);
        }
        if let Some(addr) = self.packs.as_ref().and_then(|p| p.listen) {
            bound.push(addr);
        }
        if let Some(addr) = self.releases.as_ref().and_then(ReleasesSection::address) {
            bound.push(addr);
        }
        for (i, a) in bound.iter().enumerate() {
            if bound[..i].contains(a) {
                return err(format!("{a} is bound twice"));
            }
        }

        // The API and the panel.
        let admin = &self.admin;
        let mut token_names: Vec<&str> = Vec::new();
        for t in &admin.tokens {
            if t.name.is_empty() || t.name.len() > 64 || t.name.chars().any(|c| c.is_control()) {
                return err("[[admin.token]]: name must be 1-64 printable characters");
            }
            // These are who the filter's own actions are recorded as.
            if t.name == "auto" || t.name == "ban" || t.name == "maintenance" {
                return err(format!(
                    "[[admin.token]]: the name {:?} is the filter's own",
                    t.name
                ));
            }
            if token_names.contains(&t.name.as_str()) {
                return err(format!(
                    "[[admin.token]]: two tokens are named {:?}",
                    t.name
                ));
            }
            token_names.push(&t.name);
            if t.sha256.len() != 64 || !t.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
                return err(format!(
                    "[[admin.token]] {}: sha256 must be 64 hex digits (run `openfilter token`)",
                    t.name
                ));
            }
        }
        if let Some(addr) = admin.listen {
            if admin.allow.is_empty() {
                return err("[admin]: allow is empty, so nobody could reach the API");
            }
            if admin.tokens.is_empty() {
                warnings.push(
                    "[admin]: no token is configured, so the API answers nothing but /health; run `openfilter token`"
                        .to_string(),
                );
            }
            if !addr.ip().is_loopback() {
                if admin.allow.iter().any(|c| c.prefix() == 0) {
                    return err(
                        "[admin]: the API listens beyond this machine and allow holds a /0 range; name the addresses that may reach it",
                    );
                }
                warnings.push(format!(
                    "[admin]: the API listens on {addr} over plain HTTP: a token sent to it can be read on the way. Reach it through a VPN, an SSH tunnel or a TLS reverse proxy"
                ));
            }
        }

        if let Some(packs) = &self.packs {
            if packs.listen.is_none() && packs.base_url.is_none() {
                return err("[packs]: neither listen nor base_url is set, so no client could download a pack");
            }
            if let Some(url) = &packs.base_url {
                if url.contains('?') {
                    return err("[packs]: base_url may not carry a query");
                }
                if let Some(why) = openfilter_core::truesro::pack_url_problem(url) {
                    return err(format!("[packs]: base_url: {why}"));
                }
            }
            if packs.max_downloads == 0
                || packs.max_downloads_per_ip == 0
                || packs.requests_per_minute == 0
            {
                return err("[packs]: the download limits must be above 0");
            }
            if packs.public_port == Some(0) {
                return err("[packs]: public_port must be above 0");
            }
        }

        if let Some(r) = &self.releases {
            if r.certificate.is_some() != r.key.is_some() {
                return err("[releases]: certificate and key go together");
            }
            if r.client_authorities.is_some() && r.certificate.is_none() {
                return err("[releases]: client_authorities needs a certificate");
            }
            if r.max_downloads == 0 || r.max_downloads_per_ip == 0 {
                return err("[releases]: the download limits must be above 0");
            }
        }

        if let Some(server) = &self.server {
            crate::serverenv::render(server)?;
        }

        match self.log.level.as_str() {
            "error" | "warn" | "info" | "debug" | "trace" => {}
            other => {
                return err(format!(
                    "[log]: level {other:?} is not error, warn, info, debug or trace"
                ))
            }
        }
        if self.log.game_days > openfilter_core::gamelog::DAYS_MAX {
            return err("[log]: game_days is at most 3650");
        }
        if self.log.game_day_max_mb == 0 {
            return err("[log]: game_day_max_mb must be above 0");
        }
        if self.log.events_max_mb == 0 {
            return err("[log]: events_max_mb must be above 0");
        }

        for l in &self.listeners {
            if let Some(path) = l.upstream.strip_prefix(UNIX_PREFIX) {
                warnings.push(format!(
                    "[[listener]] {}: start the server with -proxy-socket={path}, as the same user as this filter",
                    l.name
                ));
            } else if l.proxy_header {
                warnings.push(format!(
                    "[[listener]] {}: proxy_header is on; start the server with -proxy-trusted=<this filter's address> at the same time. A server that does not read the PROXY protocol v2 header stalls on every connection",
                    l.name
                ));
            }
            if l.mode == Mode::Opaque {
                warnings.push(format!(
                    "[[listener]] {}: opaque mode relays bytes unread; only [gate] applies to it",
                    l.name
                ));
            }
        }
        Ok(warnings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIMAL: &str = r#"
[[listener]]
name = "game"
bind = "0.0.0.0:15779"
upstream = "127.0.0.1:15778"
"#;

    fn with(extra: &str) -> Result<Config, ConfigError> {
        Config::parse(&format!("{MINIMAL}\n{extra}"))
    }

    fn valid(extra: &str) -> Vec<String> {
        with(extra).unwrap().validate().unwrap()
    }

    fn invalid(extra: &str) -> String {
        match with(extra) {
            Err(e) => e.0,
            Ok(c) => c.validate().expect_err("the configuration was accepted").0,
        }
    }

    #[test]
    fn a_listeners_mode_is_read_by_its_old_name_too() {
        #[derive(serde::Deserialize)]
        struct M {
            mode: Mode,
        }
        for name in ["truesro", "opensro"] {
            let m: M = toml::from_str(&format!("mode = \"{name}\"")).unwrap();
            assert_eq!(m.mode, Mode::Truesro);
        }
    }

    #[test]
    fn the_smallest_file_is_a_plain_relay() {
        let c = with("").unwrap();
        assert!(c.validate().unwrap().is_empty());
        assert_eq!(c.policy(None).unwrap(), Policy::default());
        assert_eq!(c.gate().unwrap(), GateConfig::default());
        let listeners = c.listeners().unwrap();
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].1.mode, Mode::Truesro);
        assert!(!listeners[0].1.proxy_header);
    }

    #[test]
    fn an_empty_file_listens_for_nothing_and_is_refused() {
        assert!(Config::parse("").unwrap().validate().is_err());
    }

    #[test]
    fn reads_the_account_rules() {
        let c = with(
            r#"
[accounts]
max_sessions = 1
max_per_ip = 3

[[accounts.restricted]]
accounts = ["gm_one", "gm_two"]
allow = ["198.51.100.0/24", "::1"]

[accounts.login_failures]
limit = 10
window_secs = 600
ban_secs = 900
"#,
        )
        .unwrap();
        assert!(c.validate().unwrap().is_empty());
        let a = c.accounts().unwrap();
        assert_eq!(a.max_sessions, 1);
        assert_eq!(a.max_per_ip, 3);
        assert_eq!(a.restricted.len(), 1);
        assert_eq!(a.restricted[0].accounts, ["gm_one", "gm_two"]);
        assert_eq!(a.restricted[0].allow.len(), 2);
        assert_eq!(
            a.login_failures,
            Some(FailurePolicy {
                limit: 10,
                window_secs: 600,
                ban_secs: 900
            })
        );
        // None is no rule at all.
        assert_eq!(
            with("").unwrap().accounts().unwrap(),
            AccountsConfig::default()
        );
    }

    #[test]
    fn reads_block_list_files_beside_the_configuration() {
        let dir =
            std::env::temp_dir().join(format!("openfilter-config-deny-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("lists")).unwrap();
        let path = dir.join("openfilter.toml");
        std::fs::write(
            &path,
            format!("{MINIMAL}\n[gate]\ndeny = [\"198.51.100.7\"]\ndeny_files = [\"lists/a.txt\", \"lists/b.txt\"]\n[log]\nevents_file = \"state/events.jsonl\"\n"),
        )
        .unwrap();
        std::fs::write(dir.join("lists/a.txt"), "# one\n203.0.113.0/24\n").unwrap();
        std::fs::write(
            dir.join("lists/b.txt"),
            "2001:db8::/32 # two\n\n203.0.114.9\n",
        )
        .unwrap();

        let c = Config::load(&path).unwrap();
        assert!(c.validate().unwrap().is_empty());
        assert_eq!(c.gate.deny_loaded.len(), 3);
        let gate = c.gate().unwrap();
        assert_eq!(gate.deny.len(), 1);
        assert_eq!(gate.deny_lists.len(), 3);
        assert!(gate.deny_lists.contains("203.0.113.200".parse().unwrap()));
        assert!(gate.deny_lists.contains("2001:db8::1".parse().unwrap()));
        assert!(!gate.deny_lists.contains("198.51.100.7".parse().unwrap()));
        // A path in the file is relative to the file.
        assert_eq!(c.log.events_file, Some(dir.join("state/events.jsonl")));
        // What the lists held is not part of the configuration that is shown.
        let shown = serde_json::to_string(&c).unwrap();
        assert!(!shown.contains("203.0.113.0"), "{shown}");

        // A line that is not a range stops the filter, and says where.
        std::fs::write(dir.join("lists/b.txt"), "203.0.114.9\nnonsense\n").unwrap();
        let why = Config::load(&path).unwrap_err().0;
        assert!(why.contains("b.txt") && why.contains("line 2"), "{why}");
        // So does a list that would refuse everybody, and a missing one.
        std::fs::write(dir.join("lists/b.txt"), "0.0.0.0/0\n").unwrap();
        assert!(Config::load(&path).unwrap_err().0.contains("every address"));
        std::fs::remove_file(dir.join("lists/b.txt")).unwrap();
        assert!(Config::load(&path).unwrap_err().0.contains("b.txt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cooldown_is_one_at_once_then_one_every_so_many_seconds() {
        let c = with("[[opcode]]\nopcode = 0x7062\ncooldown_secs = 4\nstrikes = 0\n").unwrap();
        let policy = c.policy(None).unwrap();
        let rule = &policy.rules[&0x7062];
        let rate = rule.rate.unwrap();
        assert_eq!(rate.burst, 1);
        assert_eq!(rate.per_second, 0.25);
        assert_eq!(rule.strikes, 0);

        let both = "[[opcode]]\nopcode = 0x7062\ncooldown_secs = 4\nrate = { burst = 1, per_second = 1.0 }";
        assert!(invalid(both).contains("give one"));
        assert!(invalid("[[opcode]]\nopcode = 0x7062\ncooldown_secs = 0").contains("1 to 86400"));
        assert!(
            invalid("[[opcode]]\nopcode = 0x7062\ncooldown_secs = 86401").contains("1 to 86400")
        );
    }

    #[test]
    fn reads_where_the_control_api_is() {
        assert!(with("").unwrap().control().unwrap().is_none());
        let c = with(
            "[control]\nurl = \"http://127.0.0.1:9470\"\ntoken_file = \"control-token.txt\"\n",
        )
        .unwrap();
        assert!(c.validate().unwrap().is_empty());
        assert!(c.control().unwrap().is_some());

        let far =
            with("[control]\nurl = \"http://203.0.113.9:9470\"\ntoken_file = \"t\"\n").unwrap();
        let warnings = far.validate().unwrap();
        assert!(
            warnings.iter().any(|w| w.contains("no TLS")),
            "{warnings:?}"
        );

        assert!(
            invalid("[control]\nurl = \"https://127.0.0.1:9470\"\ntoken_file = \"t\"")
                .contains("[control] url")
        );
        assert!(invalid("[control]\nurl = \"http://127.0.0.1:9470\"").contains("token_file"));
        assert!(invalid(
            "[control]\nurl = \"http://127.0.0.1:9470\"\ntoken_file = \"t\"\ntoken = \"x\""
        )
        .contains("token"));
    }

    #[test]
    fn reads_the_alerts() {
        assert!(with("").unwrap().alerts().unwrap().is_empty());
        let c = with(
            "[[alert]]\nname = \"staff\"\nurl_file = \"staff-hook.txt\"\n\
             [[alert]]\nname = \"log\"\nurl_file = \"log-hook.txt\"\nformat = \"json\"\n\
             events = [\"violation\", \"login_refused\"]\nmin_interval_secs = 30\n",
        )
        .unwrap();
        assert!(c.validate().unwrap().is_empty());
        let alerts = c.alerts().unwrap();
        assert_eq!(alerts.len(), 2);
        assert!(alerts[0].wants("banned") && !alerts[0].wants("violation"));
        assert!(alerts[1].wants("violation") && !alerts[1].wants("banned"));

        let one = "[[alert]]\nname = \"staff\"\nurl_file = \"h.txt\"\n";
        assert!(invalid(&format!("{one}{one}")).contains("two alerts"));
        assert!(invalid(&format!("{one}events = [\"baned\"]")).contains("\"baned\""));
        assert!(invalid(&format!("{one}format = \"slack\"")).contains("discord or json"));
        assert!(invalid(&format!("{one}min_interval_secs = 0")).contains("min_interval_secs"));
        // The address goes in a file, never here.
        assert!(invalid(&format!("{one}url = \"https://hooks.example/x\"")).contains("url"));
        assert!(invalid("[[alert]]\nname = \"staff\"").contains("url_file"));
    }

    #[test]
    fn reads_the_gm_rules() {
        let c = with(
            "[gm]\nlog = true\naccounts = [\"GM_One\", \"Helper\"]\nblocked_commands = [\"/Give\"]\n\
             [[gm.limited]]\naccounts = [\"Helper\"]\ncommands = [\"chatban\", \"/unchatban\"]\n",
        )
        .unwrap();
        assert!(c.validate().unwrap().is_empty());
        let gm = c.gm().unwrap();
        assert!(gm.log);
        assert_eq!(gm.accounts, ["GM_One", "Helper"]);
        assert_eq!(gm.blocked_commands, ["give"]);
        assert_eq!(gm.limited[0].commands, ["chatban", "unchatban"]);
        assert_eq!(with("").unwrap().gm().unwrap(), GmConfig::default());

        assert!(invalid("[gm]\nblocked = [\"give\"]").contains("blocked"));
        assert!(invalid("[gm]\nblocked_commands = [\"give all\"]").contains("give all"));
        assert!(invalid("[[gm.limited]]\naccounts = []\ncommands = [\"heal\"]").contains("[gm]"));
        assert!(invalid("[[gm.limited]]\naccounts = [\"Helper\"]").contains("commands"));
    }

    #[test]
    fn reads_the_chat_rules() {
        let c =
            with("[chat]\nlog = true\nblocked_words = [\"gold4sale\"]\nmax_chars = 120\n").unwrap();
        assert!(c.validate().unwrap().is_empty());
        let chat = c.chat().unwrap();
        assert!(chat.log && !chat.log_private);
        assert_eq!(chat.blocked_words, ["gold4sale"]);
        assert_eq!(chat.max_chars, 120);
        // Nothing is read or refused unless asked.
        assert_eq!(with("").unwrap().chat().unwrap(), ChatConfig::default());

        assert!(invalid("[chat]\nlogs = true").contains("logs"));
        assert!(invalid("[chat]\nblocked_words = [\" \"]").contains("[chat]"));
        let warned = with("[chat]\nlog_private = true\n")
            .unwrap()
            .validate()
            .unwrap();
        assert!(
            warned.iter().any(|w| w.contains("log_private")),
            "{warned:?}"
        );
    }

    #[test]
    fn refuses_account_rules_that_could_not_mean_what_they_say() {
        assert!(invalid("[accounts]\nmax_sesions = 1").contains("max_sesions"));
        assert!(
            invalid("[[accounts.restricted]]\naccounts = [\"gm\"]\nallow = []")
                .contains("[accounts]")
        );
        assert!(
            invalid("[[accounts.restricted]]\naccounts = []\nallow = [\"::1\"]")
                .contains("names no account")
        );
        assert!(invalid(
            "[[accounts.restricted]]\naccounts = [\"gm\"]\nallow = [\"::1\"]\n[[accounts.restricted]]\naccounts = [\"GM\"]\nallow = [\"::1\"]"
        )
        .contains("two rules"));
        assert!(
            invalid("[accounts.login_failures]\nlimit = 0\nwindow_secs = 60\nban_secs = 60")
                .contains("limit")
        );
        assert!(with("[accounts.login_failures]\nlimit = 3").is_err());
    }

    #[test]
    fn warns_when_account_rules_can_not_apply_or_overlap() {
        let w = Config::parse(
            "[[listener]]\nname = \"retail\"\nbind = \"0.0.0.0:15884\"\nupstream = \"127.0.0.1:15885\"\nmode = \"opaque\"\n[accounts]\nmax_sessions = 1",
        )
        .unwrap()
        .validate()
        .unwrap();
        assert!(w.iter().any(|w| w.contains("no account rule applies")));
        let w = valid("[accounts]\nmax_per_ip = 2\n[server]\nmax_users_per_ip = 3");
        assert!(w.iter().any(|w| w.contains("max_users_per_ip")));
        assert!(valid("[accounts]\nmax_per_ip = 2").is_empty());
    }

    #[test]
    fn unknown_keys_are_refused() {
        assert!(invalid("[gate]\nmax_conections = 5").contains("max_conections"));
        assert!(invalid("[sesion]\n").contains("sesion"));
        assert!(with("[session]\nfrmes = { burst = 1, per_second = 1.0 }").is_err());
        assert!(with("[session]\nframes = { burst = 1, per_sec = 1.0 }").is_err());
    }

    #[test]
    fn reads_the_limits() {
        let c = with(
            r#"
[gate]
max_connections = 500
max_per_ip = 4
connect_rate = { burst = 10, per_second = 0.5 }
allow = ["10.0.0.0/8"]
deny = ["203.0.113.7"]

[session]
max_payload = 8192
frames = { burst = 200, per_second = 100.0 }
bytes = { burst = 65536, per_second = 32768.0 }
on_rate = "disconnect"
unlisted = "drop"
pre_login_opcodes = [1, "0x0003", 5, 7, 9]
pre_login_max_frames = 10
pre_login_timeout_secs = 30
idle_timeout_secs = 600
strict_login = true

[strikes]
limit = 10
window_secs = 60
ban_secs = 900

[[opcode]]
opcode = "0x0001"
name = "login"
rate = { burst = 5, per_second = 0.2 }
min_payload = 4
max_payload = 512

[[opcode]]
opcode = 28705
action = "drop"
strikes = 0
"#,
        )
        .unwrap();
        assert!(c.validate().unwrap().is_empty());
        let gate = c.gate().unwrap();
        assert_eq!(gate.max_connections, 500);
        assert_eq!(gate.max_per_ip, 4);
        assert_eq!(gate.allow.len(), 1);
        assert!(gate.shared.is_empty());

        let cafe = with(
            "[gate]\nmax_per_ip = 2\nshared = [\"198.51.100.7\"]\nshared_max_per_ip = 30\n[accounts]\nshared_max_per_ip = 10",
        )
        .unwrap();
        assert_eq!(cafe.gate().unwrap().shared_max_per_ip, 30);
        let accounts = cafe.accounts().unwrap();
        assert_eq!(accounts.shared.len(), 1);
        assert_eq!(accounts.shared_max_per_ip, 10);
        let silk =
            with("[silk_per_hour]\namount = 5\nbalance = \"gift\"\none_per = \"address\"").unwrap();
        assert_eq!(silk.silk_per_hour.amount, 5);
        assert_eq!(silk.silk_per_hour.every_minutes, 60);
        assert!(silk
            .validate()
            .unwrap()
            .iter()
            .any(|w| w.contains("[silk_per_hour]")));
        assert!(with("[silk_per_hour]\nevery_minutes = 0")
            .unwrap()
            .validate()
            .is_err());
        assert!(with("[silk_per_hour]\nevry_minutes = 5").is_err());
        // In-game windows: off unless asked for, each window on by itself.
        assert!(!cafe.ingame.enabled);
        let shown = with("[ingame]\nenabled = true\nrankings = false").unwrap();
        assert!(shown.ingame.enabled && shown.ingame.status && !shown.ingame.rankings);
        assert!(shown
            .validate()
            .unwrap()
            .iter()
            .any(|w| w.contains("[ingame]")));
        assert!(with("[ingame]\nenabeld = true").is_err());
        let titled = with(
            "[ingame]\nenabled = true\n[[ingame.title]]\ntext = \"Unique Hunter\"\nboard = \"uniques\"\nneeds = 10\n[ingame.rename]\nprice = 500",
        )
        .unwrap();
        assert_eq!(titled.ingame.titles[0].needs, 10);
        assert_eq!(titled.ingame.rename.balance, "silk");
        assert!(titled.validate().is_ok());
        assert!(with("[[ingame.title]]\ntext = \"<b>\"")
            .unwrap()
            .validate()
            .is_err());
        assert!(with("[gate]\nshared = [\"0.0.0.0/0\"]")
            .unwrap()
            .gate()
            .is_err());

        let p = c.policy(None).unwrap();
        assert_eq!(p.max_payload, 8192);
        assert_eq!(p.on_session_rate, Penalty::Disconnect);
        assert_eq!(p.unlisted, Action::Drop);
        assert_eq!(p.pre_auth_opcodes, Some(vec![1, 3, 5, 7, 9]));
        assert_eq!(p.pre_auth_max_frames, Some(10));
        assert_eq!(p.pre_auth_timeout_ms, Some(30_000));
        assert_eq!(p.idle_timeout_ms, Some(600_000));
        assert!(p.strict_login);
        assert_eq!(
            p.strikes,
            Some(StrikePolicy {
                limit: 10,
                window_ms: 60_000,
                ban_secs: 900
            })
        );
        let login = p.rule(0x0001).unwrap();
        assert_eq!(login.action, Action::Forward);
        assert_eq!(login.min_payload, 4);
        assert_eq!(login.max_payload, 512);
        assert_eq!(login.on_rate, Penalty::Drop);
        let walk = p.rule(0x7021).unwrap();
        assert_eq!(walk.action, Action::Drop);
        assert_eq!(walk.strikes, 0);
    }

    #[test]
    fn opcodes_are_numbers_or_hex_text() {
        let op = |s: &str| -> Result<Op, toml::de::Error> {
            #[derive(Deserialize)]
            struct T {
                op: Op,
            }
            toml::from_str::<T>(&format!("op = {s}")).map(|t| t.op)
        };
        assert_eq!(op("28705").unwrap(), Op(0x7021));
        assert_eq!(op("\"0x7021\"").unwrap(), Op(0x7021));
        assert_eq!(op("\"0X00fe\"").unwrap(), Op(0x00FE));
        assert_eq!(op("\"9\"").unwrap(), Op(9));
        assert_eq!(op("0x7021").unwrap(), Op(0x7021), "TOML's own hex");
        assert!(op("65536").is_err());
        assert!(op("-1").is_err());
        assert!(op("\"0xZZ\"").is_err());
        assert!(op("\"walk\"").is_err());
        assert_eq!(Op(0x7021).to_string(), "0x7021");
    }

    #[test]
    fn refuses_what_cannot_hold() {
        assert!(
            invalid("[[opcode]]\nopcode = 1\n[[opcode]]\nopcode = \"0x0001\"")
                .contains("two rules")
        );
        assert!(
            invalid("[session]\nbytes = { burst = 100, per_second = 100.0 }").contains("burst")
        );
        assert!(invalid("[gate]\nmax_connections = 0").contains("max_connections"));
        // The rules [game] held are the game server's now.
        assert!(invalid("[game]\nblocked_skills = [1201]").contains("Game server page"));
        assert!(invalid("[log]\nlevel = \"loud\"").contains("loud"));
        assert!(invalid("[state]\nremember_days = 0").contains("remember_players = false"));
        assert!(invalid("[state]\nremember_days = 99999").contains("3650"));
        assert!(invalid("[gate]\nallow = [\"not-an-address\"]").contains("not-an-address"));
        assert!(invalid("[theme]\nlogo = \"../evil.png\"").contains("logo"));
        assert!(
            invalid("[session]\npre_login_opcodes = [1]\n[theme]\nintro = \"roc\"")
                .contains("0x0005")
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_unix_socket_as_upstream() {
        let listener = |upstream: &str, header: bool| {
            format!("[[listener]]\nname = \"a\"\nbind = \"0.0.0.0:1\"\nupstream = {upstream:?}\nproxy_header = {header}")
        };
        let config: Config = toml::from_str(&listener("unix:/run/g.sock", true)).unwrap();
        assert_eq!(
            config.listeners().unwrap()[0].1.upstream,
            "unix:/run/g.sock"
        );
        for (text, why) in [
            (listener("unix:/run/g.sock", false), "proxy_header = true"),
            (
                listener("127.0.0.1:2", true) + "\nshared_links = 4",
                "needs a Unix socket",
            ),
            (
                listener("unix:/run/g.sock", true) + "\nshared_links = 65",
                "at most 64",
            ),
            (listener("unix:g.sock", true), "absolute path"),
            (
                listener(&format!("unix:/{}", "x".repeat(103)), true),
                "at most 103",
            ),
        ] {
            let config: Config = toml::from_str(&text).unwrap();
            let e = config.listeners().unwrap_err().to_string();
            assert!(e.contains(why), "{e}");
        }
    }

    #[test]
    fn refuses_bad_listeners() {
        let two = "[[listener]]\nname = \"game\"\nbind = \"0.0.0.0:1\"\nupstream = \"a:1\"";
        assert!(invalid(two).contains("two listeners"));
        let same_bind = "[[listener]]\nname = \"b\"\nbind = \"0.0.0.0:15779\"\nupstream = \"a:1\"";
        assert!(invalid(same_bind).contains("bound twice"));
        let bad = |l: &str| Config::parse(l).unwrap().validate().unwrap_err().0;
        assert!(
            bad("[[listener]]\nname = \"a b\"\nbind = \"0.0.0.0:1\"\nupstream = \"a:1\"")
                .contains("name")
        );
        assert!(
            bad("[[listener]]\nname = \"a\"\nbind = \"0.0.0.0:1\"\nupstream = \"nohost\"")
                .contains("host:port")
        );
        assert!(bad("[[listener]]\nname = \"a\"\nbind = \"0.0.0.0:1\"\nupstream = \"a:1\"\nwrite_timeout_secs = 0")
            .contains("timeout"));
        assert!(Config::parse(
            "[[listener]]\nname = \"a\"\nbind = \"0.0.0.0:1\"\nupstream = \"a:1\"\nmode = \"retail\""
        )
        .is_err());
    }

    #[test]
    fn the_panel_is_off_until_asked_for_and_closed_until_a_token_exists() {
        let c = with("").unwrap();
        assert_eq!(c.admin.listen, None);
        assert_eq!(c.admin.allow, default_admin_allow());

        let w = valid("[admin]\nlisten = \"127.0.0.1:15790\"");
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("no token"));

        let token = format!(
            "[admin]\nlisten = \"127.0.0.1:15790\"\n[[admin.token]]\nname = \"owner\"\nsha256 = \"{}\"",
            "ab".repeat(32)
        );
        assert!(valid(&token).is_empty());
    }

    #[test]
    fn a_panel_beyond_this_machine_must_name_who_may_reach_it() {
        let hash = "ab".repeat(32);
        let remote = |allow: &str| {
            format!(
                "[admin]\nlisten = \"0.0.0.0:15790\"\nallow = [{allow}]\n[[admin.token]]\nname = \"owner\"\nsha256 = \"{hash}\""
            )
        };
        assert!(invalid(&remote("")).contains("allow is empty"));
        assert!(invalid(&remote("\"0.0.0.0/0\"")).contains("/0"));
        assert!(invalid(&remote("\"::/0\"")).contains("/0"));
        let w = valid(&remote("\"198.51.100.7\""));
        assert_eq!(w.len(), 1);
        assert!(w[0].contains("plain HTTP"));
    }

    #[test]
    fn refuses_bad_tokens() {
        let token = |name: &str, hash: &str| {
            format!("[admin]\nlisten = \"127.0.0.1:1\"\n[[admin.token]]\nname = \"{name}\"\nsha256 = \"{hash}\"")
        };
        let good = "ab".repeat(32);
        assert!(invalid(&token("owner", "abc")).contains("64 hex"));
        assert!(invalid(&token("owner", &"zz".repeat(32))).contains("64 hex"));
        assert!(invalid(&token("auto", &good)).contains("filter's own"));
        assert!(invalid(&token("", &good)).contains("name"));
        let twice = format!(
            "{}\n[[admin.token]]\nname = \"owner\"\nsha256 = \"{good}\"",
            token("owner", &good)
        );
        assert!(invalid(&twice).contains("two tokens"));
        assert!(with(&format!(
            "[admin]\n[[admin.token]]\nname = \"a\"\nsha256 = \"{good}\"\nrole = \"root\""
        ))
        .is_err());
    }

    #[test]
    fn packs_need_a_way_to_be_downloaded() {
        assert!(invalid("[packs]\ndir = \"packs\"").contains("neither"));
        assert!(valid("[packs]\ndir = \"packs\"\nlisten = \"0.0.0.0:15780\"").is_empty());
        assert!(
            valid("[packs]\ndir = \"packs\"\nbase_url = \"https://cdn.example.com/p\"").is_empty()
        );
        assert!(invalid("[packs]\ndir = \"packs\"\nbase_url = \"ftp://x/p\"").contains("base_url"));
        assert!(
            invalid("[packs]\ndir = \"packs\"\nbase_url = \"https://x/p?a=1\"").contains("query")
        );
        assert!(
            invalid("[packs]\ndir = \"packs\"\nlisten = \"0.0.0.0:1\"\nmax_downloads = 0")
                .contains("above 0")
        );
    }

    #[test]
    fn warns_about_what_the_operator_should_know() {
        let w = valid("[[listener]]\nname = \"retail\"\nbind = \"0.0.0.0:15884\"\nupstream = \"127.0.0.1:15885\"\nmode = \"opaque\"\nproxy_header = true");
        assert_eq!(w.len(), 2);
        assert!(w.iter().any(|w| w.contains("PROXY protocol")));
        assert!(w.iter().any(|w| w.contains("opaque")));
    }

    #[test]
    fn the_example_file_is_valid() {
        let text = include_str!("../../../openfilter.example.toml");
        let c = Config::parse(text).unwrap();
        let warnings = c.validate().unwrap();
        assert!(
            warnings.iter().all(|w| w.contains("no token")),
            "{warnings:?}"
        );
        c.policy(None).unwrap();
    }

    #[test]
    fn relative_paths_follow_the_file() {
        let dir = std::env::temp_dir().join(format!("openfilter-config-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("openfilter.toml");
        std::fs::write(
            &path,
            format!("{MINIMAL}\n[packs]\ndir = \"mypacks\"\nlisten = \"0.0.0.0:1\""),
        )
        .unwrap();
        let c = Config::load(&path).unwrap();
        assert_eq!(c.state.dir, dir.join("state"));
        assert_eq!(
            c.state.remember(),
            Some(180),
            "players are remembered by default"
        );
        assert_eq!(c.packs.unwrap().dir, dir.join("mypacks"));
        assert!(Config::load(&dir.join("missing.toml")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn launchers_get_a_port_of_their_own() {
        let releases = |text: &str| -> ReleasesSection { toml::from_str(text).unwrap() };
        let at = |text: &str| releases(text).address().map(|a| a.to_string());
        assert_eq!(at("").as_deref(), Some("0.0.0.0:15781"));
        let tls = "certificate = \"a\"\nkey = \"b\"\n";
        assert_eq!(at(tls).as_deref(), Some("0.0.0.0:443"));
        let own = format!("{tls}listen = \"[::]:8443\"");
        assert_eq!(at(&own).as_deref(), Some("[::]:8443"));
        assert_eq!(at("serve = false"), None);
        assert!(toml::from_str::<ReleasesSection>("port = 1").is_err());
    }

    #[test]
    fn the_releases_files_are_beside_the_configuration() {
        let dir = std::env::temp_dir().join(format!("openfilter-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("of.toml");
        let text = include_str!("../../../openfilter.example.toml").to_owned()
            + "\n[releases]\ncertificate = \"c\"\nkey = \"k\"\nclient_authorities = \"a\"\nprograms_keys = \"p\"\n";
        std::fs::write(&path, text).unwrap();
        let r = Config::load(&path).unwrap().releases.unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(r.dir, dir.join("releases"));
        let files = [r.certificate, r.key, r.client_authorities, r.programs_keys];
        assert_eq!(files, ["c", "k", "a", "p"].map(|f| Some(dir.join(f))));
    }
}
