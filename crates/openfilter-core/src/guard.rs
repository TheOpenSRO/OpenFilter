//! The per-session guard: what happens to each frame of one connection.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;
use std::sync::Arc;

use openfilter_wire::Frame;
use serde::Serialize;

use crate::bucket::TokenBucket;
use crate::inspect::{Decision, Inspector, SessionView};
use crate::opensro::{
    bot_answer, bot_hello, device_tag, entered_world, entering_character, gateway_login_ack_ok,
    gateway_login_ack_wrong_password, gateway_login_username, login_result_ok,
    login_result_wrong_password, login_username, BotHello, BotKind, BotVerdict, OP_CLIENT_PACKS,
    OP_CLIENT_PACKS_REQUEST, OP_FRONT_END_THEME, OP_FRONT_END_THEME_REQUEST, OP_GATEWAY_LOGIN,
    OP_GATEWAY_LOGIN_ACK, OP_LOGIN, OP_LOGIN_RESULT,
};
use crate::policy::{Action, Penalty, Policy};

/// The most bot hellos one connection has waiting for the server's answer.
/// A client waits for each answer, so one is usual; a hello past this many
/// is sent on but not followed, and the filter's idea of that connection's
/// bot state can then differ from the server's, which is the one that
/// counts. Not measured: a starting point.
pub const MAX_PENDING_BOT_HELLOS: usize = 32;

/// A bot hello the server has answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BotAnswered {
    /// The kind the client declared.
    pub kind: BotKind,
    /// Whether it said a bot plays (`true`) or no longer does.
    pub on: bool,
    /// What the server answered.
    pub verdict: BotVerdict,
}
/// Why a frame was refused or a connection ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    /// The payload is larger than the policy's `max_payload`.
    PayloadTooLarge,
    /// The connection sent frames faster than the session frame limit.
    SessionFrameRate,
    /// The connection sent bytes faster than the session byte limit.
    SessionByteRate,
    /// The opcode's rule, or the rule for unlisted opcodes, blocks it.
    OpcodeBlocked,
    /// The opcode was sent faster than its rule allows.
    OpcodeRate,
    /// The payload is outside the size its opcode's rule allows.
    OpcodeSize,
    /// An opcode that may not be sent before login.
    PreAuthOpcode,
    /// More frames before login than allowed.
    PreAuthFrames,
    /// No accepted login within the time allowed.
    PreAuthTimeout,
    /// Nothing was sent for the idle time allowed.
    IdleTimeout,
    /// A login payload that is not the shape the server reads.
    MalformedLogin,
    /// An added rule ([`Inspector`]) refused the frame.
    Inspector,
}

impl Reason {
    /// The reason's name as events and counters spell it.
    pub fn as_str(&self) -> &'static str {
        match self {
            Reason::PayloadTooLarge => "payload_too_large",
            Reason::SessionFrameRate => "session_frame_rate",
            Reason::SessionByteRate => "session_byte_rate",
            Reason::OpcodeBlocked => "opcode_blocked",
            Reason::OpcodeRate => "opcode_rate",
            Reason::OpcodeSize => "opcode_size",
            Reason::PreAuthOpcode => "pre_auth_opcode",
            Reason::PreAuthFrames => "pre_auth_frames",
            Reason::PreAuthTimeout => "pre_auth_timeout",
            Reason::IdleTimeout => "idle_timeout",
            Reason::MalformedLogin => "malformed_login",
            Reason::Inspector => "inspector",
        }
    }

    /// Every reason, for counters.
    pub const ALL: [Reason; 12] = [
        Reason::PayloadTooLarge,
        Reason::SessionFrameRate,
        Reason::SessionByteRate,
        Reason::OpcodeBlocked,
        Reason::OpcodeRate,
        Reason::OpcodeSize,
        Reason::PreAuthOpcode,
        Reason::PreAuthFrames,
        Reason::PreAuthTimeout,
        Reason::IdleTimeout,
        Reason::MalformedLogin,
        Reason::Inspector,
    ];
}

/// One refused frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Violation {
    /// Why.
    pub reason: Reason,
    /// The frame's opcode.
    pub opcode: u16,
    /// The inspector that refused it, for [`Reason::Inspector`].
    pub inspector: Option<&'static str>,
    /// This violation took the connection to its strike limit: it is ended
    /// whatever the rule's own penalty was.
    pub struck_out: bool,
    /// How long the address is to be banned, in seconds (0: not banned). Set
    /// only when `struck_out`.
    pub ban_secs: u64,
}

/// What the proxy does with a client frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Send the frame on to the server, as it arrived.
    Forward,
    /// Discard the frame and say nothing: a repeat of a question the filter
    /// has already answered on this connection, which the server ignores too.
    Ignore,
    /// Discard the frame; the connection stays open.
    Drop(Violation),
    /// Discard the frame and end the connection.
    Disconnect(Violation),
    /// The filter answers this frame itself: send `frame` to the client and
    /// forward nothing. With `close`, end the connection once it is written.
    Reply {
        /// The answer.
        frame: Frame,
        /// End the connection after the answer.
        close: bool,
    },
}

/// A login the server refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefusedLogin {
    /// The account name that was tried, when the login payload could be
    /// read.
    pub username: Option<String>,
    /// The server refused it for a wrong name or password, as opposed to a
    /// full server, a blocked account or one already connected.
    pub wrong_password: bool,
}

/// One connection's guard.
pub struct SessionGuard {
    id: u64,
    ip: IpAddr,
    policy: Arc<Policy>,
    frames: Option<TokenBucket>,
    bytes: Option<TokenBucket>,
    per_opcode: HashMap<u16, TokenBucket>,
    /// (when, weight) of each strike still inside the window.
    strikes: VecDeque<(u64, u32)>,
    authenticated: bool,
    username: Option<String>,
    /// The user name of the last login sent, until the server answers it.
    pending_username: Option<String>,
    /// The last login the server refused, until the proxy takes it.
    refused_login: Option<RefusedLogin>,
    /// The tag of the device id the client sent before its login.
    device: Option<String>,
    /// The kind of bot the server has accepted on this connection.
    bot: Option<BotKind>,
    /// The bot hellos sent on and not answered yet, oldest first.
    bot_hellos: VecDeque<BotHello>,
    /// The last answered bot hello, until the proxy takes it.
    bot_answered: Option<BotAnswered>,
    /// The character in the world on this connection.
    character: Option<String>,
    /// The character of the last enter-world request, until it is answered.
    pending_character: Option<String>,
    /// Set when a character has just entered, until the proxy takes it.
    entered: bool,
    pre_auth_frames: u32,
    theme_answered: bool,
    packs_answered: bool,
    opened_ms: u64,
    last_client_ms: u64,
    inspectors: Vec<Box<dyn Inspector>>,
}

