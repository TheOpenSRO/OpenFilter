//! Counters. Every one is an atomic, so the path a frame takes never waits
//! on a lock to be counted.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use openfilter_core::gate::Reject;
use openfilter_core::guard::Reason;
use serde::Serialize;

const OPCODES: usize = 1 << 16;

fn zeroed(n: usize) -> Box<[AtomicU64]> {
    (0..n).map(|_| AtomicU64::new(0)).collect()
}

/// The filter's counters since it started.
pub(crate) struct Stats {
    pub accepted: AtomicU64,
    pub closed: AtomicU64,
    pub rejected: [AtomicU64; Reject::ALL.len()],
    pub violations: [AtomicU64; Reason::ALL.len()],
    pub client_frames: AtomicU64,
    pub client_bytes: AtomicU64,
    pub server_frames: AtomicU64,
    pub server_bytes: AtomicU64,
    pub forwarded_frames: AtomicU64,
    pub refused_frames: AtomicU64,
    pub answered: AtomicU64,
    pub logins: AtomicU64,
    pub login_failures: AtomicU64,
    pub login_refusals: AtomicU64,
    pub upstream_failures: AtomicU64,
    pub chat_lines: AtomicU64,
    pub chat_refused: AtomicU64,
    pub gm_commands: AtomicU64,
    pub gm_refused: AtomicU64,
    from_client: Box<[AtomicU64]>,
    from_server: Box<[AtomicU64]>,
    refused: Box<[AtomicU64]>,
}

fn add(counter: &AtomicU64, n: u64) {
    counter.fetch_add(n, Ordering::Relaxed);
}

fn get(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::Relaxed)
}

impl Stats {
    pub fn new() -> Self {
        Stats {
            accepted: AtomicU64::new(0),
            closed: AtomicU64::new(0),
            rejected: std::array::from_fn(|_| AtomicU64::new(0)),
            violations: std::array::from_fn(|_| AtomicU64::new(0)),
            client_frames: AtomicU64::new(0),
            client_bytes: AtomicU64::new(0),
            server_frames: AtomicU64::new(0),
            server_bytes: AtomicU64::new(0),
            forwarded_frames: AtomicU64::new(0),
            refused_frames: AtomicU64::new(0),
            answered: AtomicU64::new(0),
            logins: AtomicU64::new(0),
            login_failures: AtomicU64::new(0),
            login_refusals: AtomicU64::new(0),
            upstream_failures: AtomicU64::new(0),
            chat_lines: AtomicU64::new(0),
            chat_refused: AtomicU64::new(0),
            gm_commands: AtomicU64::new(0),
            gm_refused: AtomicU64::new(0),
            from_client: zeroed(OPCODES),
            from_server: zeroed(OPCODES),
            refused: zeroed(OPCODES),
        }
    }

    pub fn rejected(&self, why: Reject) {
        if let Some(i) = Reject::ALL.iter().position(|r| *r == why) {
            add(&self.rejected[i], 1);
        }
    }

    /// A refused client frame.
    pub fn violation(&self, why: Reason, opcode: u16) {
        if let Some(i) = Reason::ALL.iter().position(|r| *r == why) {
            add(&self.violations[i], 1);
        }
        add(&self.refused_frames, 1);
        add(&self.refused[usize::from(opcode)], 1);
    }

    /// A timeout: counted by reason, but no frame was refused.
    pub fn timeout(&self, why: Reason) {
        if let Some(i) = Reason::ALL.iter().position(|r| *r == why) {
            add(&self.violations[i], 1);
        }
    }

    pub fn client_frame(&self, opcode: u16, wire_len: usize) {
        add(&self.client_frames, 1);
        add(&self.client_bytes, wire_len as u64);
        add(&self.from_client[usize::from(opcode)], 1);
    }

    pub fn server_frame(&self, opcode: u16, wire_len: usize) {
        add(&self.server_frames, 1);
        add(&self.server_bytes, wire_len as u64);
        add(&self.from_server[usize::from(opcode)], 1);
    }

    pub fn snapshot(
        &self,
        connections: u32,
        addresses: usize,
        accounts: usize,
        uptime_secs: u64,
    ) -> StatsSnapshot {
        StatsSnapshot {
            uptime_secs,
            connections,
            addresses,
            accounts,
            accepted: get(&self.accepted),
            closed: get(&self.closed),
            rejected: Reject::ALL
                .iter()
                .enumerate()
                .map(|(i, r)| (r.as_str(), get(&self.rejected[i])))
                .collect(),
            violations: Reason::ALL
                .iter()
                .enumerate()
                .map(|(i, r)| (r.as_str(), get(&self.violations[i])))
                .collect(),
            client_frames: get(&self.client_frames),
            client_bytes: get(&self.client_bytes),
            server_frames: get(&self.server_frames),
            server_bytes: get(&self.server_bytes),
            forwarded_frames: get(&self.forwarded_frames),
            refused_frames: get(&self.refused_frames),
            answered: get(&self.answered),
            logins: get(&self.logins),
            login_failures: get(&self.login_failures),
            login_refusals: get(&self.login_refusals),
            upstream_failures: get(&self.upstream_failures),
            chat_lines: get(&self.chat_lines),
            chat_refused: get(&self.chat_refused),
            gm_commands: get(&self.gm_commands),
            gm_refused: get(&self.gm_refused),
        }
    }

