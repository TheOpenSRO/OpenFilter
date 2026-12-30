//! One connection: the client on one side, the server on the other.
//!
//! A session is one task. It waits for bytes from either side, a timeout, a
//! kick or the shutdown; whatever it reads it writes on before it waits
//! again, each write under a deadline. The server's side is opened when the
//! first frame is to be forwarded, so a connection the filter answers
//! itself, or refuses, never reaches the server.

use std::future::pending;
use std::io;
use std::net::SocketAddr;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;

use openfilter_core::event::Event;
use openfilter_core::guard::{Reason, SessionGuard, Verdict, Violation};
use openfilter_core::net::Cidr;
use openfilter_core::opensro::{
    chat_sent, gm_command, login_refusal_answer, OP_GATEWAY_LOGIN, OP_LOGIN,
};
use openfilter_wire::{Frame, FrameReader};
use tokio::io::{AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use crate::hub::{lock, Hub, SessionShared, BY_MAINTENANCE};
use crate::listener::{ListenerConfig, Mode};
use crate::proxyproto;
use crate::upstream::{ServerSide, Upstream};

/// How much is read from a socket at once.
const READ_CHUNK: usize = 16 * 1024;
/// How long a connection the filter has answered is given to take its answer
/// and close.
const LINGER: Duration = Duration::from_secs(2);

/// Why a session ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Close {
    ClientClosed,
    ClientError,
    ClientStalled,
    ServerClosed,
    ServerError,
    ServerStalled,
    UpstreamUnreachable,
    UnreadableClientFrame,
    UnreadableServerFrame,
    Answered,
    Kicked,
    Banned,
    Maintenance,
    Shutdown,
    Refused(Reason),
    /// The account rules refused the login; the client was told why.
    LoginRefused(&'static str),
}

impl Close {
    pub(crate) fn as_str(&self) -> &'static str {
        match self {
            Close::ClientClosed => "client_closed",
            Close::ClientError => "client_error",
            Close::ClientStalled => "client_stalled",
            Close::ServerClosed => "server_closed",
            Close::ServerError => "server_error",
            Close::ServerStalled => "server_stalled",
            Close::UpstreamUnreachable => "upstream_unreachable",
            Close::UnreadableClientFrame => "unreadable_client_frame",
            Close::UnreadableServerFrame => "unreadable_server_frame",
            Close::Answered => "answered",
            Close::Kicked => "kicked",
            Close::Banned => "banned",
            Close::Maintenance => "maintenance",
            Close::Shutdown => "shutdown",
            Close::Refused(reason) => reason.as_str(),
            Close::LoginRefused(why) => why,
        }
    }
}

async fn read_some(stream: &mut Option<Upstream>, buf: &mut [u8]) -> io::Result<usize> {
    match stream {
        Some(s) => s.read(buf).await,
        // No server side yet: this arm of the wait never fires.
        None => pending().await,
    }
}

/// Writes everything or says the peer is not taking it.
async fn write_all<S: AsyncWrite + Unpin>(
    stream: &mut S,
    bytes: &[u8],
    limit: Duration,
) -> Result<(), bool> {
    match timeout(limit, stream.write_all(bytes)).await {
        Ok(Ok(())) => Ok(()),
        // An error: the peer is gone.
        Ok(Err(_)) => Err(false),
        // The deadline: the peer has stopped reading.
        Err(_) => Err(true),
    }
}

async fn connect(
    cfg: &ListenerConfig,
    server: &ServerSide,
    client_peer: SocketAddr,
    client_local: SocketAddr,
) -> io::Result<Upstream> {
    let mut upstream = timeout(cfg.connect_timeout, server.connect(&cfg.upstream))
        .await
        .map_err(|_| {
            io::Error::new(
                io::ErrorKind::TimedOut,
                "connecting to the server timed out",
            )
        })??;
    if cfg.proxy_header {
        let header = proxyproto::v2_header(client_peer, client_local);
        timeout(cfg.write_timeout, upstream.write_all(&header))
            .await
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::TimedOut,
                    "the server did not take the PROXY header",
                )
            })??;
    }
    Ok(upstream)
}