impl SessionGuard {
    /// The guard for a connection that opened at `now_ms`.
    pub fn new(
        id: u64,
        ip: IpAddr,
        policy: Arc<Policy>,
        inspectors: Vec<Box<dyn Inspector>>,
        now_ms: u64,
    ) -> Self {
        SessionGuard {
            id,
            ip,
            policy,
            frames: None,
            bytes: None,
            per_opcode: HashMap::new(),
            strikes: VecDeque::new(),
            authenticated: false,
            username: None,
            pending_username: None,
            refused_login: None,
            device: None,
            bot: None,
            bot_hellos: VecDeque::new(),
            bot_answered: None,
            character: None,
            pending_character: None,
            entered: false,
            pre_auth_frames: 0,
            theme_answered: false,
            packs_answered: false,
            opened_ms: now_ms,
            last_client_ms: now_ms,
            inspectors,
        }
    }

    /// Replaces the policy (a reload). Limits apply from the next frame;
    /// what the connection has already spent is kept.
    pub fn set_policy(&mut self, policy: Arc<Policy>) {
        self.per_opcode
            .retain(|op, _| policy.rule(*op).is_some_and(|r| r.rate.is_some()));
        if policy.session_frames.is_none() {
            self.frames = None;
        }
        if policy.session_bytes.is_none() {
            self.bytes = None;
        }
        self.policy = policy;
    }

    /// The policy in force.
    pub fn policy(&self) -> &Arc<Policy> {
        &self.policy
    }

    /// Whether the server has accepted a login on this connection.
    pub fn authenticated(&self) -> bool {
        self.authenticated
    }

    /// The account's user name, once its login has been accepted.
    pub fn username(&self) -> Option<&str> {
        self.username.as_deref()
    }

    /// The account name of the login this connection has sent and the
    /// server has not answered yet. Right after
    /// [`SessionGuard::on_client_frame`] returns [`Verdict::Forward`] for a
    /// login frame, this is that login's name: the proxy asks the account
    /// rules about it before sending the frame on.
    pub fn login_attempt(&self) -> Option<&str> {
        self.pending_username.as_deref()
    }

    /// Forgets the login in flight: the proxy refused it and did not send it
    /// on, so no answer to it will come.
    pub fn forget_login(&mut self) {
        self.pending_username = None;
    }

    /// The tag of the device id the client sent before its login (see
    /// [`crate::opensro::device_tag`]); `None` for a client that sent none
    /// the server would read.
    pub fn device(&self) -> Option<&str> {
        self.device.as_deref()
    }

    /// The kind of bot the server has accepted on this connection, as far
    /// as the hellos and answers that passed say; `None` for a connection
    /// that declared none, turned it off, or was refused.
    pub fn bot(&self) -> Option<BotKind> {
        self.bot
    }

    /// The bot hello the server has just answered, once: the proxy takes it
    /// after [`SessionGuard::on_server_frame`].
    pub fn take_bot_answered(&mut self) -> Option<BotAnswered> {
        self.bot_answered.take()
    }
    /// The character in the world on this connection: the name of the last
    /// enter-world request the server accepted.
    pub fn character(&self) -> Option<&str> {
        self.character.as_deref()
    }

    /// The character that has just entered the world, once: the proxy takes
    /// it after [`SessionGuard::on_server_frame`].
    pub fn take_entered(&mut self) -> Option<&str> {
        if std::mem::take(&mut self.entered) {
            self.character.as_deref()
        } else {
            None
        }
    }

    /// The login the server last refused, once: the proxy takes it after
    /// [`SessionGuard::on_server_frame`] to count wrong passwords.
    pub fn take_refused_login(&mut self) -> Option<RefusedLogin> {
        self.refused_login.take()
    }

    /// The strikes that still count at `now_ms`.
    pub fn strikes(&mut self, now_ms: u64) -> u32 {
        self.prune_strikes(now_ms);
        self.strikes.iter().map(|&(_, w)| w).sum()
    }

    fn prune_strikes(&mut self, now_ms: u64) {
        let Some(policy) = self.policy.strikes else {
            self.strikes.clear();
            return;
        };
        while let Some(&(at, _)) = self.strikes.front() {
            if now_ms.saturating_sub(at) >= policy.window_ms {
                self.strikes.pop_front();
            } else {
                break;
            }
        }
    }

    /// Records a violation and turns it into the verdict: the rule's own
    /// penalty, or the end of the connection when it reaches the strike limit.
    fn punish(
        &mut self,
        reason: Reason,
        opcode: u16,
        penalty: Penalty,
        weight: u32,
        inspector: Option<&'static str>,
        now_ms: u64,
    ) -> Verdict {
        let mut violation = Violation {
            reason,
            opcode,
            inspector,
            struck_out: false,
            ban_secs: 0,
        };
        if let Some(strikes) = self.policy.strikes {
            if weight > 0 {
                self.prune_strikes(now_ms);
                self.strikes.push_back((now_ms, weight));
                let total: u64 = self.strikes.iter().map(|&(_, w)| u64::from(w)).sum();
                if total >= u64::from(strikes.limit) {
                    violation.struck_out = true;
                    violation.ban_secs = strikes.ban_secs;
                    return Verdict::Disconnect(violation);
                }
            }
        }
        match penalty {
            Penalty::Drop => Verdict::Drop(violation),
            Penalty::Disconnect => Verdict::Disconnect(violation),
        }
    }

