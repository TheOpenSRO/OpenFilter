//! What every connection shares, and what an API reads and changes.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use openfilter_core::accounts::{
    account_key, AccountBan, Accounts, AccountsConfig, LoginRefusal, Maintenance,
};
use openfilter_core::bucket::{Rate, TokenBucket};
use openfilter_core::chat::{Channel, ChatConfig, ChatMemory, ChatRules, Mute, MuteKind};
use openfilter_core::event::Event;
use openfilter_core::gate::{Ban, GateConfig, Gatekeeper, Reject};
use openfilter_core::gm::GmConfig;
use openfilter_core::guard::{BotAnswered, RefusedLogin};
use openfilter_core::inspect::{Inspector, InspectorFactory};
use openfilter_core::net::{any_contains, canonical, Cidr};
use openfilter_core::policy::Policy;
use openfilter_core::records::{Alt, Hit, Record, Records};
use openfilter_core::truesro::{BotKind, ChatSent, GmCommand};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, Notify};

use crate::history::{History, Sample};
use crate::stats::{OpcodeCount, Stats, StatsSnapshot};
use crate::store;
use crate::top::{Trouble, Troubled, Troubles};

/// Events kept for the API's list.
const EVENT_RING: usize = 2_000;
/// Events a slow stream reader may fall behind by before it misses some.
const EVENT_CHANNEL: usize = 1_024;
/// How many "connection refused" events are reported: a flood of refused
/// connections is counted in full but must not push everything else out of
/// the event list.
const REJECT_EVENTS: Rate = Rate {
    burst: 20,
    per_second: 5.0,
};

/// Locks a mutex whether or not a thread panicked while holding it: the
/// values behind these locks stay usable, and one failed task must not take
/// the filter down with it.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// An [`Event`] with its number and its time.
#[derive(Clone, Debug, Serialize)]
pub struct Stamped {
    /// The event's number: they count up from 1 with no gaps.
    pub seq: u64,
    /// When it happened, in Unix seconds.
    pub unix: u64,
    /// What happened.
    #[serde(flatten)]
    pub event: Event,
}

/// One open connection, as the API lists it.
#[derive(Clone, Debug, Serialize)]
pub struct SessionInfo {
    /// The filter's number for the connection.
    pub id: u64,
    /// The listener it arrived on.
    pub listener: String,
    /// The client's address.
    pub ip: IpAddr,
    /// The client's port.
    pub port: u16,
    /// When it opened, in Unix seconds.
    pub opened_unix: u64,
    /// Whether the server has accepted a login on it.
    pub authenticated: bool,
    /// The account's user name, once logged in.
    pub username: Option<String>,
    /// The character in the world on it, once one has entered.
    pub character: Option<String>,
    /// The tag of the device id its client sent before logging in: the
    /// id's first 12 hex characters, as TrueSRO's server shows it. Two
    /// connections with one tag are one installed client. Set at login.
    pub device: Option<String>,
    /// The kind of bot the server has accepted on it (`external`,
    /// `beside-client` or `builtin`), from the bot hello and the server's
    /// answer as they passed. A bot that does not declare itself is not
    /// detected.
    pub bot: Option<BotKind>,
    /// Frames the client has sent.
    pub client_frames: u64,
    /// Bytes the client has sent.
    pub client_bytes: u64,
    /// Frames the server has sent.
    pub server_frames: u64,
    /// Bytes the server has sent.
    pub server_bytes: u64,
    /// Client frames refused.
    pub violations: u64,
}

/// One connection's entry in the hub: its live counters, and how to end it.
pub(crate) struct SessionShared {
    pub id: u64,
    pub listener: String,
    pub peer: SocketAddr,
    pub opened_unix: u64,
    pub authenticated: AtomicBool,
    pub username: Mutex<Option<String>>,
    pub client_frames: AtomicU64,
    pub client_bytes: AtomicU64,
    pub server_frames: AtomicU64,
    pub server_bytes: AtomicU64,
    pub violations: AtomicU64,
    /// Woken to end the connection.
    pub kick: Notify,
    /// Who asked, once somebody has.
    pub kicked_by: Mutex<Option<String>>,
    /// The character in the world on it.
    pub character: Mutex<Option<String>>,
    /// The lines it sent lately, for the chat rule against repeats.
    pub chat_memory: Mutex<ChatMemory>,
    /// The tag of the device id its client sent before logging in.
    pub device: Mutex<Option<String>>,
    /// The kind of bot the server has accepted on it.
    pub bot: Mutex<Option<BotKind>>,
}

impl SessionShared {
    fn info(&self) -> SessionInfo {
        SessionInfo {
            id: self.id,
            listener: self.listener.clone(),
            ip: self.peer.ip(),
            port: self.peer.port(),
            opened_unix: self.opened_unix,
            authenticated: self.authenticated.load(Ordering::Relaxed),
            username: lock(&self.username).clone(),
            character: lock(&self.character).clone(),
            device: lock(&self.device).clone(),
            bot: *lock(&self.bot),
            client_frames: self.client_frames.load(Ordering::Relaxed),
            client_bytes: self.client_bytes.load(Ordering::Relaxed),
            server_frames: self.server_frames.load(Ordering::Relaxed),
            server_bytes: self.server_bytes.load(Ordering::Relaxed),
            violations: self.violations.load(Ordering::Relaxed),
        }
    }
}

struct EventLog {
    next_seq: u64,
    ring: VecDeque<Stamped>,
    reject_budget: Option<TokenBucket>,
}

/// The filter's shared state.
pub struct Hub {
    started: Instant,
    policy: RwLock<Arc<Policy>>,
    policy_generation: AtomicU64,
    gate: Mutex<Gatekeeper>,
    sessions: Mutex<HashMap<u64, Arc<SessionShared>>>,
    next_session: AtomicU64,
    pub(crate) stats: Stats,
    history: Mutex<History>,
    /// Where the history is kept across a restart.
    history_path: Option<PathBuf>,
    /// The addresses there has been the most trouble with.
    troubles: Mutex<Troubles>,
    events: Mutex<EventLog>,
    event_tx: broadcast::Sender<Stamped>,
    inspectors: RwLock<Vec<Arc<dyn InspectorFactory>>>,
    bans_path: Option<PathBuf>,
    bans_dirty: AtomicBool,
    accounts: Mutex<Accounts>,
    account_bans_path: Option<PathBuf>,
    account_bans_dirty: AtomicBool,
    maintenance_path: Option<PathBuf>,
    gm: Mutex<GmConfig>,
    chat: Mutex<ChatRules>,
    chat_log: Mutex<ChatLog>,
    chat_tx: broadcast::Sender<ChatEntry>,
    said_tx: broadcast::Sender<ChatEntry>,
    mutes_path: Option<PathBuf>,
    mutes_dirty: AtomicBool,
    audit: Mutex<VecDeque<AuditEntry>>,
    audit_path: Option<PathBuf>,
    audit_dirty: AtomicBool,
    records: Mutex<Records>,
    records_path: Option<PathBuf>,
    records_dirty: AtomicBool,
    /// How many days the records keep what they saw; `None` when players
    /// are not remembered.
    records_days: Mutex<Option<u64>>,
    /// When the records were last written (or looked at for writing).
    records_saved: Mutex<Option<Instant>>,
}