/// Ends a connection the filter has answered: sends FIN, then reads until
/// the client closes too (or a short while passes), so the answer is not
/// lost to a reset.
async fn linger(mut client: TcpStream) {
    let _ = client.shutdown().await;
    let mut sink = [0u8; 512];
    let _ = timeout(LINGER, async {
        while matches!(client.read(&mut sink).await, Ok(n) if n > 0) {}
    })
    .await;
}

pub(crate) async fn run(
    hub: &Arc<Hub>,
    cfg: &ListenerConfig,
    server: &ServerSide,
    client: TcpStream,
    shared: &Arc<SessionShared>,
    shutdown: watch::Receiver<bool>,
) -> Close {
    let _ = client.set_nodelay(true);
    let close = match cfg.mode {
        Mode::Opensro => framed(hub, cfg, server, client, shared, shutdown).await,
        Mode::Opaque => opaque(hub, cfg, server, client, shared, shutdown).await,
    };
    // A kick that came from a ban or from maintenance is reported as that.
    if close == Close::Kicked {
        match lock(&shared.kicked_by).as_deref() {
            Some("ban") => return Close::Banned,
            Some(BY_MAINTENANCE) => return Close::Maintenance,
            _ => {}
        }
    }
    close
}

/// Waits for the shutdown signal to turn true.
async fn stopped(shutdown: &mut watch::Receiver<bool>) {
    loop {
        if *shutdown.borrow() {
            return;
        }
        if shutdown.changed().await.is_err() {
            // The sender is gone: the program is ending.
            return;
        }
    }
}

struct Framed<'a> {
    hub: &'a Arc<Hub>,
    cfg: &'a ListenerConfig,
    server: &'a ServerSide,
    shared: &'a Arc<SessionShared>,
    guard: SessionGuard,
    policy_generation: u64,
    client_local: SocketAddr,
    upstream: Option<Upstream>,
}