    /// Decides one frame from the client.
    pub fn on_client_frame(&mut self, frame: &Frame, now_ms: u64) -> Verdict {
        let policy = Arc::clone(&self.policy);
        let opcode = frame.opcode();
        let payload_len = frame.payload().len();
        self.last_client_ms = now_ms;

        // 1. The connection's own budget, whatever the frame is.
        if let Some(rate) = &policy.session_frames {
            let bucket = self
                .frames
                .get_or_insert_with(|| TokenBucket::new(rate, now_ms));
            if !bucket.try_take(rate, now_ms, 1.0) {
                return self.punish(
                    Reason::SessionFrameRate,
                    opcode,
                    policy.on_session_rate,
                    1,
                    None,
                    now_ms,
                );
            }
        }
        if let Some(rate) = &policy.session_bytes {
            let bucket = self
                .bytes
                .get_or_insert_with(|| TokenBucket::new(rate, now_ms));
            if !bucket.try_take(rate, now_ms, frame.wire_len() as f64) {
                return self.punish(
                    Reason::SessionByteRate,
                    opcode,
                    policy.on_session_rate,
                    1,
                    None,
                    now_ms,
                );
            }
        }

        // 2. The largest frame the operator accepts at all.
        if payload_len > policy.max_payload {
            return self.punish(
                Reason::PayloadTooLarge,
                opcode,
                Penalty::Disconnect,
                1,
                None,
                now_ms,
            );
        }

        // 3. Before login: only what a client that has not logged in sends.
        if !self.authenticated {
            self.pre_auth_frames = self.pre_auth_frames.saturating_add(1);
            if let Some(max) = policy.pre_auth_max_frames {
                if self.pre_auth_frames > max {
                    return self.punish(
                        Reason::PreAuthFrames,
                        opcode,
                        Penalty::Disconnect,
                        1,
                        None,
                        now_ms,
                    );
                }
            }
            if let Some(allowed) = &policy.pre_auth_opcodes {
                if !allowed.contains(&opcode) {
                    return self.punish(
                        Reason::PreAuthOpcode,
                        opcode,
                        Penalty::Disconnect,
                        1,
                        None,
                        now_ms,
                    );
                }
            }
        }

        // 4. The opcode's rule.
        match policy.rule(opcode) {
            Some(rule) => {
                match rule.action {
                    Action::Forward => {}
                    Action::Drop => {
                        return self.punish(
                            Reason::OpcodeBlocked,
                            opcode,
                            Penalty::Drop,
                            rule.strikes,
                            None,
                            now_ms,
                        )
                    }
                    Action::Disconnect => {
                        return self.punish(
                            Reason::OpcodeBlocked,
                            opcode,
                            Penalty::Disconnect,
                            rule.strikes,
                            None,
                            now_ms,
                        )
                    }
                }
                if payload_len < rule.min_payload || payload_len > rule.max_payload {
                    return self.punish(
                        Reason::OpcodeSize,
                        opcode,
                        rule.on_size,
                        rule.strikes,
                        None,
                        now_ms,
                    );
                }
                if let Some(rate) = &rule.rate {
                    let bucket = self
                        .per_opcode
                        .entry(opcode)
                        .or_insert_with(|| TokenBucket::new(rate, now_ms));
                    if !bucket.try_take(rate, now_ms, 1.0) {
                        return self.punish(
                            Reason::OpcodeRate,
                            opcode,
                            rule.on_rate,
                            rule.strikes,
                            None,
                            now_ms,
                        );
                    }
                }
            }
            None => match policy.unlisted {
                Action::Forward => {}
                Action::Drop => {
                    return self.punish(
                        Reason::OpcodeBlocked,
                        opcode,
                        Penalty::Drop,
                        1,
                        None,
                        now_ms,
                    )
                }
                Action::Disconnect => {
                    return self.punish(
                        Reason::OpcodeBlocked,
                        opcode,
                        Penalty::Disconnect,
                        1,
                        None,
                        now_ms,
                    )
                }
            },
        }

        // 5. The questions the filter answers itself. As OpenSRO's server
        // does: one answer a connection, nothing for a repeat, and a
        // connection that has not logged in is ended after its answer.
        if opcode == OP_FRONT_END_THEME_REQUEST {
            if let Some(payload) = &policy.edge_theme {
                if self.theme_answered {
                    return Verdict::Ignore;
                }
                self.theme_answered = true;
                return self.reply(OP_FRONT_END_THEME, payload);
            }
        }
        if opcode == OP_CLIENT_PACKS_REQUEST {
            if let Some(payload) = &policy.edge_packs {
                if self.packs_answered {
                    return Verdict::Ignore;
                }
                self.packs_answered = true;
                return self.reply(OP_CLIENT_PACKS, payload);
            }
        }

        // 6. A login: remember who is asking. Never the password.
        if opcode == OP_LOGIN || opcode == OP_GATEWAY_LOGIN {
            let name = if opcode == OP_LOGIN {
                login_username(frame.payload())
            } else {
                gateway_login_username(frame.payload())
            };
            match name {
                Some(name) => self.pending_username = Some(name),
                None => {
                    self.pending_username = None;
                    if policy.strict_login {
                        return self.punish(
                            Reason::MalformedLogin,
                            opcode,
                            Penalty::Disconnect,
                            1,
                            None,
                            now_ms,
                        );
                    }
                }
            }
        }

        // The device a client names before its login. As the server does:
        // the last readable one counts, one that cannot be read changes
        // nothing, and one after the login is ignored.
        if !self.authenticated {
            if let Some(tag) = device_tag(opcode, frame.payload()) {
                self.device = Some(tag);
            }
        }

        // A character asking to enter the world: remember which.
        if self.authenticated {
            if let Some(name) = entering_character(opcode, frame.payload()) {
                self.pending_character = Some(name);
            }
        }

        // 7. The added rules.
        if !self.inspectors.is_empty() {
            let mut inspectors = std::mem::take(&mut self.inspectors);
            let view = SessionView {
                id: self.id,
                ip: self.ip,
                authenticated: self.authenticated,
                username: self.username.as_deref(),
            };
            let mut refused = None;
            for inspector in &mut inspectors {
                match inspector.on_client_frame(&view, frame, now_ms) {
                    Decision::Forward => {}
                    Decision::Drop => {
                        refused = Some((inspector.name(), Penalty::Drop));
                        break;
                    }
                    Decision::Disconnect => {
                        refused = Some((inspector.name(), Penalty::Disconnect));
                        break;
                    }
                }
            }
            self.inspectors = inspectors;
            if let Some((name, penalty)) = refused {
                return self.punish(Reason::Inspector, opcode, penalty, 1, Some(name), now_ms);
            }
        }

        // A bot hello going on to the server: remember it until its answer
        // comes. The server answers every hello it can read, in order, so
        // only those are remembered.
        if let Some(hello) = bot_hello(opcode, frame.payload()) {
            if self.bot_hellos.len() < MAX_PENDING_BOT_HELLOS {
                self.bot_hellos.push_back(hello);
            }
        }

        Verdict::Forward
    }

    fn reply(&self, opcode: u16, payload: &[u8]) -> Verdict {
        match Frame::new(opcode, payload) {
            Ok(frame) => Verdict::Reply {
                frame,
                close: !self.authenticated,
            },
            // Policy::validate keeps an answer within one frame; a policy
            // built by hand that does not is answered by the server instead.
            Err(_) => Verdict::Forward,
        }
    }