/// The players' records' file: beside the bans'.
const RECORDS_FILE: &str = "players.json";
/// How often the records are written when they have changed.
const RECORDS_EVERY: std::time::Duration = std::time::Duration::from_secs(300);

/// The audit trail's file: beside the bans'.
const AUDIT_FILE: &str = "audit.json";
/// The file the history is kept in, beside the bans.
const HISTORY_FILE: &str = "history.json";
/// How many operator actions the audit trail keeps: the newest.
const AUDIT_RING: usize = 1_000;

/// One thing an operator did, as the audit trail keeps it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AuditEntry {
    /// When, in Unix seconds.
    pub unix: u64,
    /// Who: the name of the operator's token.
    pub by: String,
    /// What, as the event list writes that event.
    pub event: serde_json::Value,
}

/// The mutes' file: beside the bans'.
const MUTES_FILE: &str = "mutes.json";
/// How many chat lines are kept in memory for the chat log.
const CHAT_RING: usize = 5000;

struct ChatLog {
    next_seq: u64,
    ring: VecDeque<ChatEntry>,
}

/// One chat line a client sent, as the chat log keeps it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct ChatEntry {
    /// The line's number: rises by one a line.
    pub seq: u64,
    /// When, in Unix seconds.
    pub unix: u64,
    /// The connection it came from.
    pub session: u64,
    /// The client's address.
    pub ip: IpAddr,
    /// The account.
    pub account: Option<String>,
    /// The character, when it has entered the world.
    pub character: Option<String>,
    /// The channel.
    pub channel: Channel,
    /// Who a whisper is for; empty otherwise.
    pub target: String,
    /// The text.
    pub text: String,
    /// Why the chat rules dropped it (`chat_muted`, `chat_word`,
    /// `chat_length`); `None` when it was sent on to the server.
    pub refused: Option<&'static str>,
    /// The tag of the connection's PC, when its client sent one: for the
    /// chat games' one entry per PC. Not written to the log.
    #[serde(skip)]
    pub device: Option<String>,
}

/// The account bans' file: beside the address bans'.
const ACCOUNT_BANS_FILE: &str = "account-bans.json";
/// The file that is there while maintenance is on, so a restart keeps it.
const MAINTENANCE_FILE: &str = "maintenance.json";
/// Who a connection ended by maintenance is recorded as kicked by.
pub(crate) const BY_MAINTENANCE: &str = "maintenance";

/// One logged-in account, as the API lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct AccountInfo {
    /// The account's name, as it logged in.
    pub account: String,
    /// The connections it is logged in on.
    pub sessions: Vec<u64>,
    /// The addresses those come from.
    pub addresses: Vec<IpAddr>,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

impl Hub {
    /// A hub enforcing `policy` behind a gate set up as `gate`.
    ///
    /// With `bans_path`, the bans in that file are loaded now and every
    /// change is written back to it; the account bans are kept the same way
    /// in `account-bans.json` beside it. A file that exists and cannot be
    /// read is an error: the filter does not start without the bans it had.
    ///
    /// The hub starts with no account rules; see [`Hub::set_accounts`].
    pub fn new(
        policy: Policy,
        gate: GateConfig,
        bans_path: Option<PathBuf>,
    ) -> io::Result<Arc<Hub>> {
        let mut gatekeeper = Gatekeeper::new(gate);
        let mut accounts = Accounts::new(AccountsConfig::default());
        let account_bans_path = bans_path
            .as_ref()
            .map(|p| p.with_file_name(ACCOUNT_BANS_FILE));
        if let Some(path) = &bans_path {
            let now = unix_now();
            for ban in store::load_bans::<Ban>(path)? {
                if !ban.expired(now) {
                    gatekeeper.ban(ban);
                }
            }
        }
        if let Some(path) = &account_bans_path {
            let now = unix_now();
            let loaded = store::load_bans::<AccountBan>(path)
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
            for ban in loaded {
                if !ban.expired(now) {
                    accounts.ban(ban);
                }
            }
        }
        let maintenance_path = bans_path
            .as_ref()
            .map(|p| p.with_file_name(MAINTENANCE_FILE));
        if let Some(path) = &maintenance_path {
            accounts.set_maintenance(store::load_value::<Maintenance>(path)?);
        }
        let mutes_path = bans_path.as_ref().map(|p| p.with_file_name(MUTES_FILE));
        let mut chat = ChatRules::default();
        if let Some(path) = &mutes_path {
            let now = unix_now();
            let loaded = store::load_bans::<Mute>(path)
                .map_err(|e| io::Error::new(e.kind(), format!("{}: {e}", path.display())))?;
            for mute in loaded {
                if !mute.expired(now) {
                    // A name the file holds was accepted when it was placed.
                    let _ = chat.mute(mute);
                }
            }
        }
        let audit_path = bans_path.as_ref().map(|p| p.with_file_name(AUDIT_FILE));
        let audit: VecDeque<AuditEntry> = match &audit_path {
            Some(path) => store::load_value::<Vec<AuditEntry>>(path)?
                .unwrap_or_default()
                .into(),
            None => VecDeque::new(),
        };
        // The history is a convenience: a file of it that cannot be read is
        // set aside by starting again, not a reason to stay down.
        let history_path = bans_path.as_ref().map(|p| p.with_file_name(HISTORY_FILE));
        let history = match &history_path {
            Some(path) => match store::load_value::<crate::history::Saved>(path) {
                Ok(saved) => History::restore(saved.unwrap_or_default(), unix_now()),
                Err(e) => {
                    tracing::warn!(error = %e, "the history file could not be read; starting it again");
                    History::default()
                }
            },
            None => History::default(),
        };
        let records_path = bans_path.as_ref().map(|p| p.with_file_name(RECORDS_FILE));
        let records = match &records_path {
            Some(path) => store::load_value::<Records>(path)?.unwrap_or_default(),
            None => Records::default(),
        };
        let (event_tx, _) = broadcast::channel(EVENT_CHANNEL);
        let (chat_tx, _) = broadcast::channel(EVENT_CHANNEL);
        let (said_tx, _) = broadcast::channel(EVENT_CHANNEL);
        Ok(Arc::new(Hub {
            started: Instant::now(),
            policy: RwLock::new(Arc::new(policy)),
            policy_generation: AtomicU64::new(0),
            gate: Mutex::new(gatekeeper),
            sessions: Mutex::new(HashMap::new()),
            next_session: AtomicU64::new(1),
            stats: Stats::new(),
            history: Mutex::new(history),
            history_path,
            troubles: Mutex::new(Troubles::default()),
            events: Mutex::new(EventLog {
                next_seq: 1,
                ring: VecDeque::with_capacity(EVENT_RING),
                reject_budget: None,
            }),
            event_tx,
            inspectors: RwLock::new(Vec::new()),
            bans_path,
            bans_dirty: AtomicBool::new(false),
            accounts: Mutex::new(accounts),
            account_bans_path,
            account_bans_dirty: AtomicBool::new(false),
            maintenance_path,
            gm: Mutex::new(GmConfig::default()),
            chat: Mutex::new(chat),
            chat_log: Mutex::new(ChatLog {
                next_seq: 1,
                ring: VecDeque::new(),
            }),
            chat_tx,
            said_tx,
            mutes_path,
            mutes_dirty: AtomicBool::new(false),
            audit: Mutex::new(audit),
            audit_path,
            audit_dirty: AtomicBool::new(false),
            records: Mutex::new(records),
            records_path,
            records_dirty: AtomicBool::new(false),
            records_days: Mutex::new(None),
            records_saved: Mutex::new(None),
        }))
    }