impl Framed<'_> {
    fn report(&self, violation: &Violation, action: &'static str) {
        self.hub.stats.violation(violation.reason, violation.opcode);
        self.hub
            .trouble(self.shared.peer.ip(), crate::top::Trouble::Violation);
        self.shared.violations.fetch_add(1, Ordering::Relaxed);
        self.hub.emit(Event::Violation {
            session: self.shared.id,
            ip: self.shared.peer.ip(),
            username: self.guard.username().map(str::to_string),
            opcode: violation.opcode,
            reason: violation.reason,
            inspector: violation.inspector,
            action,
        });
        if violation.struck_out && violation.ban_secs > 0 {
            self.hub.ban(
                Cidr::host(self.shared.peer.ip()),
                &format!("strike limit ({})", violation.reason.as_str()),
                "auto",
                Some(violation.ban_secs),
            );
        }
    }

    /// For a login frame the guard has let through: the answer to give the
    /// client instead of sending it on, when the account rules refuse it,
    /// and the refusal's name.
    fn login_refusal(&mut self, frame: &Frame) -> Option<(Frame, &'static str)> {
        let opcode = frame.opcode();
        if opcode != OP_LOGIN && opcode != OP_GATEWAY_LOGIN {
            return None;
        }
        let name = self.guard.login_attempt()?.to_string();
        let refusal = self.hub.check_login(self.shared, &name).err()?;
        self.guard.forget_login();
        let (answer, payload) = login_refusal_answer(opcode, &refusal);
        // The answer is a few hundred bytes at most: it always fits a frame.
        let answer = Frame::new(answer, &payload).ok()?;
        Some((answer, refusal.as_str()))
    }

    /// For a frame the guard has let through: `false` when it is a chat line
    /// the chat rules refuse, or a GM console line the GM rules refuse. Both
    /// are read only once
    /// logged in, and only in the shape the server accepts.
    fn chat_allowed(&mut self, frame: &Frame) -> bool {
        if !self.guard.authenticated() {
            return true;
        }
        if let Some(line) = chat_sent(frame.opcode(), frame.payload()) {
            return self.hub.chat(self.shared, &line);
        }
        match gm_command(frame.opcode(), frame.payload()) {
            Some(command) => self.hub.gm_command(self.shared, &command),
            None => true,
        }
    }

    /// Everything the client has sent so far: decides each whole frame and
    /// writes on what is to be written. `Err` ends the session.
    async fn client_sent(
        &mut self,
        client: &mut TcpStream,
        reader: &mut FrameReader,
    ) -> Result<(), Close> {
        // A reload applies to open connections from their next frame.
        let generation = self.hub.policy_generation();
        if generation != self.policy_generation {
            self.policy_generation = generation;
            self.guard.set_policy(self.hub.policy());
        }

        let mut to_server: Vec<u8> = Vec::new();
        let mut to_client: Vec<u8> = Vec::new();
        let mut end: Option<Close> = None;
        while end.is_none() {
            let frame = match reader.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(e) => {
                    tracing::debug!(session = self.shared.id, error = %e, "unreadable client frame");
                    end = Some(Close::UnreadableClientFrame);
                    break;
                }
            };
            let now = self.hub.now_ms();
            // For timing a connection by hand: never the payload.
            tracing::debug!(
                session = self.shared.id,
                opcode = format_args!("0x{:04X}", frame.opcode()),
                bytes = frame.wire_len(),
                "frame from client"
            );
            self.hub
                .stats
                .client_frame(frame.opcode(), frame.wire_len());
            self.shared.client_frames.fetch_add(1, Ordering::Relaxed);
            self.shared
                .client_bytes
                .fetch_add(frame.wire_len() as u64, Ordering::Relaxed);
            match self.guard.on_client_frame(&frame, now) {
                Verdict::Forward => match self.login_refusal(&frame) {
                    // A login the account rules refuse is answered here and
                    // never reaches the server.
                    Some((answer, why)) => {
                        to_client.extend_from_slice(answer.as_bytes());
                        end = Some(Close::LoginRefused(why));
                    }
                    // A chat line the chat rules refuse is dropped: the
                    // server never sees it and the sender is told nothing.
                    None if !self.chat_allowed(&frame) => {
                        self.hub
                            .stats
                            .refused_frames
                            .fetch_add(1, Ordering::Relaxed);
                    }
                    None => {
                        to_server.extend_from_slice(frame.as_bytes());
                        self.hub
                            .stats
                            .forwarded_frames
                            .fetch_add(1, Ordering::Relaxed);
                    }
                },
                Verdict::Ignore => {}
                Verdict::Drop(violation) => self.report(&violation, "drop"),
                Verdict::Disconnect(violation) => {
                    self.report(&violation, "disconnect");
                    end = Some(Close::Refused(violation.reason));
                }
                Verdict::Reply { frame, close } => {
                    to_client.extend_from_slice(frame.as_bytes());
                    self.hub.stats.answered.fetch_add(1, Ordering::Relaxed);
                    if close {
                        end = Some(Close::Answered);
                    }
                }
            }
        }

        // A frame larger than the operator accepts is refused as soon as its
        // header says so, without waiting for the rest of it.
        if end.is_none() {
            if let Some((opcode, len)) = reader.pending_header() {
                if len > self.guard.policy().max_payload {
                    let violation = Violation {
                        reason: Reason::PayloadTooLarge,
                        opcode,
                        inspector: None,
                        struck_out: false,
                        ban_secs: 0,
                    };
                    self.report(&violation, "disconnect");
                    end = Some(Close::Refused(Reason::PayloadTooLarge));
                }
            }
        }

        // What was let through before a refusal still goes to the server.
        if !to_server.is_empty() {
            if self.upstream.is_none() {
                match connect(self.cfg, self.server, self.shared.peer, self.client_local).await {
                    Ok(stream) => self.upstream = Some(stream),
                    Err(e) => {
                        self.hub
                            .stats
                            .upstream_failures
                            .fetch_add(1, Ordering::Relaxed);
                        tracing::warn!(
                            listener = %self.cfg.name,
                            upstream = %self.cfg.upstream,
                            error = %e,
                            "the server could not be reached"
                        );
                        return Err(Close::UpstreamUnreachable);
                    }
                }
            }
            if let Some(upstream) = self.upstream.as_mut() {
                write_all(upstream, &to_server, self.cfg.write_timeout)
                    .await
                    .map_err(|stalled| {
                        if stalled {
                            Close::ServerStalled
                        } else {
                            Close::ServerError
                        }
                    })?;
            }
        }
        if !to_client.is_empty() {
            write_all(client, &to_client, self.cfg.write_timeout)
                .await
                .map_err(|stalled| {
                    if stalled {
                        Close::ClientStalled
                    } else {
                        Close::ClientError
                    }
                })?;
        }
        match end {
            Some(close) => Err(close),
            None => Ok(()),
        }
    }

    /// Everything the server has sent so far, observed and written on.
    async fn server_sent(
        &mut self,
        client: &mut TcpStream,
        reader: &mut FrameReader,
    ) -> Result<(), Close> {
        let mut to_client: Vec<u8> = Vec::new();
        let mut end: Option<Close> = None;
        loop {
            let frame = match reader.next_frame() {
                Ok(Some(frame)) => frame,
                Ok(None) => break,
                Err(e) => {
                    tracing::warn!(session = self.shared.id, error = %e, "unreadable server frame");
                    end = Some(Close::UnreadableServerFrame);
                    break;
                }
            };
            let now = self.hub.now_ms();
            tracing::debug!(
                session = self.shared.id,
                opcode = format_args!("0x{:04X}", frame.opcode()),
                bytes = frame.wire_len(),
                "frame from server"
            );
            self.hub
                .stats
                .server_frame(frame.opcode(), frame.wire_len());
            self.shared.server_frames.fetch_add(1, Ordering::Relaxed);
            self.shared
                .server_bytes
                .fetch_add(frame.wire_len() as u64, Ordering::Relaxed);
            if self.guard.on_server_frame(&frame, now) {
                let username = self.guard.username().map(str::to_string);
                let device = self.guard.device().map(str::to_string);
                self.hub.logged_in(self.shared, username, device);
            } else if let Some(refused) = self.guard.take_refused_login() {
                self.hub.login_failed(self.shared, refused);
            }
            if let Some(character) = self.guard.take_entered() {
                self.hub.entered_world(self.shared, character);
            }
            if let Some(answered) = self.guard.take_bot_answered() {
                self.hub
                    .bot_answered(self.shared, self.guard.bot(), answered);
            }
            to_client.extend_from_slice(frame.as_bytes());
        }
        if !to_client.is_empty() {
            write_all(client, &to_client, self.cfg.write_timeout)
                .await
                .map_err(|stalled| {
                    if stalled {
                        Close::ClientStalled
                    } else {
                        Close::ClientError
                    }
                })?;
            tracing::debug!(
                session = self.shared.id,
                bytes = to_client.len(),
                "written to client"
            );
        }
        match end {
            Some(close) => Err(close),
            None => Ok(()),
        }
    }
}