    /// Observes one frame from the server. Returns `true` when this frame is
    /// the server accepting the connection's login.
    pub fn on_server_frame(&mut self, frame: &Frame, now_ms: u64) -> bool {
        let mut logged_in = false;
        let result = match frame.opcode() {
            OP_LOGIN_RESULT => Some(login_result_ok(frame.payload())),
            OP_GATEWAY_LOGIN_ACK => Some(gateway_login_ack_ok(frame.payload())),
            _ => None,
        };
        if let Some(result) = result {
            match result {
                Some(true) if !self.authenticated => {
                    self.authenticated = true;
                    self.username = self.pending_username.take();
                    logged_in = true;
                }
                // A refused login: the name that was tried is handed to the
                // proxy once and forgotten.
                Some(false) => {
                    let wrong_password = if frame.opcode() == OP_LOGIN_RESULT {
                        login_result_wrong_password(frame.payload())
                    } else {
                        gateway_login_ack_wrong_password(frame.payload())
                    };
                    self.refused_login = Some(RefusedLogin {
                        username: self.pending_username.take(),
                        wrong_password,
                    });
                }
                _ => {}
            }
        }
        // The server's answer to the oldest bot hello still waiting. As on
        // the server: accepted records the hello's state, a refusal leaves
        // the connection no bot.
        if let Some(verdict) = bot_answer(frame.opcode(), frame.payload()) {
            if let Some(hello) = self.bot_hellos.pop_front() {
                self.bot = match verdict {
                    BotVerdict::Accepted if hello.on => Some(hello.kind),
                    _ => None,
                };
                self.bot_answered = Some(BotAnswered {
                    kind: hello.kind,
                    on: hello.on,
                    verdict,
                });
            }
        }
        match entered_world(frame.opcode(), frame.payload()) {
            Some(true) => {
                if let Some(name) = self.pending_character.take() {
                    self.character = Some(name);
                    self.entered = true;
                }
            }
            Some(false) => self.pending_character = None,
            None => {}
        }
        if !self.inspectors.is_empty() {
            let mut inspectors = std::mem::take(&mut self.inspectors);
            let view = SessionView {
                id: self.id,
                ip: self.ip,
                authenticated: self.authenticated,
                username: self.username.as_deref(),
            };
            for inspector in &mut inspectors {
                inspector.on_server_frame(&view, frame, now_ms);
            }
            self.inspectors = inspectors;
        }
        logged_in
    }