    // --- the GM console ---

    /// Puts GM console rules in force: at start, and again at a reload. The
    /// caller has validated them.
    pub fn set_gm(&self, cfg: GmConfig) {
        *lock(&self.gm) = cfg;
    }

    /// The GM console rules in force.
    pub fn gm_config(&self) -> GmConfig {
        lock(&self.gm).clone()
    }

    /// A GM console line a connection is sending: counted, put to the GM
    /// rules, and noted in an event when it is refused or when lines are
    /// logged. Returns whether it goes on to the server.
    pub(crate) fn gm_command(&self, shared: &SessionShared, command: &GmCommand) -> bool {
        let account = lock(&shared.username).clone();
        let (verdict, log) = {
            let rules = lock(&self.gm);
            (rules.check(account.as_deref(), command), rules.log)
        };
        self.stats.gm_commands.fetch_add(1, Ordering::Relaxed);
        let refused = verdict.err().map(|r| r.as_str());
        if refused.is_some() {
            self.stats.gm_refused.fetch_add(1, Ordering::Relaxed);
        }
        if log || refused.is_some() {
            self.emit(Event::GmCommand {
                session: shared.id,
                ip: shared.peer.ip(),
                username: account,
                character: command.character.clone(),
                line: command.line.clone(),
                refused,
            });
        }
        refused.is_none()
    }

    // --- chat ---

    /// Puts chat rules in force: at start, and again at a reload. Mutes are
    /// kept. The caller has validated them.
    pub fn set_chat(&self, cfg: ChatConfig) {
        lock(&self.chat).set_config(cfg);
    }

    /// The chat rules in force.
    pub fn chat_config(&self) -> ChatConfig {
        lock(&self.chat).config().clone()
    }

    /// A chat line a connection is sending: counted, put to the chat rules
    /// and kept for the chat log when that is on. Returns whether it goes on
    /// to the server.
    pub(crate) fn chat(&self, shared: &SessionShared, line: &ChatSent) -> bool {
        let account = lock(&shared.username).clone();
        let character = lock(&shared.character).clone();
        let channel = Channel::of(line.kind);
        let (verdict, logged) = {
            let rules = lock(&self.chat);
            let mut memory = lock(&shared.chat_memory);
            (
                rules.check(
                    account.as_deref(),
                    character.as_deref(),
                    line,
                    &mut memory,
                    unix_now(),
                ),
                rules.logged(channel),
            )
        };
        self.stats.chat_lines.fetch_add(1, Ordering::Relaxed);
        let refused = verdict.err().map(|r| r.as_str());
        if logged {
            let entry = {
                let mut log = lock(&self.chat_log);
                let entry = ChatEntry {
                    seq: log.next_seq,
                    unix: unix_now(),
                    session: shared.id,
                    ip: shared.peer.ip(),
                    account: account.clone(),
                    character: character.clone(),
                    channel,
                    target: line.target.clone(),
                    text: line.text.clone(),
                    refused,
                    device: None,
                };
                log.next_seq += 1;
                if log.ring.len() == CHAT_RING {
                    log.ring.pop_front();
                }
                log.ring.push_back(entry.clone());
                entry
            };
            let _ = self.chat_tx.send(entry);
        }
        // The public chat for the chat games, logged or not: a line the
        // rules let through, said in the world to everyone near or to all.
        if refused.is_none()
            && matches!(channel, Channel::All | Channel::Global)
            && self.said_tx.receiver_count() > 0
        {
            let _ = self.said_tx.send(ChatEntry {
                seq: 0,
                unix: unix_now(),
                session: shared.id,
                ip: shared.peer.ip(),
                account: account.clone(),
                character: character.clone(),
                channel,
                target: String::new(),
                text: line.text.clone(),
                refused: None,
                device: lock(&shared.device).clone(),
            });
        }
        if let Some(reason) = refused {
            self.stats.chat_refused.fetch_add(1, Ordering::Relaxed);
            self.emit(Event::ChatRefused {
                session: shared.id,
                ip: shared.peer.ip(),
                username: account,
                character,
                channel,
                reason,
            });
        }
        refused.is_none()
    }

    /// The chat lines numbered above `after`, oldest first, at most `limit`.
    pub fn chat_after(&self, after: u64, limit: usize) -> Vec<ChatEntry> {
        lock(&self.chat_log)
            .ring
            .iter()
            .filter(|e| e.seq > after)
            .take(limit)
            .cloned()
            .collect()
    }

    /// The most recent `limit` chat lines, oldest first.
    pub fn recent_chat(&self, limit: usize) -> Vec<ChatEntry> {
        let log = lock(&self.chat_log);
        let skip = log.ring.len().saturating_sub(limit);
        log.ring.iter().skip(skip).cloned().collect()
    }