async fn framed(
    hub: &Arc<Hub>,
    cfg: &ListenerConfig,
    server: &ServerSide,
    mut client: TcpStream,
    shared: &Arc<SessionShared>,
    mut shutdown: watch::Receiver<bool>,
) -> Close {
    let client_local = match client.local_addr() {
        Ok(addr) => addr,
        Err(_) => return Close::ClientError,
    };
    let mut state = Framed {
        hub,
        cfg,
        server,
        shared,
        guard: SessionGuard::new(
            shared.id,
            shared.peer.ip(),
            hub.policy(),
            hub.make_inspectors(shared.peer.ip()),
            hub.now_ms(),
        ),
        policy_generation: hub.policy_generation(),
        client_local,
        upstream: None,
    };
    let mut client_reader = FrameReader::new();
    let mut server_reader = FrameReader::new();
    let mut client_buf = vec![0u8; READ_CHUNK];
    let mut server_buf = vec![0u8; READ_CHUNK];

    let close = loop {
        let deadline = state.guard.deadline_ms();
        let wait = deadline.map(|at| Duration::from_millis(at.saturating_sub(hub.now_ms())));
        tokio::select! {
            read = client.read(&mut client_buf) => match read {
                Ok(0) => break Close::ClientClosed,
                Ok(n) => {
                    client_reader.push(&client_buf[..n]);
                    if let Err(close) = state.client_sent(&mut client, &mut client_reader).await {
                        break close;
                    }
                }
                Err(_) => break Close::ClientError,
            },
            read = read_some(&mut state.upstream, &mut server_buf) => match read {
                Ok(0) => break Close::ServerClosed,
                Ok(n) => {
                    server_reader.push(&server_buf[..n]);
                    if let Err(close) = state.server_sent(&mut client, &mut server_reader).await {
                        break close;
                    }
                }
                Err(_) => break Close::ServerError,
            },
            _ = shared.kick.notified() => break Close::Kicked,
            _ = stopped(&mut shutdown) => break Close::Shutdown,
            _ = sleep(wait.unwrap_or(Duration::MAX)), if wait.is_some() => {
                // A reload may have changed the timeouts: ask again.
                let generation = hub.policy_generation();
                if generation != state.policy_generation {
                    state.policy_generation = generation;
                    state.guard.set_policy(hub.policy());
                }
                if let Some(reason) = state.guard.on_timer(hub.now_ms()) {
                    hub.stats.timeout(reason);
                    hub.trouble(shared.peer.ip(), crate::top::Trouble::Violation);
                    break Close::Refused(reason);
                }
            }
        }
    };
    // The client was sent an answer: give it the time to read it.
    if matches!(close, Close::Answered | Close::LoginRefused(_)) {
        linger(client).await;
    }
    close
}