    /// Every opcode that has been seen, the busiest first.
    pub fn opcodes(&self) -> Vec<OpcodeCount> {
        let mut out = Vec::new();
        for opcode in 0..OPCODES {
            let from_client = get(&self.from_client[opcode]);
            let from_server = get(&self.from_server[opcode]);
            let refused = get(&self.refused[opcode]);
            if from_client | from_server | refused != 0 {
                out.push(OpcodeCount {
                    opcode: opcode as u16,
                    hex: format!("0x{opcode:04X}"),
                    from_client,
                    from_server,
                    refused,
                });
            }
        }
        out.sort_by(|a, b| {
            (b.from_client + b.from_server)
                .cmp(&(a.from_client + a.from_server))
                .then(a.opcode.cmp(&b.opcode))
        });
        out
    }
}

/// The counters at one moment.
#[derive(Clone, Debug, Serialize)]
pub struct StatsSnapshot {
    /// Seconds since the filter started.
    pub uptime_secs: u64,
    /// Connections open now.
    pub connections: u32,
    /// Addresses with a connection open now.
    pub addresses: usize,
    /// Accounts logged in now.
    pub accounts: usize,
    /// Connections let in.
    pub accepted: u64,
    /// Connections that have ended.
    pub closed: u64,
    /// Connections not let in, by reason.
    pub rejected: BTreeMap<&'static str, u64>,
    /// Refused frames and timeouts, by reason.
    pub violations: BTreeMap<&'static str, u64>,
    /// Frames read from clients.
    pub client_frames: u64,
    /// Bytes of those frames.
    pub client_bytes: u64,
    /// Frames read from the server.
    pub server_frames: u64,
    /// Bytes of those frames.
    pub server_bytes: u64,
    /// Client frames sent on to the server.
    pub forwarded_frames: u64,
    /// Client frames refused.
    pub refused_frames: u64,
    /// Questions the filter answered itself.
    pub answered: u64,
    /// Logins the server accepted.
    pub logins: u64,
    /// Logins the server refused for a wrong name or password.
    pub login_failures: u64,
    /// Logins the filter refused and did not send on.
    pub login_refusals: u64,
    /// Connections that could not reach the server.
    pub upstream_failures: u64,
    /// Chat lines clients sent.
    pub chat_lines: u64,
    /// Chat lines the chat rules dropped.
    pub chat_refused: u64,
    /// GM console lines clients sent (the empty line a client sends on
    /// entering the world is not one).
    pub gm_commands: u64,
    /// GM console lines the GM rules dropped.
    pub gm_refused: u64,
}

/// One opcode's counters.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct OpcodeCount {
    /// The opcode.
    pub opcode: u16,
    /// The opcode as it is usually written, e.g. `0x7021`.
    pub hex: String,
    /// Frames of it read from clients.
    pub from_client: u64,
    /// Frames of it read from the server.
    pub from_server: u64,
    /// Client frames of it refused.
    pub refused: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_by_opcode_and_reason() {
        let s = Stats::new();
        s.client_frame(0x7021, 10);
        s.client_frame(0x7021, 10);
        s.client_frame(0x0001, 30);
        s.server_frame(0xB021, 8);
        s.violation(Reason::OpcodeRate, 0x7021);
        s.timeout(Reason::IdleTimeout);
        s.rejected(Reject::Banned);

        let snap = s.snapshot(3, 2, 1, 60);
        assert_eq!(snap.accounts, 1);
        assert_eq!(snap.client_frames, 3);
        assert_eq!(snap.client_bytes, 50);
        assert_eq!(snap.server_frames, 1);
        assert_eq!(snap.refused_frames, 1);
        assert_eq!(snap.violations["opcode_rate"], 1);
        assert_eq!(snap.violations["idle_timeout"], 1);
        assert_eq!(snap.violations["opcode_blocked"], 0);
        assert_eq!(snap.rejected["banned"], 1);
        assert_eq!(snap.rejected["full"], 0);

        let ops = s.opcodes();
        assert_eq!(ops.len(), 3);
        assert_eq!(ops[0].opcode, 0x7021);
        assert_eq!(ops[0].hex, "0x7021");
        assert_eq!(ops[0].from_client, 2);
        assert_eq!(ops[0].refused, 1);
        // Equal totals: the lower opcode first.
        assert_eq!(ops[1].opcode, 0x0001);
        assert_eq!(ops[2].opcode, 0xB021);
    }
}