    /// Chat lines as they are logged.
    pub fn subscribe_chat(&self) -> broadcast::Receiver<ChatEntry> {
        self.chat_tx.subscribe()
    }

    /// Every line of the public chat (everyone near, and all) the chat
    /// rules let through, whether or not the chat log keeps it: what the
    /// chat games hear. `seq` is 0: these are not the log's lines.
    pub fn subscribe_said(&self) -> broadcast::Receiver<ChatEntry> {
        self.said_tx.subscribe()
    }

    /// Mutes an account or a character: its chat is dropped until the mute
    /// ends or is lifted. `Err` says why the name cannot be muted.
    pub fn mute(
        &self,
        kind: MuteKind,
        name: &str,
        reason: &str,
        by: &str,
        duration_secs: Option<u64>,
    ) -> Result<Mute, String> {
        let now = unix_now();
        let mute = Mute {
            kind,
            name: name.to_string(),
            reason: reason.to_string(),
            by: by.to_string(),
            created_unix: now,
            expires_unix: duration_secs.map(|d| now.saturating_add(d)),
        };
        lock(&self.chat).mute(mute.clone())?;
        self.mutes_dirty.store(true, Ordering::Release);
        self.emit(Event::Muted { mute: mute.clone() });
        Ok(mute)
    }

    /// Lifts a mute. Returns whether there was one.
    pub fn unmute(&self, kind: MuteKind, name: &str, by: &str) -> bool {
        match lock(&self.chat).unmute(kind, name) {
            Some(mute) => {
                self.mutes_dirty.store(true, Ordering::Release);
                self.emit(Event::Unmuted {
                    kind,
                    name: mute.name,
                    by: by.to_string(),
                });
                true
            }
            None => false,
        }
    }

    /// The mutes in force, the newest first.
    pub fn mutes(&self) -> Vec<Mute> {
        lock(&self.chat).mutes()
    }

    /// A character entered the world on a connection.
    pub(crate) fn entered_world(&self, shared: &SessionShared, character: &str) {
        *lock(&shared.character) = Some(character.to_string());
        if let Some(account) = lock(&shared.username).as_deref() {
            if lock(&self.records_days).is_some() {
                lock(&self.records).character(account, character, unix_now());
                self.records_dirty.store(true, Ordering::Release);
            }
        }
        self.emit(Event::CharacterEntered {
            session: shared.id,
            ip: shared.peer.ip(),
            username: lock(&shared.username).clone(),
            character: character.to_string(),
        });
    }

    /// The server answered a connection's bot hello: `bot` is the kind it
    /// now has on, if any.
    pub(crate) fn bot_answered(
        &self,
        shared: &SessionShared,
        bot: Option<BotKind>,
        answered: BotAnswered,
    ) {
        *lock(&shared.bot) = bot;
        self.emit(Event::BotDeclared {
            session: shared.id,
            ip: shared.peer.ip(),
            username: lock(&shared.username).clone(),
            kind: answered.kind,
            on: answered.on,
            verdict: answered.verdict,
        });
    }
    /// Ends the connections a character is in the world on. Returns how
    /// many.
    pub fn kick_character(&self, character: &str, by: &str) -> usize {
        let key = account_key(character);
        let covered: Vec<Arc<SessionShared>> = lock(&self.sessions)
            .values()
            .filter(|s| {
                lock(&s.character)
                    .as_deref()
                    .is_some_and(|c| account_key(c) == key)
            })
            .cloned()
            .collect();
        for shared in &covered {
            self.kick_shared(shared, by);
            self.emit(Event::Kicked {
                session: shared.id,
                by: by.to_string(),
            });
        }
        covered.len()
    }

    /// Puts account rules in force: at start, and again at a reload. Who is
    /// logged in and the account bans are kept. The caller has validated
    /// them.
    pub fn set_accounts(&self, cfg: AccountsConfig) {
        lock(&self.accounts).set_config(cfg);
    }

    /// The account rules in force.
    pub fn accounts_config(&self) -> AccountsConfig {
        lock(&self.accounts).config().clone()
    }

    /// Adds a rule of your own: every connection opened from now on gets an
    /// inspector from `factory`, asked after the built-in rules. Add them
    /// before serving.
    pub fn add_inspector(&self, factory: Arc<dyn InspectorFactory>) {
        self.inspectors
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push(factory);
    }