    /// When the connection's next timeout falls due, if it has one: the
    /// proxy wakes then and calls [`SessionGuard::on_timer`].
    pub fn deadline_ms(&self) -> Option<u64> {
        let pre_auth = match (self.authenticated, self.policy.pre_auth_timeout_ms) {
            (false, Some(t)) => Some(self.opened_ms.saturating_add(t)),
            _ => None,
        };
        let idle = self
            .policy
            .idle_timeout_ms
            .map(|t| self.last_client_ms.saturating_add(t));
        match (pre_auth, idle) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// The timeout that has run out at `now_ms`, if one has. A timeout ends
    /// the connection; it is not a strike.
    pub fn on_timer(&self, now_ms: u64) -> Option<Reason> {
        if let (false, Some(t)) = (self.authenticated, self.policy.pre_auth_timeout_ms) {
            if now_ms >= self.opened_ms.saturating_add(t) {
                return Some(Reason::PreAuthTimeout);
            }
        }
        if let Some(t) = self.policy.idle_timeout_ms {
            if now_ms >= self.last_client_ms.saturating_add(t) {
                return Some(Reason::IdleTimeout);
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bucket::Rate;
    use crate::opensro::{PackManifest, Theme, PRE_LOGIN_OPCODES};
    use crate::policy::{OpcodeRule, StrikePolicy};

    fn ip() -> IpAddr {
        "203.0.113.7".parse().unwrap()
    }

    fn guard(policy: Policy) -> SessionGuard {
        policy.validate().expect("a valid test policy");
        SessionGuard::new(1, ip(), Arc::new(policy), Vec::new(), 0)
    }

    fn frame(opcode: u16, len: usize) -> Frame {
        Frame::new(opcode, &vec![0u8; len]).unwrap()
    }

    fn login_frame(name: &str, password: &str) -> Frame {
        let mut p = Vec::new();
        for s in [name, password] {
            p.extend_from_slice(&(s.len() as u16).to_le_bytes());
            p.extend_from_slice(s.as_bytes());
        }
        Frame::new(OP_LOGIN, &p).unwrap()
    }

    fn login_ok() -> Frame {
        Frame::new(OP_LOGIN_RESULT, &[1, 0, 0]).unwrap()
    }

    fn login_refused() -> Frame {
        Frame::new(OP_LOGIN_RESULT, &[0, 3, 0, b'b', b'a', b'd']).unwrap()
    }

    #[test]
    fn follows_the_bot_state_the_server_accepted() {
        use crate::opensro::{OP_BOT_ANSWER, OP_BOT_HELLO};
        let hello = |kind, state| Frame::new(OP_BOT_HELLO, &[1, kind, state]).unwrap();
        let answer = |verdict| Frame::new(OP_BOT_ANSWER, &[1, verdict, 1]).unwrap();
        let mut g = guard(Policy::default());

        // Declared, and no bot until the server says so.
        assert!(matches!(
            g.on_client_frame(&hello(1, 1), 0),
            Verdict::Forward
        ));
        assert_eq!(g.bot(), None);
        assert!(!g.on_server_frame(&answer(1), 1));
        assert_eq!(g.bot(), Some(BotKind::External));
        assert_eq!(
            g.take_bot_answered(),
            Some(BotAnswered {
                kind: BotKind::External,
                on: true,
                verdict: BotVerdict::Accepted
            })
        );
        assert_eq!(g.take_bot_answered(), None);

        // Two in flight are answered in order: the first refused, which
        // leaves it no bot, the second accepted.
        g.on_client_frame(&hello(2, 1), 2);
        g.on_client_frame(&hello(3, 1), 3);
        g.on_server_frame(&answer(3), 4);
        assert_eq!(g.bot(), None);
        assert_eq!(
            g.take_bot_answered().map(|a| a.verdict),
            Some(BotVerdict::BuiltinOnly)
        );
        g.on_server_frame(&answer(1), 5);
        assert_eq!(g.bot(), Some(BotKind::Builtin));

        // Turned off.
        g.on_client_frame(&hello(3, 0), 6);
        g.on_server_frame(&answer(1), 7);
        assert_eq!(g.bot(), None);
        assert_eq!(g.take_bot_answered().map(|a| a.on), Some(false));

        // A hello the server cannot read gets no answer, so none is awaited;
        // an answer nobody asked for changes nothing.
        g.on_client_frame(&Frame::new(OP_BOT_HELLO, &[9, 1, 1]).unwrap(), 8);
        g.on_server_frame(&answer(1), 9);
        assert_eq!(g.bot(), None);
        assert_eq!(g.take_bot_answered(), None);
    }

    fn reason(v: &Verdict) -> Option<Reason> {
        match v {
            Verdict::Drop(v) | Verdict::Disconnect(v) => Some(v.reason),
            _ => None,
        }
    }

    #[test]
    fn the_default_policy_forwards_everything() {
        let mut g = guard(Policy::default());
        for opcode in [0x0001, 0x7021, 0xFFFF, 0x0000] {
            assert_eq!(g.on_client_frame(&frame(opcode, 10), 0), Verdict::Forward);
        }
        assert_eq!(
            g.on_client_frame(&frame(0x7021, openfilter_wire::MAX_PAYLOAD), 0),
            Verdict::Forward
        );
        assert_eq!(g.deadline_ms(), None);
    }

    #[test]
    fn follows_a_login() {
        let mut g = guard(Policy::default());
        assert!(!g.authenticated());
        assert_eq!(
            g.on_client_frame(&login_frame("Pain", "hunter2"), 0),
            Verdict::Forward
        );
        assert!(!g.authenticated(), "a login sent is not a login accepted");
        assert_eq!(g.username(), None);
        assert!(g.on_server_frame(&login_ok(), 1));
        assert!(g.authenticated());
        assert_eq!(g.username(), Some("Pain"));
        // A second accepted result is not a second login.
        assert!(!g.on_server_frame(&login_ok(), 2));
    }

    #[test]
    fn follows_the_login_current_clients_send() {
        let mut payload = vec![22u8, 4, 0, b'P', b'a', b'i', b'n', 2, 0, b'p', b'w'];
        payload.extend_from_slice(&64u16.to_le_bytes());
        let login = Frame::new(0x6102, &payload).unwrap();
        let refused = Frame::new(0xA102, &[2, 1, 3, 0, 0, 0, 1, 0, 0, 0]).unwrap();
        let accepted = Frame::new(0xA102, &[1, 0, 0, 0, 0, 0, 0, 0, 0]).unwrap();

        let mut g = guard(Policy::default());
        assert_eq!(g.on_client_frame(&login, 0), Verdict::Forward);
        assert!(!g.on_server_frame(&refused, 1));
        assert!(!g.authenticated());
        assert_eq!(g.on_client_frame(&login, 2), Verdict::Forward);
        assert!(g.on_server_frame(&accepted, 3));
        assert!(g.authenticated());
        assert_eq!(g.username(), Some("Pain"));

        // A payload the server would not read is a malformed login.
        let mut strict = guard(Policy {
            strict_login: true,
            ..Policy::default()
        });
        let bad = Frame::new(0x6102, &payload[..payload.len() - 1]).unwrap();
        assert_eq!(
            reason(&strict.on_client_frame(&bad, 0)),
            Some(Reason::MalformedLogin)
        );
    }

    #[test]
    fn learns_the_character_when_the_server_lets_it_in() {
        use crate::opensro::{OP_ENTER_WORLD, OP_ENTER_WORLD_RESULT, OP_START, OP_START_RESULT};
        let enter = |opcode: u16, name: &str| {
            let mut p = (name.len() as u16).to_le_bytes().to_vec();
            p.extend_from_slice(name.as_bytes());
            Frame::new(opcode, &p).unwrap()
        };
        let mut g = guard(Policy::default());
        // Before login the name is not taken from anyone.
        g.on_client_frame(&enter(OP_START, "Ghost"), 0);
        g.on_server_frame(&Frame::new(OP_START_RESULT, &[1]).unwrap(), 0);
        assert_eq!(g.character(), None);

        g.on_client_frame(&login_frame("Pain", "x"), 1);
        g.on_server_frame(&login_ok(), 2);
        // Refused: nobody entered.
        g.on_client_frame(&enter(OP_START, "Nagato"), 3);
        g.on_server_frame(&Frame::new(OP_START_RESULT, &[2, 1, 0]).unwrap(), 4);
        assert_eq!(g.character(), None);
        assert_eq!(g.take_entered(), None);
        // An answer with no request before it names nobody.
        g.on_server_frame(&Frame::new(OP_START_RESULT, &[1]).unwrap(), 5);
        assert_eq!(g.character(), None);

        g.on_client_frame(&enter(OP_START, "Nagato"), 6);
        g.on_server_frame(&Frame::new(OP_START_RESULT, &[1]).unwrap(), 7);
        assert_eq!(g.character(), Some("Nagato"));
        assert_eq!(g.take_entered(), Some("Nagato"));
        assert_eq!(g.take_entered(), None);

        // The other enter-world message, and a second character later.
        g.on_client_frame(&enter(OP_ENTER_WORLD, "Yahiko"), 8);
        g.on_server_frame(&Frame::new(OP_ENTER_WORLD_RESULT, &[1, 0, 0]).unwrap(), 9);
        assert_eq!(g.take_entered(), Some("Yahiko"));
        assert_eq!(g.character(), Some("Yahiko"));
    }

    #[test]
    fn a_refused_login_authenticates_nobody() {
        let mut g = guard(Policy::default());
        g.on_client_frame(&login_frame("Pain", "wrong"), 0);
        assert!(!g.on_server_frame(&login_refused(), 1));
        assert!(!g.authenticated());
        // The right password under another name then names that account.
        g.on_client_frame(&login_frame("Konan", "right"), 2);
        assert!(g.on_server_frame(&login_ok(), 3));
        assert_eq!(g.username(), Some("Konan"));
    }

    #[test]
    fn hands_the_proxy_the_login_in_flight_and_the_one_refused() {
        let mut g = guard(Policy::default());
        assert_eq!(g.login_attempt(), None);
        g.on_client_frame(&login_frame("Pain", "wrong"), 0);
        assert_eq!(g.login_attempt(), Some("Pain"));
        assert_eq!(g.take_refused_login(), None);

        // The stand-in's refusal is not worded as a wrong password.
        g.on_server_frame(&login_refused(), 1);
        assert_eq!(g.login_attempt(), None);
        assert_eq!(
            g.take_refused_login(),
            Some(RefusedLogin {
                username: Some("Pain".into()),
                wrong_password: false
            })
        );
        assert_eq!(g.take_refused_login(), None, "handed over once");

        // OpenSRO's own words for one are.
        let mut payload = vec![0u8, 28, 0];
        payload.extend_from_slice(b"invalid username or password");
        g.on_client_frame(&login_frame("Pain", "wrong"), 2);
        g.on_server_frame(&Frame::new(OP_LOGIN_RESULT, &payload).unwrap(), 3);
        assert!(g.take_refused_login().unwrap().wrong_password);

        // The current login's answer says so by its code.
        let mut login = vec![22u8, 4, 0, b'P', b'a', b'i', b'n', 2, 0, b'p', b'w'];
        login.extend_from_slice(&64u16.to_le_bytes());
        let login = Frame::new(OP_GATEWAY_LOGIN, &login).unwrap();
        g.on_client_frame(&login, 4);
        let wrong = Frame::new(OP_GATEWAY_LOGIN_ACK, &[2, 1, 3, 0, 0, 0, 1, 0, 0, 0]).unwrap();
        g.on_server_frame(&wrong, 5);
        assert!(g.take_refused_login().unwrap().wrong_password);
        g.on_client_frame(&login, 6);
        let full = Frame::new(OP_GATEWAY_LOGIN_ACK, &[2, 5]).unwrap();
        g.on_server_frame(&full, 7);
        assert!(!g.take_refused_login().unwrap().wrong_password);

        // A login the proxy refused itself leaves nothing in flight.
        g.on_client_frame(&login, 8);
        g.forget_login();
        assert_eq!(g.login_attempt(), None);
        g.on_server_frame(&login_ok(), 9);
        assert_eq!(g.username(), None, "the name of a login never sent on");
    }

    #[test]
    fn other_server_frames_do_not_authenticate() {
        let mut g = guard(Policy::default());
        g.on_client_frame(&login_frame("Pain", "x"), 0);
        for opcode in [0x0004, 0x0006, 0x0008, 0x000A, 0xB021] {
            assert!(!g.on_server_frame(&Frame::new(opcode, &[1, 0, 0]).unwrap(), 1));
        }
        assert!(!g.on_server_frame(&Frame::new(OP_LOGIN_RESULT, &[]).unwrap(), 1));
        assert!(!g.authenticated());
    }

    #[test]
    fn refuses_a_payload_past_the_limit() {
        let mut g = guard(Policy {
            max_payload: 100,
            ..Policy::default()
        });
        assert_eq!(g.on_client_frame(&frame(0x7021, 100), 0), Verdict::Forward);
        let v = g.on_client_frame(&frame(0x7021, 101), 0);
        assert!(matches!(v, Verdict::Disconnect(_)));
        assert_eq!(reason(&v), Some(Reason::PayloadTooLarge));
    }

    #[test]
    fn limits_the_sessions_frames() {
        let mut g = guard(Policy {
            session_frames: Some(Rate {
                burst: 3,
                per_second: 1.0,
            }),
            ..Policy::default()
        });
        for _ in 0..3 {
            assert_eq!(g.on_client_frame(&frame(0x7021, 4), 0), Verdict::Forward);
        }
        let v = g.on_client_frame(&frame(0x7021, 4), 0);
        assert!(matches!(v, Verdict::Drop(_)));
        assert_eq!(reason(&v), Some(Reason::SessionFrameRate));
        // A second later one more is let through.
        assert_eq!(
            g.on_client_frame(&frame(0x7021, 4), 1_000),
            Verdict::Forward
        );
        assert!(matches!(
            g.on_client_frame(&frame(0x7021, 4), 1_000),
            Verdict::Drop(_)
        ));
    }

    #[test]
    fn limits_the_sessions_bytes_counting_headers() {
        let mut g = guard(Policy {
            max_payload: 94,
            session_bytes: Some(Rate {
                burst: 100,
                per_second: 100.0,
            }),
            on_session_rate: Penalty::Disconnect,
            ..Policy::default()
        });
        // 6 + 94 = 100 bytes: exactly the burst.
        assert_eq!(g.on_client_frame(&frame(1, 94), 0), Verdict::Forward);
        let v = g.on_client_frame(&frame(1, 0), 0);
        assert!(matches!(v, Verdict::Disconnect(_)));
        assert_eq!(reason(&v), Some(Reason::SessionByteRate));
    }

    #[test]
    fn applies_an_opcodes_rule() {
        let mut g = guard(Policy {
            rules: HashMap::from([
                (
                    0x7021,
                    OpcodeRule {
                        rate: Some(Rate {
                            burst: 2,
                            per_second: 10.0,
                        }),
                        min_payload: 4,
                        max_payload: 8,
                        on_size: Penalty::Drop,
                        ..OpcodeRule::default()
                    },
                ),
                (
                    0x00FE,
                    OpcodeRule {
                        action: Action::Disconnect,
                        ..OpcodeRule::default()
                    },
                ),
                (
                    0x00FD,
                    OpcodeRule {
                        action: Action::Drop,
                        ..OpcodeRule::default()
                    },
                ),
            ]),
            ..Policy::default()
        });
        // Size: 3 and 9 are refused, and do not spend the rate.
        assert_eq!(
            reason(&g.on_client_frame(&frame(0x7021, 3), 0)),
            Some(Reason::OpcodeSize)
        );
        assert_eq!(
            reason(&g.on_client_frame(&frame(0x7021, 9), 0)),
            Some(Reason::OpcodeSize)
        );
        // Rate: two, then refused, then one more 100 ms later.
        assert_eq!(g.on_client_frame(&frame(0x7021, 4), 0), Verdict::Forward);
        assert_eq!(g.on_client_frame(&frame(0x7021, 8), 0), Verdict::Forward);
        let v = g.on_client_frame(&frame(0x7021, 4), 0);
        assert!(matches!(v, Verdict::Drop(_)));
        assert_eq!(reason(&v), Some(Reason::OpcodeRate));
        assert_eq!(g.on_client_frame(&frame(0x7021, 4), 100), Verdict::Forward);
        // Another opcode has its own budget (here: none).
        assert_eq!(g.on_client_frame(&frame(0x7022, 4), 100), Verdict::Forward);
        // Blocked opcodes.
        let v = g.on_client_frame(&frame(0x00FD, 0), 100);
        assert!(matches!(v, Verdict::Drop(_)));
        assert_eq!(reason(&v), Some(Reason::OpcodeBlocked));
        let v = g.on_client_frame(&frame(0x00FE, 0), 100);
        assert!(matches!(v, Verdict::Disconnect(_)));
        assert_eq!(reason(&v), Some(Reason::OpcodeBlocked));
    }

    #[test]
    fn an_allow_list_blocks_unlisted_opcodes() {
        let mut g = guard(Policy {
            unlisted: Action::Drop,
            rules: HashMap::from([(0x7021, OpcodeRule::default())]),
            ..Policy::default()
        });
        assert_eq!(g.on_client_frame(&frame(0x7021, 0), 0), Verdict::Forward);
        let v = g.on_client_frame(&frame(0x7022, 0), 0);
        assert!(matches!(v, Verdict::Drop(_)));
        assert_eq!(reason(&v), Some(Reason::OpcodeBlocked));
    }

    #[test]
    fn holds_a_connection_to_the_pre_login_opcodes_until_login() {
        let mut g = guard(Policy {
            pre_auth_opcodes: Some(PRE_LOGIN_OPCODES.to_vec()),
            ..Policy::default()
        });
        assert_eq!(
            g.on_client_frame(&login_frame("Pain", "x"), 0),
            Verdict::Forward
        );
        let v = g.on_client_frame(&frame(0x7021, 4), 0);
        assert!(matches!(v, Verdict::Disconnect(_)));
        assert_eq!(reason(&v), Some(Reason::PreAuthOpcode));

        // Once the server accepts the login, the game's opcodes pass.
        let mut g = guard(Policy {
            pre_auth_opcodes: Some(PRE_LOGIN_OPCODES.to_vec()),
            ..Policy::default()
        });
        g.on_client_frame(&login_frame("Pain", "x"), 0);
        g.on_server_frame(&login_ok(), 1);
        assert_eq!(g.on_client_frame(&frame(0x7021, 4), 2), Verdict::Forward);
    }

    #[test]
    fn bounds_the_frames_before_login() {
        let mut g = guard(Policy {
            pre_auth_max_frames: Some(2),
            ..Policy::default()
        });
        assert_eq!(g.on_client_frame(&frame(1, 0), 0), Verdict::Forward);
        assert_eq!(g.on_client_frame(&frame(1, 0), 0), Verdict::Forward);
        let v = g.on_client_frame(&frame(1, 0), 0);
        assert!(matches!(v, Verdict::Disconnect(_)));
        assert_eq!(reason(&v), Some(Reason::PreAuthFrames));

        // After login the bound no longer applies.
        let mut g = guard(Policy {
            pre_auth_max_frames: Some(2),
            ..Policy::default()
        });
        g.on_client_frame(&login_frame("a", "b"), 0);
        g.on_server_frame(&login_ok(), 0);
        for _ in 0..10 {
            assert_eq!(g.on_client_frame(&frame(0x7021, 0), 0), Verdict::Forward);
        }
    }

    #[test]
    fn strict_login_ends_a_malformed_login() {
        let bad = Frame::new(OP_LOGIN, &[9, 9, 9]).unwrap();
        let mut lax = guard(Policy::default());
        assert_eq!(lax.on_client_frame(&bad, 0), Verdict::Forward);
        let mut strict = guard(Policy {
            strict_login: true,
            ..Policy::default()
        });
        let v = strict.on_client_frame(&bad, 0);
        assert!(matches!(v, Verdict::Disconnect(_)));
        assert_eq!(reason(&v), Some(Reason::MalformedLogin));
        assert_eq!(
            strict.on_client_frame(&login_frame("a", "b"), 0),
            Verdict::Forward
        );
    }

    #[test]
    fn a_malformed_login_names_nobody() {
        let mut g = guard(Policy::default());
        g.on_client_frame(&login_frame("Pain", "x"), 0);
        g.on_client_frame(&Frame::new(OP_LOGIN, &[9]).unwrap(), 1);
        g.on_server_frame(&login_ok(), 2);
        assert!(g.authenticated());
        assert_eq!(g.username(), None, "the earlier name must not be reused");
    }

    #[test]
    fn strikes_end_the_connection_and_ask_for_a_ban() {
        let mut g = guard(Policy {
            rules: HashMap::from([(
                0x00FD,
                OpcodeRule {
                    action: Action::Drop,
                    ..OpcodeRule::default()
                },
            )]),
            strikes: Some(StrikePolicy {
                limit: 3,
                window_ms: 10_000,
                ban_secs: 600,
            }),
            ..Policy::default()
        });
        for now in [0, 1] {
            let v = g.on_client_frame(&frame(0x00FD, 0), now);
            match v {
                Verdict::Drop(v) => {
                    assert!(!v.struck_out);
                    assert_eq!(v.ban_secs, 0);
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(g.strikes(2), 2);
        match g.on_client_frame(&frame(0x00FD, 0), 2) {
            Verdict::Disconnect(v) => {
                assert!(v.struck_out);
                assert_eq!(v.ban_secs, 600);
                assert_eq!(v.reason, Reason::OpcodeBlocked);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn strikes_expire() {
        let mut g = guard(Policy {
            rules: HashMap::from([(
                0x00FD,
                OpcodeRule {
                    action: Action::Drop,
                    ..OpcodeRule::default()
                },
            )]),
            strikes: Some(StrikePolicy {
                limit: 2,
                window_ms: 1_000,
                ban_secs: 0,
            }),
            ..Policy::default()
        });
        assert!(matches!(
            g.on_client_frame(&frame(0x00FD, 0), 0),
            Verdict::Drop(_)
        ));
        // 1,000 ms later the first strike no longer counts.
        assert!(matches!(
            g.on_client_frame(&frame(0x00FD, 0), 1_000),
            Verdict::Drop(_)
        ));
        assert_eq!(g.strikes(1_000), 1);
        assert!(matches!(
            g.on_client_frame(&frame(0x00FD, 0), 1_500),
            Verdict::Disconnect(_)
        ));
    }

    #[test]
    fn a_rule_can_weigh_more_or_nothing() {
        let rules = |strikes: u32| {
            HashMap::from([(
                0x00FD,
                OpcodeRule {
                    action: Action::Drop,
                    strikes,
                    ..OpcodeRule::default()
                },
            )])
        };
        let strikes = Some(StrikePolicy {
            limit: 5,
            window_ms: 1_000,
            ban_secs: 1,
        });
        let mut heavy = guard(Policy {
            rules: rules(5),
            strikes,
            ..Policy::default()
        });
        assert!(matches!(
            heavy.on_client_frame(&frame(0x00FD, 0), 0),
            Verdict::Disconnect(_)
        ));
        let mut free = guard(Policy {
            rules: rules(0),
            strikes,
            ..Policy::default()
        });
        for _ in 0..100 {
            assert!(matches!(
                free.on_client_frame(&frame(0x00FD, 0), 0),
                Verdict::Drop(_)
            ));
        }
    }

    fn edge_policy() -> Policy {
        Policy {
            edge_theme: Some(
                Theme {
                    intro: "roc".into(),
                    ..Theme::default()
                }
                .encode()
                .unwrap(),
            ),
            edge_packs: Some(PackManifest::default().encode().unwrap()),
            ..Policy::default()
        }
    }

    #[test]
    fn answers_the_theme_question_itself_and_ends_the_connection() {
        let mut g = guard(edge_policy());
        match g.on_client_frame(&frame(OP_FRONT_END_THEME_REQUEST, 0), 0) {
            Verdict::Reply { frame, close } => {
                assert_eq!(frame.opcode(), OP_FRONT_END_THEME);
                assert!(close, "a connection that has not logged in is ended");
                let json = std::str::from_utf8(&frame.payload()[2..]).unwrap();
                assert!(json.contains("\"intro\":\"roc\""));
            }
            other => panic!("{other:?}"),
        }
        // A repeat gets nothing.
        assert_eq!(
            g.on_client_frame(&frame(OP_FRONT_END_THEME_REQUEST, 0), 0),
            Verdict::Ignore
        );
    }

    #[test]
    fn answers_the_packs_question_itself() {
        let mut g = guard(edge_policy());
        match g.on_client_frame(&frame(OP_CLIENT_PACKS_REQUEST, 0), 0) {
            Verdict::Reply { frame, close } => {
                assert_eq!(frame.opcode(), OP_CLIENT_PACKS);
                assert_eq!(frame.payload(), [1, 0, 0, 0, 0]);
                assert!(close);
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_logged_in_asker_keeps_its_connection() {
        let mut g = guard(edge_policy());
        g.on_client_frame(&login_frame("Pain", "x"), 0);
        g.on_server_frame(&login_ok(), 0);
        match g.on_client_frame(&frame(OP_CLIENT_PACKS_REQUEST, 0), 1) {
            Verdict::Reply { close, .. } => assert!(!close),
            other => panic!("{other:?}"),
        }
        assert_eq!(
            g.on_client_frame(&frame(OP_CLIENT_PACKS_REQUEST, 0), 2),
            Verdict::Ignore
        );
    }

    #[test]
    fn without_an_answer_of_its_own_the_question_goes_to_the_server() {
        let mut g = guard(Policy::default());
        for op in [
            OP_FRONT_END_THEME_REQUEST,
            OP_CLIENT_PACKS_REQUEST,
            crate::opensro::OP_SERVER_STATUS_REQUEST,
        ] {
            assert_eq!(g.on_client_frame(&frame(op, 0), 0), Verdict::Forward);
        }
    }

    #[test]
    fn timeouts() {
        let mut g = guard(Policy {
            pre_auth_timeout_ms: Some(5_000),
            idle_timeout_ms: Some(60_000),
            ..Policy::default()
        });
        assert_eq!(g.deadline_ms(), Some(5_000));
        assert_eq!(g.on_timer(4_999), None);
        assert_eq!(g.on_timer(5_000), Some(Reason::PreAuthTimeout));

        // Logged in: only the idle timeout is left, counted from the last
        // frame the client sent.
        g.on_client_frame(&login_frame("a", "b"), 1_000);
        g.on_server_frame(&login_ok(), 1_100);
        assert_eq!(g.deadline_ms(), Some(61_000));
        assert_eq!(g.on_timer(60_999), None);
        assert_eq!(g.on_timer(61_000), Some(Reason::IdleTimeout));
        g.on_client_frame(&frame(0x7021, 0), 50_000);
        assert_eq!(g.deadline_ms(), Some(110_000));
        assert_eq!(g.on_timer(61_000), None);
    }

    struct NoWalking {
        seen: u32,
    }

    impl Inspector for NoWalking {
        fn name(&self) -> &'static str {
            "no_walking"
        }

        fn on_client_frame(
            &mut self,
            session: &SessionView<'_>,
            frame: &Frame,
            _now_ms: u64,
        ) -> Decision {
            self.seen += 1;
            assert_eq!(session.id, 1);
            match frame.opcode() {
                0x7021 if session.username == Some("Pain") => Decision::Drop,
                0x7777 => Decision::Disconnect,
                _ => Decision::Forward,
            }
        }
    }

    #[test]
    fn an_inspector_decides_after_the_built_in_rules() {
        let policy = Policy {
            rules: HashMap::from([(
                0x00FD,
                OpcodeRule {
                    action: Action::Drop,
                    ..OpcodeRule::default()
                },
            )]),
            ..Policy::default()
        };
        let mut g = SessionGuard::new(
            1,
            ip(),
            Arc::new(policy),
            vec![Box::new(NoWalking { seen: 0 })],
            0,
        );
        // Not logged in as Pain yet: walking is forwarded.
        assert_eq!(g.on_client_frame(&frame(0x7021, 0), 0), Verdict::Forward);
        g.on_client_frame(&login_frame("Pain", "x"), 0);
        g.on_server_frame(&login_ok(), 0);
        match g.on_client_frame(&frame(0x7021, 0), 0) {
            Verdict::Drop(v) => {
                assert_eq!(v.reason, Reason::Inspector);
                assert_eq!(v.inspector, Some("no_walking"));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            g.on_client_frame(&frame(0x7777, 0), 0),
            Verdict::Disconnect(_)
        ));
        // A frame the built-in rules refuse never reaches the inspector, and
        // the inspector is still there afterwards.
        assert_eq!(
            reason(&g.on_client_frame(&frame(0x00FD, 0), 0)),
            Some(Reason::OpcodeBlocked)
        );
        assert_eq!(g.on_client_frame(&frame(0x1234, 0), 0), Verdict::Forward);
    }

    #[test]
    fn a_reload_changes_the_limits_of_a_live_connection() {
        let mut g = guard(Policy::default());
        assert_eq!(g.on_client_frame(&frame(0x00FD, 0), 0), Verdict::Forward);
        g.set_policy(Arc::new(Policy {
            rules: HashMap::from([(
                0x00FD,
                OpcodeRule {
                    action: Action::Drop,
                    ..OpcodeRule::default()
                },
            )]),
            ..Policy::default()
        }));
        assert!(matches!(
            g.on_client_frame(&frame(0x00FD, 0), 1),
            Verdict::Drop(_)
        ));
    }

    #[test]
    fn every_reason_has_its_own_name() {
        let mut names: Vec<&str> = Reason::ALL.iter().map(|r| r.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), Reason::ALL.len());
        // And serde spells them the same way.
        for r in Reason::ALL {
            assert_eq!(
                serde_json::to_string(&r).unwrap(),
                format!("\"{}\"", r.as_str())
            );
        }
    }
}
