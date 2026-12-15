//! What every connection shares, and what an API reads and changes.

use std::collections::{HashMap, VecDeque};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use openfilter_core::bucket::{Rate, TokenBucket};
use openfilter_core::event::Event;
use openfilter_core::gate::{Ban, GateConfig, Gatekeeper, Reject};
use openfilter_core::inspect::{Inspector, InspectorFactory};
use openfilter_core::net::{any_contains, canonical, Cidr};
use openfilter_core::policy::Policy;
use serde::Serialize;
use tokio::sync::{broadcast, Notify};

use crate::stats::{OpcodeCount, Stats, StatsSnapshot};
use crate::store;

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
    events: Mutex<EventLog>,
    event_tx: broadcast::Sender<Stamped>,
    inspectors: RwLock<Vec<Arc<dyn InspectorFactory>>>,
    bans_path: Option<PathBuf>,
    bans_dirty: AtomicBool,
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
    /// change is written back to it. A file that exists and cannot be read
    /// is an error: the filter does not start without the bans it had.
    pub fn new(
        policy: Policy,
        gate: GateConfig,
        bans_path: Option<PathBuf>,
    ) -> io::Result<Arc<Hub>> {
        let mut gatekeeper = Gatekeeper::new(gate);
        if let Some(path) = &bans_path {
            let now = unix_now();
            for ban in store::load_bans(path)? {
                if !ban.expired(now) {
                    gatekeeper.ban(ban);
                }
            }
        }
        let (event_tx, _) = broadcast::channel(EVENT_CHANNEL);
        Ok(Arc::new(Hub {
            started: Instant::now(),
            policy: RwLock::new(Arc::new(policy)),
            policy_generation: AtomicU64::new(0),
            gate: Mutex::new(gatekeeper),
            sessions: Mutex::new(HashMap::new()),
            next_session: AtomicU64::new(1),
            stats: Stats::new(),
            events: Mutex::new(EventLog {
                next_seq: 1,
                ring: VecDeque::with_capacity(EVENT_RING),
                reject_budget: None,
            }),
            event_tx,
            inspectors: RwLock::new(Vec::new()),
            bans_path,
            bans_dirty: AtomicBool::new(false),
        }))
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
        let expired = lock(&self.gate).sweep(self.now_ms(), unix_now());
        if !expired.is_empty() {
            self.bans_dirty.store(true, Ordering::Release);
        }
        for ban in expired {
            self.emit(Event::BanExpired {
                target: ban.target.to_string(),
            });
        }
        if let Err(e) = self.persist() {
            tracing::error!(error = %e, "the bans could not be written to disk");
        }
    }

    /// Writes the bans to disk if they have changed since the last write.
    pub fn persist(&self) -> io::Result<()> {
        let Some(path) = &self.bans_path else {
            return Ok(());
        };
        if !self.bans_dirty.swap(false, Ordering::AcqRel) {
            return Ok(());
        }
        let bans = self.bans();
        store::save_bans(path, &bans).inspect_err(|_| {
            // Try again at the next housekeeping.
            self.bans_dirty.store(true, Ordering::Release);
        })
    }

    // --- counters and events ---

    /// The counters now.
    pub fn stats(&self) -> StatsSnapshot {
        let (connections, addresses) = {
            let gate = lock(&self.gate);
            (gate.connections(), gate.addresses())
        };
        self.stats
            .snapshot(connections, addresses, self.started.elapsed().as_secs())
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
        match &stamped.event {
            Event::Banned { .. }
            | Event::Unbanned { .. }
            | Event::BanExpired { .. }
            | Event::Kicked { .. }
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