    pub(crate) fn make_inspectors(&self, ip: IpAddr) -> Vec<Box<dyn Inspector>> {
        self.inspectors
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|f| f.create(ip))
            .collect()
    }

    /// Milliseconds since the hub was made: the clock the engine is given.
    pub fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// The wall clock, in Unix seconds.
    pub fn now_unix(&self) -> u64 {
        unix_now()
    }

    /// The policy in force.
    pub fn policy(&self) -> Arc<Policy> {
        Arc::clone(&self.policy.read().unwrap_or_else(|e| e.into_inner()))
    }

    /// A number that changes whenever the policy does: a session compares it
    /// to know when to take the new one.
    pub(crate) fn policy_generation(&self) -> u64 {
        self.policy_generation.load(Ordering::Acquire)
    }

    /// Puts a new policy and new gate settings in force, for open
    /// connections too. The caller has validated both.
    pub fn reload(&self, policy: Policy, gate: GateConfig, by: &str) {
        *self.policy.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(policy);
        self.policy_generation.fetch_add(1, Ordering::AcqRel);
        lock(&self.gate).set_config(gate);
        self.emit(Event::Reloaded { by: by.to_string() });
    }

    /// The gate's settings in force.
    pub fn gate_config(&self) -> GateConfig {
        lock(&self.gate).config().clone()
    }

    // --- connections ---

    /// Asks the gate to let a connection in and, when it does, enters it in
    /// the session list.
    pub(crate) fn admit(
        &self,
        listener: &str,
        peer: SocketAddr,
    ) -> Result<Arc<SessionShared>, Reject> {
        let peer = SocketAddr::new(canonical(peer.ip()), peer.port());
        let verdict = lock(&self.gate).admit(peer.ip(), self.now_ms(), unix_now());
        if let Err(why) = verdict {
            self.stats.rejected(why);
            self.trouble(peer.ip(), Trouble::Rejected);
            self.emit(Event::Rejected {
                listener: listener.to_string(),
                ip: peer.ip(),
                reason: why,
            });
            return Err(why);
        }
        self.stats.accepted.fetch_add(1, Ordering::Relaxed);
        let shared = Arc::new(SessionShared {
            id: self.next_session.fetch_add(1, Ordering::Relaxed),
            listener: listener.to_string(),
            peer,
            opened_unix: unix_now(),
            authenticated: AtomicBool::new(false),
            username: Mutex::new(None),
            client_frames: AtomicU64::new(0),
            client_bytes: AtomicU64::new(0),
            server_frames: AtomicU64::new(0),
            server_bytes: AtomicU64::new(0),
            violations: AtomicU64::new(0),
            kick: Notify::new(),
            kicked_by: Mutex::new(None),
            character: Mutex::new(None),
            chat_memory: Mutex::new(ChatMemory::default()),
            device: Mutex::new(None),
            bot: Mutex::new(None),
        });
        lock(&self.sessions).insert(shared.id, Arc::clone(&shared));
        self.emit(Event::SessionOpened {
            session: shared.id,
            listener: listener.to_string(),
            ip: peer.ip(),
        });
        Ok(shared)
    }

    /// A connection that was admitted has ended.
    pub(crate) fn release(&self, shared: &SessionShared, reason: &str) {
        lock(&self.sessions).remove(&shared.id);
        lock(&self.gate).release(shared.peer.ip());
        if shared.authenticated.load(Ordering::Relaxed) {
            if let Some(name) = lock(&shared.username).as_deref() {
                lock(&self.accounts).logged_out(name, shared.peer.ip());
            }
        }
        self.stats.closed.fetch_add(1, Ordering::Relaxed);
        self.emit(Event::SessionClosed {
            session: shared.id,
            ip: shared.peer.ip(),
            reason: reason.to_string(),
            client_frames: shared.client_frames.load(Ordering::Relaxed),
            server_frames: shared.server_frames.load(Ordering::Relaxed),
            seconds: unix_now().saturating_sub(shared.opened_unix),
        });
    }

    /// Match a server UI action to exactly one authenticated session. Use
    /// the same device tag or fallback address as public chat entries.
    pub fn player_place(&self, account: &str, character: &str) -> Option<String> {
        if account.is_empty() || character.is_empty() {
            return None;
        }
        let sessions = lock(&self.sessions);
        let mut found = sessions.values().filter(|s| {
            s.authenticated.load(Ordering::Relaxed)
                && lock(&s.character).as_deref() == Some(character)
                && lock(&s.username).as_deref() == Some(account)
        });
        let player = found.next()?;
        if found.next().is_some() {
            return None;
        }
        let device = lock(&player.device).clone();
        Some(
            device
                .filter(|d| !d.is_empty())
                .unwrap_or_else(|| player.peer.ip().to_string()),
        )
    }

    /// The open connections, oldest first.
    pub fn sessions(&self) -> Vec<SessionInfo> {
        let mut out: Vec<SessionInfo> = lock(&self.sessions).values().map(|s| s.info()).collect();
        out.sort_by_key(|s| s.id);
        out
    }

    /// Ends connection `id`. `false` when there is no such connection.
    pub fn kick(&self, id: u64, by: &str) -> bool {
        let Some(shared) = lock(&self.sessions).get(&id).cloned() else {
            return false;
        };
        self.kick_shared(&shared, by);
        self.emit(Event::Kicked {
            session: id,
            by: by.to_string(),
        });
        true
    }

    fn kick_shared(&self, shared: &SessionShared, by: &str) {
        lock(&shared.kicked_by).get_or_insert_with(|| by.to_string());
        // notify_one keeps a permit, so a session that is not waiting at
        // this instant still ends at its next wait.
        shared.kick.notify_one();
    }

    // --- logins ---

    /// Asks the account rules whether the login a connection is sending may
    /// go on to the server. A refusal is counted and reported here.
    pub(crate) fn check_login(
        &self,
        shared: &SessionShared,
        name: &str,
    ) -> Result<(), LoginRefusal> {
        let ip = shared.peer.ip();
        let trusted = any_contains(&lock(&self.gate).config().allow, ip);
        let verdict = lock(&self.accounts).check_login(name, ip, trusted, unix_now());
        if let Err(refusal) = &verdict {
            self.stats.login_refusals.fetch_add(1, Ordering::Relaxed);
            self.trouble(ip, Trouble::LoginFailure);
            self.emit(Event::LoginRefused {
                session: shared.id,
                ip,
                username: name.to_string(),
                reason: refusal.as_str(),
            });
        }
        verdict
    }

    /// The server accepted a connection's login.
    pub(crate) fn logged_in(
        &self,
        shared: &SessionShared,
        username: Option<String>,
        device: Option<String>,
    ) {
        if let Some(name) = &username {
            lock(&self.accounts).logged_in(name, shared.peer.ip());
            if lock(&self.records_days).is_some() {
                lock(&self.records).login(
                    name,
                    &shared.peer.ip().to_string(),
                    device.as_deref(),
                    unix_now(),
                );
                self.records_dirty.store(true, Ordering::Release);
            }
        }
        *lock(&shared.username) = username.clone();
        *lock(&shared.device) = device.clone();
        shared.authenticated.store(true, Ordering::Relaxed);
        self.stats.logins.fetch_add(1, Ordering::Relaxed);
        self.emit(Event::Login {
            session: shared.id,
            ip: shared.peer.ip(),
            username,
            device,
        });
    }

    /// The server refused a connection's login. A wrong password is counted
    /// against the address, which is banned when it reaches the limit of the
    /// account rules; any other refusal is the server's own business.
    pub(crate) fn login_failed(&self, shared: &SessionShared, refused: RefusedLogin) {
        if !refused.wrong_password {
            return;
        }
        let ip = shared.peer.ip();
        self.stats.login_failures.fetch_add(1, Ordering::Relaxed);
        self.trouble(ip, Trouble::LoginFailure);
        self.emit(Event::LoginFailed {
            session: shared.id,
            ip,
            username: refused.username,
        });
        // An address the operator trusts is not banned for it.
        if any_contains(&lock(&self.gate).config().allow, ip) {
            return;
        }
        let ban_secs = lock(&self.accounts).login_failed(ip, unix_now());
        if let Some(secs) = ban_secs {
            self.ban(Cidr::host(ip), "wrong passwords", "auto", Some(secs));
        }
    }

    /// Accounts logged in now.
    pub fn accounts_online(&self) -> usize {
        lock(&self.accounts).online()
    }

    /// The logged-in accounts with their connections, by name.
    pub fn accounts(&self) -> Vec<AccountInfo> {
        let mut by_key: HashMap<String, AccountInfo> = HashMap::new();
        let mut sessions: Vec<Arc<SessionShared>> =
            lock(&self.sessions).values().cloned().collect();
        sessions.sort_by_key(|s| s.id);
        for s in sessions {
            if !s.authenticated.load(Ordering::Relaxed) {
                continue;
            }
            let Some(name) = lock(&s.username).clone() else {
                continue;
            };
            let entry = by_key
                .entry(account_key(&name))
                .or_insert_with(|| AccountInfo {
                    account: name,
                    sessions: Vec::new(),
                    addresses: Vec::new(),
                });
            entry.sessions.push(s.id);
            if !entry.addresses.contains(&s.peer.ip()) {
                entry.addresses.push(s.peer.ip());
            }
        }
        let mut out: Vec<AccountInfo> = by_key.into_values().collect();
        out.sort_by_key(|a| account_key(&a.account));
        out
    }

    /// Ends every connection logged in as `account`. Returns how many.
    pub fn kick_account(&self, account: &str, by: &str) -> usize {
        let key = account_key(account);
        let covered = self.sessions_where(|name, _| account_key(name) == key);
        for shared in &covered {
            self.kick_shared(shared, by);
            self.emit(Event::Kicked {
                session: shared.id,
                by: by.to_string(),
            });
        }
        covered.len()
    }

    /// The logged-in connections whose account name and address `pick`
    /// chooses.
    fn sessions_where(&self, pick: impl Fn(&str, IpAddr) -> bool) -> Vec<Arc<SessionShared>> {
        lock(&self.sessions)
            .values()
            .filter(|s| {
                lock(&s.username)
                    .as_deref()
                    .is_some_and(|name| pick(name, s.peer.ip()))
            })
            .cloned()
            .collect()
    }

    // --- maintenance ---

    /// Turns maintenance on or off. While it is on, every login but the
    /// staff's (`maintenance_accounts`, and the gate's allow list) is
    /// refused with the server's own "under inspection" answer. With `kick`,
    /// turning it on also ends the connections logged in as anyone else.
    /// Returns how many were ended. It is kept across a restart.
    pub fn set_maintenance(&self, on: bool, note: &str, by: &str, kick: bool) -> usize {
        let maintenance = on.then(|| Maintenance {
            by: by.to_string(),
            since_unix: unix_now(),
            note: note.to_string(),
        });
        lock(&self.accounts).set_maintenance(maintenance.clone());
        if let Some(path) = &self.maintenance_path {
            if let Err(e) = store::save_value(path, maintenance.as_ref()) {
                tracing::error!(error = %e, "maintenance could not be written to disk; a restart will not keep it");
            }
        }
        let mut kicked = 0;
        if on && kick {
            let allow = lock(&self.gate).config().allow.clone();
            let players = {
                let accounts = lock(&self.accounts);
                self.sessions_where(|name, ip| !accounts.staff(name, any_contains(&allow, ip)))
            };
            kicked = players.len();
            for shared in players {
                self.kick_shared(&shared, BY_MAINTENANCE);
            }
        }
        self.emit(Event::Maintenance {
            on,
            by: by.to_string(),
            kicked,
        });
        kicked
    }

    /// The maintenance in force, if it is on.
    pub fn maintenance(&self) -> Option<Maintenance> {
        lock(&self.accounts).maintenance().cloned()
    }

    // --- account bans ---

    /// Bans an account and ends the connections logged in as it.
    /// `duration_secs` of `None` bans until lifted. The caller has checked
    /// the name (`accounts::account_name_problem`).
    pub fn ban_account(
        &self,
        account: &str,
        reason: &str,
        by: &str,
        duration_secs: Option<u64>,
    ) -> AccountBan {
        let now = unix_now();
        let ban = AccountBan {
            account: account.to_string(),
            reason: reason.to_string(),
            by: by.to_string(),
            created_unix: now,
            expires_unix: duration_secs.map(|d| now.saturating_add(d)),
        };
        lock(&self.accounts).ban(ban.clone());
        self.account_bans_dirty.store(true, Ordering::Release);
        self.emit(Event::AccountBanned { ban: ban.clone() });
        let key = account_key(account);
        for shared in self.sessions_where(|name, _| account_key(name) == key) {
            self.kick_shared(&shared, "ban");
        }
        ban
    }

    /// Lifts the ban on `account`. `false` when there is none.
    pub fn unban_account(&self, account: &str, by: &str) -> bool {
        let lifted = lock(&self.accounts).unban(account);
        match lifted {
            Some(ban) => {
                self.account_bans_dirty.store(true, Ordering::Release);
                self.emit(Event::AccountUnbanned {
                    account: ban.account,
                    by: by.to_string(),
                });
                true
            }
            None => false,
        }
    }

    /// The account bans that hold now, oldest first.
    pub fn account_bans(&self) -> Vec<AccountBan> {
        lock(&self.accounts).bans(unix_now())
    }

    // --- bans ---

    /// Places a ban and ends the open connections it covers. `duration_secs`
    /// of `None` bans until lifted. Addresses on the gate's allow list are
    /// not ended: a ban does not apply to them.
    pub fn ban(&self, target: Cidr, reason: &str, by: &str, duration_secs: Option<u64>) -> Ban {
        let now = unix_now();
        let ban = Ban {
            target,
            reason: reason.to_string(),
            by: by.to_string(),
            created_unix: now,
            expires_unix: duration_secs.map(|d| now.saturating_add(d)),
        };
        let allow = {
            let mut gate = lock(&self.gate);
            gate.ban(ban.clone());
            gate.config().allow.clone()
        };
        self.bans_dirty.store(true, Ordering::Release);
        self.emit(Event::Banned { ban: ban.clone() });
        let covered: Vec<Arc<SessionShared>> = lock(&self.sessions)
            .values()
            .filter(|s| target.contains(s.peer.ip()) && !any_contains(&allow, s.peer.ip()))
            .cloned()
            .collect();
        for shared in covered {
            self.kick_shared(&shared, "ban");
        }
        ban
    }

    /// The ban for a connection that reached its strike limit. Its address,
    /// unless other accounts are logged in from there: a household, an
    /// internet cafe or a carrier's shared address is not shut out for what
    /// one of its players sent. Then it is the connection's own account, and
    /// a connection that has not logged in is only ended.
    pub(crate) fn strike_out(&self, shared: &SessionShared, reason: &str, ban_secs: u64) {
        let ip = shared.peer.ip();
        let own = if shared.authenticated.load(Ordering::Relaxed) {
            lock(&shared.username).clone()
        } else {
            None
        };
        let own_key = own.as_deref().map(account_key);
        let others = lock(&self.sessions).values().any(|s| {
            s.id != shared.id
                && s.peer.ip() == ip
                && s.authenticated.load(Ordering::Relaxed)
                && lock(&s.username).as_deref().map(account_key) != own_key
        });
        if !others {
            self.ban(Cidr::host(ip), reason, "auto", Some(ban_secs));
        } else if let Some(account) = own {
            self.ban_account(&account, reason, "auto", Some(ban_secs));
        }
    }

    /// Lifts the ban on exactly `target`. `false` when there is none.
    pub fn unban(&self, target: &Cidr, by: &str) -> bool {
        let lifted = lock(&self.gate).unban(target).is_some();
        if lifted {
            self.bans_dirty.store(true, Ordering::Release);
            self.emit(Event::Unbanned {
                target: target.to_string(),
                by: by.to_string(),
            });
        }
        lifted
    }

    /// The bans that hold now, oldest first.
    pub fn bans(&self) -> Vec<Ban> {
        lock(&self.gate).bans(unix_now())
    }

    /// Housekeeping, called every few seconds by the program: forgets what
    /// has run out and writes the bans to disk when they have changed.
    pub fn housekeeping(&self) {
        let stats = self.stats();
        lock(&self.history).record(unix_now(), &stats);
        lock(&self.troubles).sweep(unix_now());
        self.save_history(false);
        self.save_records(false);
        let expired = lock(&self.gate).sweep(self.now_ms(), unix_now());
        if !expired.is_empty() {
            self.bans_dirty.store(true, Ordering::Release);
        }
        for ban in expired {
            self.emit(Event::BanExpired {
                target: ban.target.to_string(),
            });
        }
        let expired = lock(&self.accounts).sweep(unix_now());
        if !expired.is_empty() {
            self.account_bans_dirty.store(true, Ordering::Release);
        }
        for ban in expired {
            self.emit(Event::AccountBanExpired {
                account: ban.account,
            });
        }
        let expired = lock(&self.chat).sweep(unix_now());
        if !expired.is_empty() {
            self.mutes_dirty.store(true, Ordering::Release);
        }
        for mute in expired {
            self.emit(Event::MuteExpired {
                kind: mute.kind,
                name: mute.name,
            });
        }
        if let Err(e) = self.persist() {
            tracing::error!(error = %e, "the bans could not be written to disk");
        }
    }

    /// Writes the address bans and the account bans to disk, each if it has
    /// changed since its last write.
    pub fn persist(&self) -> io::Result<()> {
        let addresses = match &self.bans_path {
            Some(path) if self.bans_dirty.swap(false, Ordering::AcqRel) => {
                store::save_bans(path, &self.bans()).inspect_err(|_| {
                    // Try again at the next housekeeping.
                    self.bans_dirty.store(true, Ordering::Release);
                })
            }
            _ => Ok(()),
        };
        let accounts = match &self.account_bans_path {
            Some(path) if self.account_bans_dirty.swap(false, Ordering::AcqRel) => {
                store::save_bans(path, &self.account_bans()).inspect_err(|_| {
                    self.account_bans_dirty.store(true, Ordering::Release);
                })
            }
            _ => Ok(()),
        };
        let mutes = match &self.mutes_path {
            Some(path) if self.mutes_dirty.swap(false, Ordering::AcqRel) => {
                store::save_bans(path, &self.mutes()).inspect_err(|_| {
                    self.mutes_dirty.store(true, Ordering::Release);
                })
            }
            _ => Ok(()),
        };
        let audit = match &self.audit_path {
            Some(path) if self.audit_dirty.swap(false, Ordering::AcqRel) => {
                let entries: Vec<AuditEntry> = lock(&self.audit).iter().cloned().collect();
                store::save_value(path, Some(&entries)).inspect_err(|_| {
                    self.audit_dirty.store(true, Ordering::Release);
                })
            }
            _ => Ok(()),
        };
        addresses.and(accounts).and(mutes).and(audit)
    }

    /// The newest `limit` things operators did, oldest first: every ban,
    /// mute and kick placed or lifted by hand, maintenance, reloads and
    /// requests to the game server, each with who did it. Kept apart from
    /// the event list, so a busy day does not push it out, and (with a bans
    /// file) across a restart in `audit.json` beside it.
    pub fn audit(&self, limit: usize) -> Vec<AuditEntry> {
        let audit = lock(&self.audit);
        let skip = audit.len().saturating_sub(limit);
        audit.iter().skip(skip).cloned().collect()
    }

    // --- counters and events ---

    /// The counters now.
    pub fn stats(&self) -> StatsSnapshot {
        let (connections, addresses) = {
            let gate = lock(&self.gate);
            (gate.connections(), gate.addresses())
        };
        let accounts = lock(&self.accounts).online();
        self.stats.snapshot(
            connections,
            addresses,
            accounts,
            self.started.elapsed().as_secs(),
        )
    }

    /// The last `minutes` minutes the filter ran, one sample each, oldest
    /// first: at most a day.
    pub fn history(&self, minutes: usize) -> Vec<Sample> {
        lock(&self.history).recent(minutes)
    }

    /// The last `hours` hours the filter ran, one sample each, oldest first:
    /// at most thirty days. The last is the hour that has not ended.
    pub fn history_hours(&self, hours: usize) -> Vec<Sample> {
        lock(&self.history).hours(hours)
    }

    /// Writes the history to disk when it is due, or `now` whatever is new
    /// (the program does that as it stops). Without a state directory it
    /// does nothing.
    pub fn save_history(&self, now: bool) {
        let Some(path) = &self.history_path else {
            return;
        };
        let Some(saved) = lock(&self.history).take_due(now) else {
            return;
        };
        if let Err(e) = store::save_value(path, Some(&saved)) {
            tracing::warn!(error = %e, "the history could not be written to disk");
            lock(&self.history).not_saved();
        }
    }

    // --- the players' records ---

    /// Remembers players for `days` days (`None`: not at all). Called at
    /// start, and again at a reload. Turned off, what was remembered is
    /// forgotten and its file removed at the next write.
    pub fn set_records(&self, days: Option<u64>) {
        *lock(&self.records_days) = days;
        if days.is_none() && !lock(&self.records).is_empty() {
            lock(&self.records).clear();
        }
        // Forget, or write, at the next housekeeping.
        self.records_dirty.store(true, Ordering::Release);
        *lock(&self.records_saved) = None;
    }

    /// Whether players are remembered, and for how many days.
    pub fn records_days(&self) -> Option<u64> {
        *lock(&self.records_days)
    }

    /// What is remembered about `account`.
    pub fn record(&self, account: &str) -> Option<Record> {
        lock(&self.records).get(account).cloned()
    }

    /// The accounts that share an address or a PC with `account`.
    pub fn alts(&self, account: &str) -> Vec<Alt> {
        lock(&self.records).alts(account)
    }

    /// Accounts remembered whose name, character, address or PC matches
    /// `needle` (see [`Records::search`]), and how many are remembered.
    pub fn search_records(&self, needle: &str, limit: usize) -> (Vec<Hit>, usize) {
        let records = lock(&self.records);
        (records.search(needle, limit), records.len())
    }

    /// Every account remembered that matches (see [`Records::find`]), and
    /// how many are remembered: for a list shown in pages.
    pub fn find_records(&self, needle: &str) -> (Vec<Hit>, usize) {
        let records = lock(&self.records);
        (records.find(needle), records.len())
    }

    /// Writes the records to disk when they have changed and the last write
    /// was a while ago, or `now` (the program does that as it stops), first
    /// forgetting what is older than they keep. Without a state directory
    /// they are only in memory.
    pub fn save_records(&self, now: bool) {
        {
            let mut saved = lock(&self.records_saved);
            if !now && saved.is_some_and(|at| at.elapsed() < RECORDS_EVERY) {
                return;
            }
            *saved = Some(Instant::now());
        }
        let days = *lock(&self.records_days);
        if let Some(days) = days {
            let cutoff = unix_now().saturating_sub(days.saturating_mul(86_400));
            if lock(&self.records).forget_before(cutoff) {
                self.records_dirty.store(true, Ordering::Release);
            }
        }
        let Some(path) = &self.records_path else {
            return;
        };
        if !self.records_dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let result = if days.is_some() {
            let text = serde_json::to_string(&*lock(&self.records)).map_err(io::Error::other);
            text.and_then(|text| store::write_whole(path, &text))
        } else {
            store::save_value::<Records>(path, None)
        };
        if let Err(e) = result {
            tracing::warn!(error = %e, "the players' records could not be written to disk");
            self.records_dirty.store(true, Ordering::Release);
        }
    }

    /// Counts one against an address in the table of the most troublesome.
    pub(crate) fn trouble(&self, ip: IpAddr, what: Trouble) {
        lock(&self.troubles).count(ip, what, unix_now());
    }

    /// The `limit` addresses with the most turned-away connections, refused
    /// frames, timeouts and refused logins in the last day, the worst first.
    /// Counted since the filter started.
    pub fn troubled(&self, limit: usize) -> Vec<Troubled> {
        lock(&self.troubles).worst(limit)
    }

    /// Every opcode seen, the busiest first.
    pub fn opcodes(&self) -> Vec<OpcodeCount> {
        self.stats.opcodes()
    }

    /// Records an event: numbered, kept for the list, sent to the streams
    /// and written to the log.
    pub fn emit(&self, event: Event) {
        let stamped = {
            let mut log = lock(&self.events);
            if matches!(event, Event::Rejected { .. }) {
                let now = self.now_ms();
                let bucket = log
                    .reject_budget
                    .get_or_insert_with(|| TokenBucket::new(&REJECT_EVENTS, now));
                if !bucket.try_take(&REJECT_EVENTS, now, 1.0) {
                    return;
                }
            }
            let stamped = Stamped {
                seq: log.next_seq,
                unix: unix_now(),
                event,
            };
            log.next_seq += 1;
            if log.ring.len() == EVENT_RING {
                log.ring.pop_front();
            }
            log.ring.push_back(stamped.clone());
            stamped
        };
        if let Some(by) = stamped.event.operator() {
            if let Ok(event) = serde_json::to_value(&stamped.event) {
                let mut audit = lock(&self.audit);
                if audit.len() == AUDIT_RING {
                    audit.pop_front();
                }
                audit.push_back(AuditEntry {
                    unix: stamped.unix,
                    by: by.to_string(),
                    event,
                });
                self.audit_dirty.store(true, Ordering::Release);
            }
        }
        match &stamped.event {
            Event::Banned { .. }
            | Event::Unbanned { .. }
            | Event::BanExpired { .. }
            | Event::AccountBanned { .. }
            | Event::AccountUnbanned { .. }
            | Event::AccountBanExpired { .. }
            | Event::LoginRefused { .. }
            | Event::Maintenance { .. }
            | Event::Muted { .. }
            | Event::Unmuted { .. }
            | Event::Kicked { .. }
            | Event::ServerControl { .. }
            | Event::ConfigEdited { .. }
            | Event::ReleasesChanged { .. }
            | Event::Reloaded { .. } => tracing::info!(event = ?stamped.event, "event"),
            _ => tracing::debug!(event = ?stamped.event, "event"),
        }
        // No stream is listening: nothing to do.
        let _ = self.event_tx.send(stamped);
    }

    /// The events numbered above `after`, oldest first, at most `limit`.
    /// Events older than the list keeps are gone.
    pub fn events_after(&self, after: u64, limit: usize) -> Vec<Stamped> {
        let log = lock(&self.events);
        log.ring
            .iter()
            .filter(|e| e.seq > after)
            .take(limit)
            .cloned()
            .collect()
    }

    /// The newest `limit` events, oldest first.
    pub fn recent_events(&self, limit: usize) -> Vec<Stamped> {
        let log = lock(&self.events);
        let skip = log.ring.len().saturating_sub(limit);
        log.ring.iter().skip(skip).cloned().collect()
    }

    /// A live stream of events from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<Stamped> {
        self.event_tx.subscribe()
    }
}

#[cfg(test)]
mod registration_tests {
    use super::*;
    #[test]
    fn place_requires_one_authenticated_matching_character() {
        let hub = Hub::new(Policy::default(), GateConfig::default(), None).unwrap();
        let peer = "192.0.2.4:5000".parse().unwrap();
        let first = hub.admit("game", peer).unwrap();
        hub.entered_world(&first, "Aria");
        assert_eq!(hub.player_place("a", "Aria"), None);
        hub.logged_in(&first, Some("a".into()), Some("device".into()));
        assert_eq!(hub.player_place("a", "Aria").as_deref(), Some("device"));
        assert_eq!(hub.player_place("b", "Aria"), None);
        assert_eq!(hub.player_place("a", "Bob"), None);
        let second = hub.admit("game", peer).unwrap();
        hub.logged_in(&second, Some("a".into()), None);
        hub.entered_world(&second, "Aria");
        assert_eq!(hub.player_place("a", "Aria"), None);
        hub.release(&first, "test");
        assert_eq!(hub.player_place("a", "Aria").as_deref(), Some("192.0.2.4"));
    }
}