async fn opaque(
    hub: &Arc<Hub>,
    cfg: &ListenerConfig,
    server: &ServerSide,
    mut client: TcpStream,
    shared: &Arc<SessionShared>,
    mut shutdown: watch::Receiver<bool>,
) -> Close {
    let client_local = match client.local_addr() {
        Ok(addr) => addr,
        Err(_) => return Close::ClientError,
    };
    let mut upstream = match connect(cfg, server, shared.peer, client_local).await {
        Ok(stream) => stream,
        Err(e) => {
            hub.stats.upstream_failures.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(
                listener = %cfg.name,
                upstream = %cfg.upstream,
                error = %e,
                "the server could not be reached"
            );
            return Close::UpstreamUnreachable;
        }
    };
    let mut client_buf = vec![0u8; READ_CHUNK];
    let mut server_buf = vec![0u8; READ_CHUNK];
    loop {
        tokio::select! {
            read = client.read(&mut client_buf) => match read {
                Ok(0) => break Close::ClientClosed,
                Ok(n) => {
                    shared.client_bytes.fetch_add(n as u64, Ordering::Relaxed);
                    hub.stats.client_bytes.fetch_add(n as u64, Ordering::Relaxed);
                    if let Err(stalled) = write_all(&mut upstream, &client_buf[..n], cfg.write_timeout).await {
                        break if stalled { Close::ServerStalled } else { Close::ServerError };
                    }
                }
                Err(_) => break Close::ClientError,
            },
            read = upstream.read(&mut server_buf) => match read {
                Ok(0) => break Close::ServerClosed,
                Ok(n) => {
                    shared.server_bytes.fetch_add(n as u64, Ordering::Relaxed);
                    hub.stats.server_bytes.fetch_add(n as u64, Ordering::Relaxed);
                    if let Err(stalled) = write_all(&mut client, &server_buf[..n], cfg.write_timeout).await {
                        break if stalled { Close::ClientStalled } else { Close::ClientError };
                    }
                }
                Err(_) => break Close::ServerError,
            },
            _ = shared.kick.notified() => break Close::Kicked,
            _ = stopped(&mut shutdown) => break Close::Shutdown,
        }
    }
}
