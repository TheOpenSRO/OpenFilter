//! The proxy end to end: real sockets on loopback, a stand-in for the game
//! server behind it. Nothing here is TrueSRO's server; the stand-in speaks
//! the framing and answers a login the way the real one's result is shaped.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openfilter_core::accounts::{AccountsConfig, FailurePolicy, Restriction};
use openfilter_core::chat::{Channel, ChatConfig, MuteKind};
use openfilter_core::gate::GateConfig;
use openfilter_core::gm::{GmConfig, GmLimit};
use openfilter_core::policy::{Action, OpcodeRule, Policy, StrikePolicy};
use openfilter_core::truesro::{
    PackManifest, OP_BOT_ANSWER, OP_BOT_HELLO, OP_CHAT_GLOBAL, OP_CHAT_SEND, OP_CLIENT_PACKS,
    OP_CLIENT_PACKS_REQUEST, OP_DEVICE_HELLO, OP_GATEWAY_LOGIN, OP_GATEWAY_LOGIN_ACK,
    OP_GM_COMMAND, OP_LOGIN, OP_LOGIN_RESULT, OP_START, OP_START_RESULT,
};
use openfilter_proxy::{serve, Hub, ListenerConfig, Mode};
use openfilter_wire::{Frame, FrameReader};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const WAIT: Duration = Duration::from_secs(5);
/// The stand-in echoes this opcode back as `ECHO_REPLY`.
const ECHO: u16 = 0x7777;
const ECHO_REPLY: u16 = 0xB777;

/// The stand-in server: records every byte it is sent, accepts either login
/// when its password is "hunter2", echoes `ECHO`.
struct Upstream {
    addr: SocketAddr,
    connections: Arc<AtomicUsize>,
    received: Arc<Mutex<Vec<u8>>>,
}

fn login_payload(name: &str, password: &str) -> Vec<u8> {
    let mut p = Vec::new();
    for s in [name, password] {
        p.extend_from_slice(&(s.len() as u16).to_le_bytes());
        p.extend_from_slice(s.as_bytes());
    }
    p
}

/// The login current clients send: content id, name, password, shard id.
fn gateway_login_payload(name: &str, password: &str) -> Vec<u8> {
    let mut p = vec![22u8];
    p.extend_from_slice(&login_payload(name, password));
    p.extend_from_slice(&64u16.to_le_bytes());
    p
}

/// A refused older login, in the words TrueSRO's server uses for a wrong
/// name or password.
fn wrong_password_result() -> Vec<u8> {
    let words = b"invalid username or password";
    let mut p = vec![0u8];
    p.extend_from_slice(&(words.len() as u16).to_le_bytes());
    p.extend_from_slice(words);
    p
}

async fn start_upstream(framed: bool) -> Upstream {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let connections = Arc::new(AtomicUsize::new(0));
    let received = Arc::new(Mutex::new(Vec::new()));
    let (conns, recv) = (Arc::clone(&connections), Arc::clone(&received));
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            conns.fetch_add(1, Ordering::SeqCst);
            let recv = Arc::clone(&recv);
            tokio::spawn(async move {
                let mut reader = FrameReader::new();
                let mut buf = [0u8; 4096];
                loop {
                    let n = match stream.read(&mut buf).await {
                        Ok(0) | Err(_) => return,
                        Ok(n) => n,
                    };
                    recv.lock().unwrap().extend_from_slice(&buf[..n]);
                    if !framed {
                        // Opaque stand-in: say the bytes back, reversed.
                        let mut back = buf[..n].to_vec();
                        back.reverse();
                        if stream.write_all(&back).await.is_err() {
                            return;
                        }
                        continue;
                    }
                    reader.push(&buf[..n]);
                    while let Ok(Some(frame)) = reader.next_frame() {
                        let reply = match frame.opcode() {
                            OP_LOGIN => {
                                let ok = frame.payload().ends_with(b"\x07\x00hunter2");
                                let payload = if ok {
                                    vec![1, 0, 0]
                                } else {
                                    wrong_password_result()
                                };
                                Some(Frame::new(OP_LOGIN_RESULT, &payload).unwrap())
                            }
                            OP_GATEWAY_LOGIN => {
                                // Accepted: token, an empty agent host, port 0.
                                // Refused: a wrong password, 1 of 3 attempts.
                                let ok =
                                    frame.payload().windows(9).any(|w| w == b"\x07\x00hunter2");
                                let payload: &[u8] = if ok {
                                    &[1, 7, 0, 0, 0, 0, 0, 0, 0]
                                } else {
                                    &[2, 1, 3, 0, 0, 0, 1, 0, 0, 0]
                                };
                                Some(Frame::new(OP_GATEWAY_LOGIN_ACK, payload).unwrap())
                            }
                            // A server that allows only the built-in bot:
                            // turning off is always accepted, turning on
                            // only for kind 3. An unreadable hello gets no
                            // answer.
                            OP_BOT_HELLO => match *frame.payload() {
                                [1, 1..=3, 0] | [1, 3, 1] => {
                                    Some(Frame::new(OP_BOT_ANSWER, &[1, 1, 2]).unwrap())
                                }
                                [1, 1..=2, 1] => {
                                    Some(Frame::new(OP_BOT_ANSWER, &[1, 3, 2]).unwrap())
                                }
                                _ => None,
                            },
                            ECHO => Some(Frame::new(ECHO_REPLY, frame.payload()).unwrap()),
                            // Any character enters the world.
                            OP_START => Some(Frame::new(OP_START_RESULT, &[1]).unwrap()),
                            _ => None,
                        };
                        if let Some(reply) = reply {
                            if stream.write_all(reply.as_bytes()).await.is_err() {
                                return;
                            }
                        }
                    }
                }
            });
        }
    });
    Upstream {
        addr,
        connections,
        received,
    }
}

struct Rig {
    hub: Arc<Hub>,
    addr: SocketAddr,
    upstream: Upstream,
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

fn listener_config(upstream: String, mode: Mode) -> ListenerConfig {
    ListenerConfig {
        name: "game".into(),
        upstream,
        mode,
        proxy_header: false,
        shared_links: 0,
        connect_timeout: Duration::from_secs(2),
        write_timeout: Duration::from_secs(2),
    }
}

async fn rig_with(policy: Policy, gate: GateConfig, mode: Mode, proxy_header: bool) -> Rig {
    policy.validate().unwrap();
    let upstream = start_upstream(mode == Mode::Truesro).await;
    let hub = Hub::new(policy, gate, None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (shutdown, rx) = watch::channel(false);
    let mut cfg = listener_config(upstream.addr.to_string(), mode);
    cfg.proxy_header = proxy_header;
    let task = tokio::spawn(serve(Arc::clone(&hub), cfg, listener, rx));
    Rig {
        hub,
        addr,
        upstream,
        shutdown,
        task,
    }
}

async fn rig(policy: Policy) -> Rig {
    rig_with(policy, GateConfig::default(), Mode::Truesro, false).await
}

/// A client's side of a connection through the filter.
struct Client {
    stream: TcpStream,
    reader: FrameReader,
}

impl Client {
    async fn connect(addr: SocketAddr) -> Client {
        Client {
            stream: TcpStream::connect(addr).await.unwrap(),
            reader: FrameReader::new(),
        }
    }

    async fn send(&mut self, opcode: u16, payload: &[u8]) {
        let frame = Frame::new(opcode, payload).unwrap();
        self.stream.write_all(frame.as_bytes()).await.unwrap();
    }

    /// The next frame, or `None` when the connection has been closed.
    async fn recv(&mut self) -> Option<Frame> {
        let mut buf = [0u8; 4096];
        loop {
            if let Some(frame) = self.reader.next_frame().unwrap() {
                return Some(frame);
            }
            let n = timeout(WAIT, self.stream.read(&mut buf))
                .await
                .expect("the filter sent nothing and did not close")
                .unwrap_or(0);
            if n == 0 {
                return None;
            }
            self.reader.push(&buf[..n]);
        }
    }

    async fn expect_closed(&mut self) {
        assert!(
            self.recv().await.is_none(),
            "expected the connection closed"
        );
    }
}

/// Waits until `check` holds.
async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !check() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for: {what}"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

fn drop_rule() -> OpcodeRule {
    OpcodeRule {
        action: Action::Drop,
        ..OpcodeRule::default()
    }
}

#[tokio::test]
async fn forwards_frames_byte_for_byte_both_ways() {
    let rig = rig(Policy::default()).await;
    let mut client = Client::connect(rig.addr).await;
    // A frame whose security bytes are not zero: they must arrive unchanged.
    let wire = [0x02, 0x00, 0x77, 0x77, 0xAA, 0xBB, 0x10, 0x20];
    client.stream.write_all(&wire).await.unwrap();
    let reply = client.recv().await.unwrap();
    assert_eq!(reply.opcode(), ECHO_REPLY);
    assert_eq!(reply.payload(), [0x10, 0x20]);
    assert_eq!(*rig.upstream.received.lock().unwrap(), wire);

    let stats = rig.hub.stats();
    assert_eq!(stats.client_frames, 1);
    assert_eq!(stats.forwarded_frames, 1);
    assert_eq!(stats.server_frames, 1);
    assert_eq!(stats.connections, 1);
    let ops = rig.hub.opcodes();
    assert!(ops.iter().any(|o| o.opcode == ECHO && o.from_client == 1));
    assert!(ops
        .iter()
        .any(|o| o.opcode == ECHO_REPLY && o.from_server == 1));
}

#[tokio::test]
async fn a_frame_split_across_writes_is_forwarded_whole() {
    let rig = rig(Policy::default()).await;
    let mut client = Client::connect(rig.addr).await;
    let frame = Frame::new(ECHO, &[9u8; 300]).unwrap();
    for piece in frame.as_bytes().chunks(7) {
        client.stream.write_all(piece).await.unwrap();
        client.stream.flush().await.unwrap();
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    let reply = client.recv().await.unwrap();
    assert_eq!(reply.payload(), [9u8; 300]);
    assert_eq!(*rig.upstream.received.lock().unwrap(), frame.as_bytes());
}

#[tokio::test]
async fn answers_the_packs_question_without_reaching_the_server() {
    let rig = rig(Policy {
        edge_packs: Some(PackManifest::default().encode().unwrap()),
        ..Policy::default()
    })
    .await;
    let mut client = Client::connect(rig.addr).await;
    client.send(OP_CLIENT_PACKS_REQUEST, &[]).await;
    let reply = client.recv().await.unwrap();
    assert_eq!(reply.opcode(), OP_CLIENT_PACKS);
    assert_eq!(reply.payload(), [1, 0, 0, 0, 0]);
    // Not logged in: the connection is ended after its answer.
    client.expect_closed().await;
    assert_eq!(rig.upstream.connections.load(Ordering::SeqCst), 0);
    assert_eq!(rig.hub.stats().answered, 1);
    let hub = Arc::clone(&rig.hub);
    eventually("the session to be released", || {
        hub.stats().connections == 0
    })
    .await;
    let events = rig.hub.recent_events(10);
    let closed = serde_json::to_value(events.last().unwrap()).unwrap();
    assert_eq!(closed["type"], "session_closed");
    assert_eq!(closed["reason"], "answered");
}

#[tokio::test]
async fn drops_a_refused_frame_and_forwards_the_rest() {
    let rig = rig(Policy {
        rules: HashMap::from([(0x00FD, drop_rule())]),
        ..Policy::default()
    })
    .await;
    let mut client = Client::connect(rig.addr).await;
    client.send(ECHO, &[1]).await;
    client.send(0x00FD, &[2]).await;
    client.send(ECHO, &[3]).await;
    assert_eq!(client.recv().await.unwrap().payload(), [1]);
    assert_eq!(client.recv().await.unwrap().payload(), [3]);
    let mut want = Frame::new(ECHO, &[1]).unwrap().as_bytes().to_vec();
    want.extend_from_slice(Frame::new(ECHO, &[3]).unwrap().as_bytes());
    assert_eq!(*rig.upstream.received.lock().unwrap(), want);

    let stats = rig.hub.stats();
    assert_eq!(stats.refused_frames, 1);
    assert_eq!(stats.violations["opcode_blocked"], 1);
    let sessions = rig.hub.sessions();
    assert_eq!(sessions.len(), 1);
    assert_eq!(sessions[0].violations, 1);
    assert_eq!(sessions[0].client_frames, 3);
}

#[tokio::test]
async fn a_strike_out_bans_the_address_and_the_ban_holds() {
    let rig = rig(Policy {
        rules: HashMap::from([(0x00FD, drop_rule())]),
        strikes: Some(StrikePolicy {
            limit: 2,
            window_ms: 60_000,
            ban_secs: 600,
        }),
        ..Policy::default()
    })
    .await;
    // A second connection from the same address is open when the ban lands.
    let mut bystander = Client::connect(rig.addr).await;
    bystander.send(ECHO, &[7]).await;
    assert!(bystander.recv().await.is_some());

    let mut client = Client::connect(rig.addr).await;
    client.send(0x00FD, &[]).await;
    client.send(0x00FD, &[]).await;
    client.expect_closed().await;
    bystander.expect_closed().await;

    let bans = rig.hub.bans();
    assert_eq!(bans.len(), 1);
    assert_eq!(bans[0].target.to_string(), "127.0.0.1");
    assert_eq!(bans[0].by, "auto");
    assert_eq!(
        bans[0].expires_unix,
        Some(bans[0].created_unix + 600),
        "a strike-out ban runs for the configured time"
    );

    // The address is now refused at the door.
    let mut again = Client::connect(rig.addr).await;
    again.expect_closed().await;
    assert_eq!(rig.hub.stats().rejected["banned"], 1);

    // Lifting the ban lets it back in.
    assert!(rig.hub.unban(&bans[0].target, "admin"));
    let mut back = Client::connect(rig.addr).await;
    back.send(ECHO, &[1]).await;
    assert!(back.recv().await.is_some());
}

#[tokio::test]
async fn a_strike_out_leaves_the_other_players_of_an_address_alone() {
    let rig = rig(Policy {
        rules: HashMap::from([(0x00FD, drop_rule())]),
        strikes: Some(StrikePolicy {
            limit: 2,
            window_ms: 60_000,
            ban_secs: 600,
        }),
        ..Policy::default()
    })
    .await;
    async fn player(rig: &Rig, name: &str) -> (Client, u8) {
        let mut c = Client::connect(rig.addr).await;
        c.send(OP_LOGIN, &login_payload(name, "hunter2")).await;
        let answer = c.recv().await.unwrap().payload()[0];
        (c, answer)
    }
    let (mut bystander, _) = player(&rig, "Quiet").await;
    let (mut flooder, _) = player(&rig, "Noisy").await;
    // One that never logged in, on the same address: ended, nobody banned.
    let mut nobody = Client::connect(rig.addr).await;
    nobody.send(0x00FD, &[]).await;
    nobody.send(0x00FD, &[]).await;
    nobody.expect_closed().await;
    assert!(rig.hub.bans().is_empty() && rig.hub.account_bans().is_empty());

    flooder.send(0x00FD, &[]).await;
    flooder.send(0x00FD, &[]).await;
    flooder.expect_closed().await;
    assert!(rig.hub.bans().is_empty(), "the address is not banned");
    let bans = rig.hub.account_bans();
    assert_eq!(bans.len(), 1);
    assert_eq!(
        (bans[0].account.as_str(), bans[0].by.as_str()),
        ("Noisy", "auto")
    );
    assert_eq!(bans[0].expires_unix, Some(bans[0].created_unix + 600));

    // The other player plays on; the banned account does not come back in.
    bystander.send(ECHO, &[7]).await;
    assert!(bystander.recv().await.is_some());
    assert_eq!(player(&rig, "Noisy").await.1, 0);

    // Alone on the address, a strike-out bans the address as before.
    drop(bystander);
    while rig.hub.accounts_online() > 0 {
        tokio::task::yield_now().await;
    }
    let (mut alone, _) = player(&rig, "Third").await;
    alone.send(0x00FD, &[]).await;
    alone.send(0x00FD, &[]).await;
    alone.expect_closed().await;
    assert_eq!(rig.hub.bans().len(), 1);
    assert_eq!(rig.hub.account_bans().len(), 1);
}

#[tokio::test]
async fn follows_a_login_into_the_session_list() {
    let rig = rig(Policy::default()).await;
    let mut client = Client::connect(rig.addr).await;
    client.send(OP_LOGIN, &login_payload("Pain", "wrong")).await;
    assert_eq!(client.recv().await.unwrap().payload()[0], 0);
    assert!(!rig.hub.sessions()[0].authenticated);

    client
        .send(OP_LOGIN, &login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(client.recv().await.unwrap().payload()[0], 1);
    let session = &rig.hub.sessions()[0];
    assert!(session.authenticated);
    assert_eq!(session.username.as_deref(), Some("Pain"));
    assert_eq!(rig.hub.stats().logins, 1);

    // Nothing the filter keeps or reports holds the password.
    let dump = format!(
        "{:?}{}",
        rig.hub.sessions(),
        serde_json::to_string(&rig.hub.recent_events(100)).unwrap()
    );
    assert!(dump.contains("Pain"));
    assert!(!dump.contains("hunter2"));
}

#[tokio::test]
async fn the_pre_login_list_holds_until_the_server_accepts_the_login() {
    let rig = rig(Policy {
        pre_auth_opcodes: Some(vec![OP_LOGIN]),
        ..Policy::default()
    })
    .await;
    let mut early = Client::connect(rig.addr).await;
    early.send(ECHO, &[1]).await;
    early.expect_closed().await;
    assert_eq!(rig.hub.stats().violations["pre_auth_opcode"], 1);
    assert_eq!(rig.upstream.connections.load(Ordering::SeqCst), 0);

    let mut client = Client::connect(rig.addr).await;
    client
        .send(OP_LOGIN, &login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(client.recv().await.unwrap().payload()[0], 1);
    client.send(ECHO, &[2]).await;
    assert_eq!(client.recv().await.unwrap().payload(), [2]);
}

#[tokio::test]
async fn an_operator_ends_a_connection() {
    let rig = rig(Policy::default()).await;
    let mut client = Client::connect(rig.addr).await;
    client.send(ECHO, &[1]).await;
    client.recv().await.unwrap();
    let id = rig.hub.sessions()[0].id;
    assert!(rig.hub.kick(id, "admin"));
    client.expect_closed().await;
    assert!(!rig.hub.kick(id + 1000, "admin"));
    let hub = Arc::clone(&rig.hub);
    eventually("the session to leave the list", || {
        hub.sessions().is_empty()
    })
    .await;
    let reasons: Vec<String> = rig
        .hub
        .recent_events(10)
        .iter()
        .map(|e| serde_json::to_value(e).unwrap())
        .filter(|v| v["type"] == "session_closed")
        .map(|v| v["reason"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(reasons, ["kicked"]);
}

#[tokio::test]
async fn the_gate_holds_an_address_to_its_limit() {
    let rig = rig_with(
        Policy::default(),
        GateConfig {
            max_per_ip: 1,
            ..GateConfig::default()
        },
        Mode::Truesro,
        false,
    )
    .await;
    let mut first = Client::connect(rig.addr).await;
    first.send(ECHO, &[1]).await;
    first.recv().await.unwrap();
    let mut second = Client::connect(rig.addr).await;
    second.expect_closed().await;
    assert_eq!(rig.hub.stats().rejected["too_many_from_address"], 1);
    // When the first leaves, the address may connect again.
    drop(first);
    let hub = Arc::clone(&rig.hub);
    eventually("the first session to be released", || {
        hub.stats().connections == 0
    })
    .await;
    let mut third = Client::connect(rig.addr).await;
    third.send(ECHO, &[3]).await;
    assert_eq!(third.recv().await.unwrap().payload(), [3]);
}

#[tokio::test]
async fn opaque_mode_relays_bytes_it_does_not_read() {
    let rig = rig_with(
        Policy::default(),
        GateConfig::default(),
        Mode::Opaque,
        false,
    )
    .await;
    let mut stream = TcpStream::connect(rig.addr).await.unwrap();
    // Not a frame the filter could read: the length's top bit is set.
    let bytes = [0x00, 0x80, 0x00, 0x50, 0x01, 0x02, 0x03];
    stream.write_all(&bytes).await.unwrap();
    let mut back = [0u8; 7];
    timeout(WAIT, stream.read_exact(&mut back))
        .await
        .unwrap()
        .unwrap();
    let mut want = bytes;
    want.reverse();
    assert_eq!(back, want);
    assert_eq!(*rig.upstream.received.lock().unwrap(), bytes);
    // The gate still applies: a ban ends it.
    rig.hub
        .ban("127.0.0.1".parse().unwrap(), "test", "admin", Some(60));
    let n = timeout(WAIT, stream.read(&mut back))
        .await
        .unwrap()
        .unwrap_or(0);
    assert_eq!(n, 0);
}

#[tokio::test]
async fn framed_mode_ends_a_connection_it_cannot_read() {
    let rig = rig(Policy::default()).await;
    let mut client = Client::connect(rig.addr).await;
    client
        .stream
        .write_all(&[0x00, 0x80, 0x00, 0x50, 0x00, 0x00])
        .await
        .unwrap();
    client.expect_closed().await;
    assert_eq!(rig.upstream.connections.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn sends_the_proxy_header_first_when_asked() {
    let rig = rig_with(
        Policy::default(),
        GateConfig::default(),
        Mode::Truesro,
        true,
    )
    .await;
    let mut client = Client::connect(rig.addr).await;
    let local = client.stream.local_addr().unwrap();
    client.send(ECHO, &[5]).await;
    // The stand-in cannot read the header as a frame, so nothing comes back;
    // what it received is what matters.
    let received = Arc::clone(&rig.upstream.received);
    let frame = Frame::new(ECHO, &[5]).unwrap();
    let want_len = 28 + frame.wire_len();
    eventually("the header and the frame to arrive", || {
        received.lock().unwrap().len() >= want_len
    })
    .await;
    let got = rig.upstream.received.lock().unwrap().clone();
    let header = openfilter_proxy::proxyproto::v2_header(local, rig.addr);
    assert_eq!(&got[..28], &header[..]);
    assert_eq!(&got[28..], frame.as_bytes());
}

#[tokio::test]
async fn a_server_that_is_down_ends_the_connection() {
    let rig = rig(Policy::default()).await;
    // Point a second listener at a port nothing listens on.
    let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let dead_addr = dead.local_addr().unwrap();
    drop(dead);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (_tx, rx) = watch::channel(false);
    tokio::spawn(serve(
        Arc::clone(&rig.hub),
        listener_config(dead_addr.to_string(), Mode::Truesro),
        listener,
        rx,
    ));
    let mut client = Client::connect(addr).await;
    client.send(ECHO, &[1]).await;
    client.expect_closed().await;
    assert_eq!(rig.hub.stats().upstream_failures, 1);
}

#[tokio::test]
async fn a_reload_applies_to_an_open_connection() {
    let rig = rig(Policy::default()).await;
    let mut client = Client::connect(rig.addr).await;
    client.send(ECHO, &[1]).await;
    assert_eq!(client.recv().await.unwrap().payload(), [1]);
    rig.hub.reload(
        Policy {
            rules: HashMap::from([(
                ECHO,
                OpcodeRule {
                    action: Action::Disconnect,
                    ..OpcodeRule::default()
                },
            )]),
            ..Policy::default()
        },
        GateConfig::default(),
        "admin",
    );
    client.send(ECHO, &[2]).await;
    client.expect_closed().await;
}

#[tokio::test]
async fn a_connection_that_never_logs_in_is_ended() {
    let rig = rig(Policy {
        pre_auth_timeout_ms: Some(150),
        ..Policy::default()
    })
    .await;
    let mut client = Client::connect(rig.addr).await;
    client.expect_closed().await;
    assert_eq!(rig.hub.stats().violations["pre_auth_timeout"], 1);
}

#[tokio::test]
async fn an_oversized_frame_is_refused_at_its_header() {
    let rig = rig(Policy {
        max_payload: 10,
        ..Policy::default()
    })
    .await;
    let mut client = Client::connect(rig.addr).await;
    // Only the header of a 100-byte frame: the rest never comes.
    client
        .stream
        .write_all(&[100, 0, 0x77, 0x77, 0, 0])
        .await
        .unwrap();
    client.expect_closed().await;
    assert_eq!(rig.hub.stats().violations["payload_too_large"], 1);
}

#[tokio::test]
async fn shutdown_ends_the_sessions_and_the_listener() {
    let rig = rig(Policy::default()).await;
    let mut client = Client::connect(rig.addr).await;
    client.send(ECHO, &[1]).await;
    client.recv().await.unwrap();
    rig.shutdown.send(true).unwrap();
    client.expect_closed().await;
    timeout(WAIT, rig.task).await.unwrap().unwrap();
    assert_eq!(rig.hub.stats().connections, 0);
}

#[tokio::test]
async fn bans_are_written_and_read_back() {
    let dir = std::env::temp_dir().join(format!("openfilter-e2e-bans-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("bans.json");
    {
        let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path.clone())).unwrap();
        hub.ban("203.0.113.0/24".parse().unwrap(), "range", "admin", None);
        hub.ban(
            "203.0.114.1".parse().unwrap(),
            "short",
            "admin",
            Some(3_600),
        );
        hub.housekeeping();
    }
    let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path)).unwrap();
    let targets: Vec<String> = hub.bans().iter().map(|b| b.target.to_string()).collect();
    assert_eq!(targets.len(), 2);
    assert!(targets.contains(&"203.0.113.0/24".to_string()));
    assert!(targets.contains(&"203.0.114.1".to_string()));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The reason of the newest `session_closed` event.
fn last_close_reason(hub: &Hub) -> Option<String> {
    hub.recent_events(100).iter().rev().find_map(|e| {
        let v = serde_json::to_value(e).unwrap();
        (v["type"] == "session_closed").then(|| v["reason"].as_str().unwrap().to_string())
    })
}

async fn released(hub: &Arc<Hub>) {
    let hub = Arc::clone(hub);
    eventually("every session to be released", move || {
        hub.stats().connections == 0
    })
    .await;
}

#[tokio::test]
async fn a_banned_account_is_told_so_and_never_reaches_the_server() {
    let rig = rig(Policy::default()).await;
    rig.hub.ban_account("pain", "botting", "owner", None);

    // The older login is answered in words.
    let mut client = Client::connect(rig.addr).await;
    client
        .send(OP_LOGIN, &login_payload("Pain", "hunter2"))
        .await;
    let answer = client.recv().await.unwrap();
    assert_eq!(answer.opcode(), OP_LOGIN_RESULT);
    assert_eq!(answer.payload()[0], 0);
    assert_eq!(&answer.payload()[3..], b"account blocked: botting");
    client.expect_closed().await;

    // The current login is answered with the server's own "blocked" answer.
    let mut client = Client::connect(rig.addr).await;
    client
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("PAIN", "hunter2"))
        .await;
    let answer = client.recv().await.unwrap();
    assert_eq!(answer.opcode(), OP_GATEWAY_LOGIN_ACK);
    assert_eq!(&answer.payload()[..3], [2, 2, 1]);
    client.expect_closed().await;

    released(&rig.hub).await;
    assert_eq!(rig.upstream.connections.load(Ordering::SeqCst), 0);
    assert!(rig.upstream.received.lock().unwrap().is_empty());
    let stats = rig.hub.stats();
    assert_eq!(stats.login_refusals, 2);
    assert_eq!(stats.logins, 0);
    assert_eq!(stats.forwarded_frames, 0);
    let hub = Arc::clone(&rig.hub);
    eventually(
        "the refusal to be the reason the session closed",
        move || last_close_reason(&hub).as_deref() == Some("account_banned"),
    )
    .await;

    // Lifted, the same login goes through.
    assert!(rig.hub.unban_account("Pain", "owner"));
    assert!(!rig.hub.unban_account("Pain", "owner"));
    let mut client = Client::connect(rig.addr).await;
    client
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(client.recv().await.unwrap().payload()[0], 1);
    assert_eq!(rig.hub.sessions()[0].username.as_deref(), Some("Pain"));
}

#[tokio::test]
async fn banning_an_account_ends_the_connections_logged_in_as_it() {
    let rig = rig(Policy::default()).await;
    let mut pain = Client::connect(rig.addr).await;
    pain.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    pain.recv().await.unwrap();
    let mut konan = Client::connect(rig.addr).await;
    konan
        .send(OP_LOGIN, &login_payload("Konan", "hunter2"))
        .await;
    konan.recv().await.unwrap();
    assert_eq!(rig.hub.stats().accounts, 2);

    let ban = rig.hub.ban_account("PAIN", "rmt", "owner", Some(3_600));
    assert_eq!(ban.expires_unix, Some(ban.created_unix + 3_600));
    pain.expect_closed().await;
    // The other account is left alone.
    konan.send(ECHO, &[1]).await;
    assert_eq!(konan.recv().await.unwrap().opcode(), ECHO_REPLY);
    let hub = Arc::clone(&rig.hub);
    eventually("the banned session to be released", move || {
        last_close_reason(&hub).as_deref() == Some("banned")
    })
    .await;
    assert_eq!(rig.hub.stats().accounts, 1);
    assert_eq!(rig.hub.account_bans().len(), 1);
}

#[tokio::test]
async fn an_account_logs_in_on_no_more_connections_than_allowed() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_accounts(AccountsConfig {
        max_sessions: 1,
        ..AccountsConfig::default()
    });
    let mut first = Client::connect(rig.addr).await;
    first
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(first.recv().await.unwrap().payload()[0], 1);

    let mut second = Client::connect(rig.addr).await;
    second
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("pain", "hunter2"))
        .await;
    // The server's own "already connected".
    assert_eq!(second.recv().await.unwrap().payload(), [2, 3]);
    second.expect_closed().await;
    assert_eq!(rig.upstream.connections.load(Ordering::SeqCst), 1);

    // Once the first has gone, the account may log in again.
    drop(first);
    released(&rig.hub).await;
    assert_eq!(rig.hub.accounts_online(), 0);
    let mut third = Client::connect(rig.addr).await;
    third
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(third.recv().await.unwrap().payload()[0], 1);
}

#[tokio::test]
async fn an_address_logs_in_no_more_accounts_than_allowed() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_accounts(AccountsConfig {
        max_per_ip: 1,
        ..AccountsConfig::default()
    });
    let mut pain = Client::connect(rig.addr).await;
    pain.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    assert_eq!(pain.recv().await.unwrap().payload()[0], 1);

    let mut konan = Client::connect(rig.addr).await;
    konan
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Konan", "hunter2"))
        .await;
    // The server's own "too many from this address".
    assert_eq!(konan.recv().await.unwrap().payload(), [2, 8]);
    konan.expect_closed().await;

    // The same account again is not another account.
    let mut again = Client::connect(rig.addr).await;
    again
        .send(OP_LOGIN, &login_payload("pain", "hunter2"))
        .await;
    assert_eq!(again.recv().await.unwrap().payload()[0], 1);
    assert_eq!(rig.hub.stats().login_refusals, 1);
}

#[tokio::test]
async fn a_restricted_account_is_refused_from_another_address() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_accounts(AccountsConfig {
        restricted: vec![Restriction {
            accounts: vec!["gm".into()],
            allow: vec!["203.0.113.0/24".parse().unwrap()],
        }],
        ..AccountsConfig::default()
    });
    let mut client = Client::connect(rig.addr).await;
    client
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("GM", "hunter2"))
        .await;
    // The generic failure: it does not say the account is special.
    assert_eq!(client.recv().await.unwrap().payload(), [2, 6]);
    client.expect_closed().await;
    assert_eq!(rig.upstream.connections.load(Ordering::SeqCst), 0);

    let mut player = Client::connect(rig.addr).await;
    player
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(player.recv().await.unwrap().payload()[0], 1);
}

#[tokio::test]
async fn wrong_passwords_ban_the_address() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_accounts(AccountsConfig {
        login_failures: Some(FailurePolicy {
            limit: 3,
            window_secs: 600,
            ban_secs: 900,
        }),
        ..AccountsConfig::default()
    });
    let mut client = Client::connect(rig.addr).await;
    // One of each login, both refused for the password; the refusals are
    // passed on to the client as the server sent them.
    client
        .send(OP_LOGIN, &login_payload("Pain", "guess1"))
        .await;
    assert_eq!(
        client.recv().await.unwrap().payload(),
        wrong_password_result()
    );
    client
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Pain", "guess2"))
        .await;
    assert_eq!(client.recv().await.unwrap().payload()[..2], [2, 1]);
    assert!(rig.hub.bans().is_empty());
    assert_eq!(rig.hub.stats().login_failures, 2);

    client
        .send(OP_LOGIN, &login_payload("Pain", "guess3"))
        .await;
    // The third reaches the limit: the address is banned and the connection
    // ended, with or without the server's answer delivered first.
    while client.recv().await.is_some() {}
    let bans = rig.hub.bans();
    assert_eq!(bans.len(), 1);
    assert_eq!(bans[0].target.to_string(), "127.0.0.1");
    assert_eq!(bans[0].by, "auto");
    assert_eq!(bans[0].reason, "wrong passwords");
    assert_eq!(bans[0].expires_unix, Some(bans[0].created_unix + 900));
    assert_eq!(rig.hub.stats().login_failures, 3);

    // And is not let in again.
    let mut again = Client::connect(rig.addr).await;
    again.expect_closed().await;
    assert_eq!(rig.hub.stats().rejected["banned"], 1);
    let failed = rig
        .hub
        .recent_events(100)
        .iter()
        .filter(|e| serde_json::to_value(e).unwrap()["type"] == "login_failed")
        .count();
    assert_eq!(failed, 3);
}

#[tokio::test]
async fn a_trusted_address_is_not_banned_for_wrong_passwords() {
    let gate = GateConfig {
        allow: vec!["127.0.0.1".parse().unwrap()],
        ..GateConfig::default()
    };
    let rig = rig_with(Policy::default(), gate, Mode::Truesro, false).await;
    rig.hub.set_accounts(AccountsConfig {
        login_failures: Some(FailurePolicy {
            limit: 1,
            window_secs: 600,
            ban_secs: 900,
        }),
        ..AccountsConfig::default()
    });
    let mut client = Client::connect(rig.addr).await;
    client.send(OP_LOGIN, &login_payload("Pain", "guess")).await;
    client.recv().await.unwrap();
    client.send(ECHO, &[1]).await;
    assert_eq!(client.recv().await.unwrap().opcode(), ECHO_REPLY);
    assert!(rig.hub.bans().is_empty());
    assert_eq!(rig.hub.stats().login_failures, 1);
}

#[tokio::test]
async fn maintenance_keeps_players_out_and_staff_in() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_accounts(AccountsConfig {
        maintenance_accounts: vec!["GM".into()],
        ..AccountsConfig::default()
    });
    let mut player = Client::connect(rig.addr).await;
    player
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(player.recv().await.unwrap().payload()[0], 1);
    let mut staff = Client::connect(rig.addr).await;
    staff
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("gm", "hunter2"))
        .await;
    assert_eq!(staff.recv().await.unwrap().payload()[0], 1);
    assert_eq!(
        rig.hub
            .accounts()
            .iter()
            .map(|a| a.account.as_str())
            .collect::<Vec<_>>(),
        ["gm", "Pain"]
    );

    // Turned on with kick: the player is ended, the staff member is not.
    assert_eq!(rig.hub.set_maintenance(true, "patch", "owner", true), 1);
    player.expect_closed().await;
    staff.send(ECHO, &[1]).await;
    assert_eq!(staff.recv().await.unwrap().opcode(), ECHO_REPLY);
    let hub = Arc::clone(&rig.hub);
    eventually("the player's session to close for maintenance", move || {
        last_close_reason(&hub).as_deref() == Some("maintenance")
    })
    .await;

    // A player's login is answered as a server under inspection answers.
    let mut player = Client::connect(rig.addr).await;
    player
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(player.recv().await.unwrap().payload(), [2, 2, 2]);
    player.expect_closed().await;
    let mut player = Client::connect(rig.addr).await;
    player
        .send(OP_LOGIN, &login_payload("Pain", "hunter2"))
        .await;
    let answer = player.recv().await.unwrap();
    assert_eq!(answer.payload()[0], 0);
    assert!(answer.payload()[3..].starts_with(b"Cannot connect to the server"));
    // Staff still log in.
    let mut staff2 = Client::connect(rig.addr).await;
    staff2
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("GM", "hunter2"))
        .await;
    assert_eq!(staff2.recv().await.unwrap().payload()[0], 1);

    // Off again, players come back.
    assert_eq!(rig.hub.set_maintenance(false, "", "owner", false), 0);
    assert!(rig.hub.maintenance().is_none());
    let mut player = Client::connect(rig.addr).await;
    player
        .send(OP_GATEWAY_LOGIN, &gateway_login_payload("Pain", "hunter2"))
        .await;
    assert_eq!(player.recv().await.unwrap().payload()[0], 1);
}

#[tokio::test]
async fn an_account_is_kicked_from_every_connection_it_holds() {
    let rig = rig(Policy::default()).await;
    let mut one = Client::connect(rig.addr).await;
    one.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    one.recv().await.unwrap();
    let mut two = Client::connect(rig.addr).await;
    two.send(OP_LOGIN, &login_payload("pain", "hunter2")).await;
    two.recv().await.unwrap();
    let mut other = Client::connect(rig.addr).await;
    other
        .send(OP_LOGIN, &login_payload("Konan", "hunter2"))
        .await;
    other.recv().await.unwrap();

    let listed = rig.hub.accounts();
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[1].sessions.len(), 2);
    assert_eq!(listed[1].addresses.len(), 1);

    assert_eq!(rig.hub.kick_account("PAIN", "owner"), 2);
    one.expect_closed().await;
    two.expect_closed().await;
    other.send(ECHO, &[1]).await;
    assert_eq!(other.recv().await.unwrap().opcode(), ECHO_REPLY);
    assert_eq!(rig.hub.kick_account("PAIN", "owner"), 0);
}

fn one_string(s: &str) -> Vec<u8> {
    let mut p = (s.len() as u16).to_le_bytes().to_vec();
    p.extend_from_slice(s.as_bytes());
    p
}

/// A chat line of type `kind` as a client sends it.
fn chat_payload(kind: u8, target: &str, text: &str) -> Vec<u8> {
    let mut p = vec![kind, 0];
    p.extend(one_string(target));
    p.extend(one_string(text));
    p
}

#[tokio::test]
async fn skill_and_job_requests_are_the_game_servers_to_judge() {
    // The game server blocks skills, items and jobs itself, and answers the
    // player; the filter passes the requests on as they are.
    const OP_USE_SKILL: u16 = 0x0072;
    const OP_JOB_JOIN: u16 = 0x70E1;
    let rig = rig(Policy::default()).await;
    let mut skill = one_string("Nagato");
    skill.extend(0x0011_2233_4455_6677i64.to_le_bytes());
    skill.extend(9i64.to_le_bytes());
    let mut join = 0xA1B2_C3D4u32.to_le_bytes().to_vec();
    join.push(2);
    let mut c = Client::connect(rig.addr).await;
    c.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    c.recv().await.unwrap();
    c.send(OP_USE_SKILL, &skill).await;
    c.send(OP_JOB_JOIN, &join).await;
    c.send(ECHO, &[1]).await;
    assert_eq!(c.recv().await.unwrap().opcode(), ECHO_REPLY);

    let sent = rig.upstream.received.lock().unwrap().clone();
    let count = |bytes: &[u8]| sent.windows(bytes.len()).filter(|w| *w == bytes).count();
    assert_eq!(count(&skill), 1);
    assert_eq!(count(&join), 1);
}

#[tokio::test]
async fn repeated_lines_and_web_addresses_are_dropped() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_chat(ChatConfig {
        log: true,
        repeat: Some(openfilter_core::chat::Repeat {
            limit: 2,
            window_secs: 600,
        }),
        block_links: true,
        allowed_links: vec!["example.org".into()],
        ..ChatConfig::default()
    });
    let mut c = Client::connect(rig.addr).await;
    c.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    c.recv().await.unwrap();
    for text in [
        "WTS sword",
        "wts SWORD",
        "WTS sword",
        "cheap silk at silkshop.com",
        "rules are on example.org/rules",
        "WTS bow",
    ] {
        c.send(OP_CHAT_SEND, &chat_payload(0x01, "", text)).await;
    }
    c.send(ECHO, &[1]).await;
    assert_eq!(c.recv().await.unwrap().opcode(), ECHO_REPLY);

    let lines = rig.hub.recent_chat(10);
    let refused: Vec<_> = lines.iter().map(|l| l.refused).collect();
    assert_eq!(
        refused,
        [
            None,
            None,
            Some("chat_repeat"),
            Some("chat_link"),
            None,
            None
        ],
        "{lines:?}"
    );
    let sent = rig.upstream.received.lock().unwrap().clone();
    let count = |text: &str| {
        sent.windows(text.len())
            .filter(|w| *w == text.as_bytes())
            .count()
    };
    assert_eq!(count("WTS sword"), 1);
    assert_eq!(count("wts SWORD"), 1);
    assert_eq!(count("silkshop.com"), 0);
    assert_eq!(count("example.org/rules"), 1);
    assert_eq!(count("WTS bow"), 1);

    // Another connection has its own count of the same line.
    let mut d = Client::connect(rig.addr).await;
    d.send(OP_LOGIN, &login_payload("Konan", "hunter2")).await;
    d.recv().await.unwrap();
    d.send(OP_CHAT_SEND, &chat_payload(0x01, "", "WTS sword"))
        .await;
    d.send(ECHO, &[1]).await;
    assert_eq!(d.recv().await.unwrap().opcode(), ECHO_REPLY);
    assert_eq!(rig.hub.recent_chat(1)[0].refused, None);
}

#[tokio::test]
async fn the_chat_games_hear_the_public_chat_even_when_it_is_not_logged() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_chat(ChatConfig {
        log: false,
        blocked_words: vec!["gold4sale".into()],
        ..ChatConfig::default()
    });
    let mut said = rig.hub.subscribe_said();
    let mut c = Client::connect(rig.addr).await;
    c.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    c.recv().await.unwrap();
    for (kind, target, text) in [
        (0x01, "", "the great wall"),
        (0x02, "Konan", "a whisper"),
        (0x04, "", "a party line"),
        (0x01, "", "gold4sale cheap"),
        (0x01, "", "four"),
    ] {
        c.send(OP_CHAT_SEND, &chat_payload(kind, target, text))
            .await;
    }
    c.send(ECHO, &[1]).await;
    assert_eq!(c.recv().await.unwrap().opcode(), ECHO_REPLY);

    assert!(rig.hub.recent_chat(10).is_empty(), "the log is off");
    let mut heard = Vec::new();
    while let Ok(line) = said.try_recv() {
        assert_eq!(line.seq, 0);
        assert_eq!(line.account.as_deref(), Some("Pain"));
        heard.push(line.text);
    }
    assert_eq!(
        heard,
        ["the great wall", "four"],
        "not a whisper, a party line or a dropped line"
    );
}

#[tokio::test]
async fn chat_is_logged_filtered_and_muted_by_character() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_chat(ChatConfig {
        log: true,
        blocked_words: vec!["gold4sale".into()],
        ..ChatConfig::default()
    });
    let mut c = Client::connect(rig.addr).await;
    c.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    c.recv().await.unwrap();
    c.send(OP_START, &one_string("Nagato")).await;
    assert_eq!(c.recv().await.unwrap().opcode(), OP_START_RESULT);
    let hub = Arc::clone(&rig.hub);
    eventually("the character to be known", move || {
        hub.sessions()
            .iter()
            .any(|s| s.character.as_deref() == Some("Nagato"))
    })
    .await;
    assert!(rig.hub.recent_events(50).iter().any(|e| {
        let v = serde_json::to_value(e).unwrap();
        v["type"] == "character_entered" && v["character"] == "Nagato" && v["username"] == "Pain"
    }));

    let reached = |rig: &Rig, text: &str| {
        let bytes = rig.upstream.received.lock().unwrap();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    };
    // An echo after each line shows the filter has dealt with the line.
    async fn settle(c: &mut Client) {
        c.send(ECHO, &[1]).await;
        assert_eq!(c.recv().await.unwrap().opcode(), ECHO_REPLY);
    }

    c.send(OP_CHAT_SEND, &chat_payload(0x01, "", "hello world"))
        .await;
    c.send(OP_CHAT_SEND, &chat_payload(0x01, "", "buy GOLD4SALE now"))
        .await;
    // A whisper goes on, and is not logged: private chat was not asked for.
    c.send(OP_CHAT_SEND, &chat_payload(0x02, "Konan", "psst secret"))
        .await;
    let mut global = 3i64.to_le_bytes().to_vec();
    global.extend(one_string("wts sword"));
    c.send(OP_CHAT_GLOBAL, &global).await;
    settle(&mut c).await;
    assert!(reached(&rig, "hello world"));
    assert!(!reached(&rig, "GOLD4SALE"));
    assert!(reached(&rig, "psst secret"));
    assert!(reached(&rig, "wts sword"));

    let lines = rig.hub.recent_chat(10);
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0].text, "hello world");
    assert_eq!(lines[0].account.as_deref(), Some("Pain"));
    assert_eq!(lines[0].character.as_deref(), Some("Nagato"));
    assert_eq!(lines[0].channel, Channel::All);
    assert_eq!(lines[0].refused, None);
    assert_eq!(lines[1].refused, Some("chat_word"));
    assert_eq!(lines[2].channel, Channel::Global);
    assert_eq!(rig.hub.chat_after(lines[1].seq, 10).len(), 1);

    // Muted by character: nothing it says goes on, and it stays connected.
    rig.hub
        .mute(MuteKind::Character, "nagato", "spam", "owner", Some(600))
        .unwrap();
    c.send(OP_CHAT_SEND, &chat_payload(0x01, "", "can you hear me"))
        .await;
    settle(&mut c).await;
    assert!(!reached(&rig, "can you hear me"));
    assert_eq!(rig.hub.recent_chat(1)[0].refused, Some("chat_muted"));
    assert!(rig.hub.unmute(MuteKind::Character, "Nagato", "owner"));
    c.send(OP_CHAT_SEND, &chat_payload(0x01, "", "back again"))
        .await;
    settle(&mut c).await;
    assert!(reached(&rig, "back again"));

    let stats = rig.hub.stats();
    assert_eq!(stats.chat_lines, 6);
    assert_eq!(stats.chat_refused, 2);

    // A frame that is not chat's shape is the server's to refuse.
    c.send(OP_CHAT_SEND, &[1]).await;
    settle(&mut c).await;
    assert_eq!(rig.hub.stats().chat_lines, 6);

    assert_eq!(rig.hub.kick_character("NAGATO", "owner"), 1);
    c.expect_closed().await;
}

#[tokio::test]
async fn the_device_hello_goes_through_before_login() {
    let rig = rig(Policy::default()).await;
    let mut c = Client::connect(rig.addr).await;
    let mut hello = vec![1u8];
    hello.extend_from_slice(&[0xD7; 32]);
    c.send(OP_DEVICE_HELLO, &hello).await;
    c.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    assert_eq!(c.recv().await.unwrap().opcode(), OP_LOGIN_RESULT);
    let sent = rig.upstream.received.lock().unwrap().clone();
    assert!(sent.windows(32).any(|w| w == [0xD7; 32]));
    assert_eq!(rig.hub.stats().refused_frames, 0);

    // The connection is known by the id's tag, and by no more of it.
    let sessions = rig.hub.sessions();
    assert_eq!(sessions[0].device.as_deref(), Some("d7d7d7d7d7d7"));
    let events = serde_json::to_string(&rig.hub.recent_events(50)).unwrap();
    assert!(events.contains(r#""device":"d7d7d7d7d7d7""#), "{events}");
    assert!(!events.contains("d7d7d7d7d7d7d7"));

    // A hello after the login changes nothing, as on the server.
    let mut late = vec![1u8];
    late.extend_from_slice(&[0xE1; 32]);
    c.send(OP_DEVICE_HELLO, &late).await;
    c.send(ECHO, &[1]).await;
    assert_eq!(c.recv().await.unwrap().opcode(), ECHO_REPLY);
    assert_eq!(
        rig.hub.sessions()[0].device.as_deref(),
        Some("d7d7d7d7d7d7")
    );

    // A client that sends none has none.
    let mut old = Client::connect(rig.addr).await;
    old.send(OP_LOGIN, &login_payload("Konan", "hunter2")).await;
    old.recv().await.unwrap();
    assert!(rig
        .hub
        .sessions()
        .iter()
        .any(|s| s.username.as_deref() == Some("Konan") && s.device.is_none()));
}

#[tokio::test]
async fn players_are_remembered_by_address_pc_and_character() {
    let rig = rig(Policy::default()).await;
    // Not asked for: nothing is remembered.
    let mut first = Client::connect(rig.addr).await;
    first
        .send(OP_LOGIN, &login_payload("Early", "hunter2"))
        .await;
    first.recv().await.unwrap();
    assert!(rig.hub.record("Early").is_none());

    rig.hub.set_records(Some(30));
    let hello = |byte: u8| {
        let mut hello = vec![1u8];
        hello.extend_from_slice(&[byte; 32]);
        hello
    };
    let mut c = Client::connect(rig.addr).await;
    c.send(OP_DEVICE_HELLO, &hello(0xD7)).await;
    c.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    c.recv().await.unwrap();
    c.send(OP_START, &one_string("Nagato")).await;
    assert_eq!(c.recv().await.unwrap().opcode(), OP_START_RESULT);
    let mut mule = Client::connect(rig.addr).await;
    mule.send(OP_DEVICE_HELLO, &hello(0xD7)).await;
    mule.send(OP_LOGIN, &login_payload("Mule_A", "hunter2"))
        .await;
    mule.recv().await.unwrap();
    let hub = Arc::clone(&rig.hub);
    eventually("the character to be remembered", move || {
        hub.record("pain").is_some_and(|r| !r.characters.is_empty())
    })
    .await;

    let pain = rig.hub.record("PAIN").unwrap();
    assert_eq!(pain.account, "Pain");
    assert_eq!(pain.logins, 1);
    assert_eq!(pain.addresses[0].value, "127.0.0.1");
    assert_eq!(
        pain.devices[0].value, "d7d7d7d7d7d7",
        "the tag, never the whole id"
    );
    assert_eq!(pain.characters[0].value, "Nagato");
    let alts = rig.hub.alts("Pain");
    assert_eq!(alts.len(), 1);
    assert_eq!(alts[0].account, "Mule_A");
    assert_eq!(alts[0].devices, ["d7d7d7d7d7d7"]);
    let (found, total) = rig.hub.search_records("nagato", 10);
    assert_eq!((found.len(), total), (1, 2));
    assert_eq!(found[0].characters, ["Nagato"]);
}

#[tokio::test]
async fn the_bot_hello_goes_through_before_login() {
    let rig = rig(Policy::default()).await;
    let mut c = Client::connect(rig.addr).await;
    let mut hello = vec![1u8];
    hello.extend_from_slice(&[0xD7; 32]);
    c.send(OP_DEVICE_HELLO, &hello).await;
    // An external bot turning on, as TrueSRO's document writes it.
    c.send(OP_BOT_HELLO, &[1, 1, 1]).await;
    c.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    // The server's answer reaches the client as it was sent, then the login's.
    let answer = c.recv().await.unwrap();
    assert_eq!(answer.opcode(), OP_BOT_ANSWER);
    assert_eq!(answer.payload(), &[1, 3, 2]);
    assert_eq!(c.recv().await.unwrap().opcode(), OP_LOGIN_RESULT);
    assert_eq!(rig.hub.stats().refused_frames, 0);
    assert!(rig.hub.sessions()[0].username.is_some());
}

#[tokio::test]
async fn a_connection_is_a_bot_once_the_server_accepts_it() {
    let rig = rig(Policy::default()).await;
    let mut c = Client::connect(rig.addr).await;
    c.send(OP_LOGIN, &login_payload("Pain", "hunter2")).await;
    assert_eq!(c.recv().await.unwrap().opcode(), OP_LOGIN_RESULT);
    assert_eq!(rig.hub.sessions()[0].bot, None);
    let bot_events = |rig: &Rig| -> Vec<serde_json::Value> {
        rig.hub
            .recent_events(100)
            .iter()
            .map(|e| serde_json::to_value(e).unwrap())
            .filter(|v| v["type"] == "bot_declared")
            .collect()
    };

    // A program beside the client: this server refuses it, so it is no bot.
    c.send(OP_BOT_HELLO, &[1, 2, 1]).await;
    assert_eq!(c.recv().await.unwrap().payload(), &[1, 3, 2]);
    assert_eq!(rig.hub.sessions()[0].bot, None);

    // The built-in bot is accepted.
    c.send(OP_BOT_HELLO, &[1, 3, 1]).await;
    assert_eq!(c.recv().await.unwrap().payload(), &[1, 1, 2]);
    let listed = serde_json::to_value(rig.hub.sessions()).unwrap();
    assert_eq!(listed[0]["bot"], "builtin");

    // A hello the server cannot read is sent on and changes nothing.
    c.send(OP_BOT_HELLO, &[7, 3, 0]).await;
    c.send(ECHO, &[1]).await;
    assert_eq!(c.recv().await.unwrap().opcode(), ECHO_REPLY);
    assert_eq!(
        serde_json::to_value(rig.hub.sessions()).unwrap()[0]["bot"],
        "builtin"
    );

    // Turned off.
    c.send(OP_BOT_HELLO, &[1, 3, 0]).await;
    assert_eq!(c.recv().await.unwrap().payload(), &[1, 1, 2]);
    assert_eq!(rig.hub.sessions()[0].bot, None);

    let events = bot_events(&rig);
    assert_eq!(events.len(), 3, "{events:?}");
    assert_eq!(events[0]["kind"], "beside-client");
    assert_eq!(events[0]["verdict"], "builtin_only");
    assert_eq!(events[0]["username"], "Pain");
    assert_eq!(events[1]["verdict"], "accepted");
    assert_eq!(events[1]["on"], true);
    assert_eq!(events[2]["on"], false);
    assert_eq!(rig.hub.stats().refused_frames, 0);
}

#[test]
fn the_audit_trail_outlives_a_restart() {
    let dir = std::env::temp_dir().join(format!("openfilter-audit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let bans = dir.join("bans.json");
    let open = || Hub::new(Policy::default(), GateConfig::default(), Some(bans.clone())).unwrap();
    {
        let hub = open();
        assert!(hub.audit(10).is_empty());
        hub.ban("203.0.113.7".parse().unwrap(), "flood", "owner", None);
        hub.ban("203.0.113.8".parse().unwrap(), "strikes", "auto", Some(60));
        assert!(hub.unban(&"203.0.113.7".parse().unwrap(), "helper"));
        hub.persist().unwrap();
    }
    let hub = open();
    let trail = hub.audit(10);
    assert_eq!(trail.len(), 2);
    assert_eq!(trail[0].by, "owner");
    assert_eq!(trail[0].event["type"], "banned");
    assert_eq!(trail[1].by, "helper");
    assert_eq!(trail[1].event["type"], "unbanned");
    // The newest are the ones listed.
    assert_eq!(hub.audit(1)[0].by, "helper");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A GM console line as a client sends it.
fn gm_payload(character: &str, line: &str) -> Vec<u8> {
    let mut p = one_string(character);
    p.extend(one_string(line));
    p.extend_from_slice(&0i64.to_le_bytes());
    p
}

#[tokio::test]
async fn gm_commands_are_noted_and_held_to_the_rules() {
    let rig = rig(Policy::default()).await;
    rig.hub.set_gm(GmConfig {
        log: true,
        accounts: vec!["GM_One".into(), "Helper".into()],
        blocked_commands: vec!["gold".into()],
        limited: vec![GmLimit {
            accounts: vec!["Helper".into()],
            commands: vec!["chatban".into()],
        }],
    });
    let reached = |rig: &Rig, text: &str| {
        let bytes = rig.upstream.received.lock().unwrap();
        bytes.windows(text.len()).any(|w| w == text.as_bytes())
    };
    let gm_events = |rig: &Rig| -> Vec<serde_json::Value> {
        rig.hub
            .recent_events(100)
            .iter()
            .map(|e| serde_json::to_value(e).unwrap())
            .filter(|v| v["type"] == "gm_command")
            .collect()
    };
    async fn login(rig: &Rig, account: &str) -> Client {
        let mut c = Client::connect(rig.addr).await;
        c.send(OP_LOGIN, &login_payload(account, "hunter2")).await;
        c.recv().await.unwrap();
        c
    }
    async fn settle(c: &mut Client) {
        c.send(ECHO, &[1]).await;
        assert_eq!(c.recv().await.unwrap().opcode(), ECHO_REPLY);
    }

    // A full GM: everything but the blocked command.
    let mut gm = login(&rig, "gm_one").await;
    // The probe every client sends goes on, and is no command.
    gm.send(OP_GM_COMMAND, &gm_payload("Admin", "")).await;
    gm.send(OP_GM_COMMAND, &gm_payload("Admin", "/give 1203 marker-a"))
        .await;
    gm.send(OP_GM_COMMAND, &gm_payload("Admin", "/GOLD 999 marker-b"))
        .await;
    settle(&mut gm).await;
    assert!(reached(&rig, "marker-a"));
    assert!(!reached(&rig, "marker-b"));

    // A helper: only its own commands.
    let mut helper = login(&rig, "Helper").await;
    helper
        .send(
            OP_GM_COMMAND,
            &gm_payload("Aide", "/chatban Tobi 30m marker-c"),
        )
        .await;
    helper
        .send(OP_GM_COMMAND, &gm_payload("Aide", "/give 1 marker-d"))
        .await;
    settle(&mut helper).await;
    assert!(reached(&rig, "marker-c"));
    assert!(!reached(&rig, "marker-d"));

    // Anyone else: nothing, and the connection stays.
    let mut player = login(&rig, "Pain").await;
    player.send(OP_GM_COMMAND, &gm_payload("Nagato", "")).await;
    player
        .send(OP_GM_COMMAND, &gm_payload("Nagato", "/heal marker-e"))
        .await;
    settle(&mut player).await;
    assert!(!reached(&rig, "marker-e"));

    let events = gm_events(&rig);
    assert_eq!(events.len(), 5, "{events:?}");
    assert_eq!(events[0]["line"], "/give 1203 marker-a");
    assert_eq!(events[0]["username"], "gm_one");
    assert_eq!(events[0]["character"], "Admin");
    assert_eq!(events[0]["refused"], serde_json::Value::Null);
    assert_eq!(events[1]["refused"], "gm_command");
    assert_eq!(events[2]["refused"], serde_json::Value::Null);
    assert_eq!(events[3]["refused"], "gm_command");
    assert_eq!(events[4]["refused"], "gm_account");
    let stats = rig.hub.stats();
    assert_eq!(stats.gm_commands, 5);
    assert_eq!(stats.gm_refused, 3);

    // With the rules off nothing is read into an event.
    rig.hub.set_gm(GmConfig::default());
    player
        .send(OP_GM_COMMAND, &gm_payload("Nagato", "/heal marker-f"))
        .await;
    settle(&mut player).await;
    assert!(reached(&rig, "marker-f"));
    assert_eq!(gm_events(&rig).len(), 5);
}

#[tokio::test]
async fn mutes_are_written_and_read_back() {
    let dir = std::env::temp_dir().join(format!("openfilter-e2e-mutes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("bans.json");
    {
        let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path.clone())).unwrap();
        hub.mute(MuteKind::Account, "Pain", "spam", "owner", None)
            .unwrap();
        hub.mute(MuteKind::Character, "Tobi", "", "owner", Some(3600))
            .unwrap();
        assert!(hub.mute(MuteKind::Account, "", "", "owner", None).is_err());
        hub.housekeeping();
    }
    let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path)).unwrap();
    let mutes = hub.mutes();
    assert_eq!(mutes.len(), 2);
    assert!(mutes
        .iter()
        .any(|m| m.kind == MuteKind::Account && m.name == "Pain" && m.reason == "spam"));
    assert!(mutes
        .iter()
        .any(|m| m.kind == MuteKind::Character && m.name == "Tobi" && m.expires_unix.is_some()));
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn trouble_is_counted_against_the_address_it_came_from() {
    let rig = rig(Policy {
        rules: HashMap::from([(0x00FD, drop_rule())]),
        ..Policy::default()
    })
    .await;
    assert!(rig.hub.troubled(10).is_empty());
    let mut client = Client::connect(rig.addr).await;
    client.send(0x00FD, &[]).await;
    client.send(0x00FD, &[]).await;
    client.send(ECHO, &[1]).await;
    assert_eq!(client.recv().await.unwrap().opcode(), ECHO_REPLY);
    let worst = rig.hub.troubled(10);
    assert_eq!(worst.len(), 1);
    assert_eq!(worst[0].ip.to_string(), "127.0.0.1");
    assert_eq!(worst[0].violations, 2);
    assert_eq!(worst[0].total, 2);

    // Banned, it is turned away at the door, and that is counted too.
    rig.hub
        .ban("127.0.0.1".parse().unwrap(), "test", "admin", Some(60));
    client.expect_closed().await;
    for _ in 0..3 {
        Client::connect(rig.addr).await.expect_closed().await;
    }
    let worst = rig.hub.troubled(10);
    assert_eq!(worst[0].rejected, 3);
    assert_eq!(worst[0].violations, 2);
    assert_eq!(worst[0].total, 5);
    assert!(worst[0].first_unix <= worst[0].last_unix);
}

#[tokio::test]
async fn the_history_a_file_holds_is_there_after_a_restart() {
    let dir = std::env::temp_dir().join(format!("openfilter-e2e-history-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bans.json");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let sample = |unix: u64, accepted: u64| {
        serde_json::json!({
            "unix": unix, "connections": 4, "accounts": 3, "accepted": accepted,
            "rejected": 0, "violations": 0, "logins": 0, "login_failures": 0,
            "client_bytes": 10, "server_bytes": 20,
        })
    };
    let hour = now / 3600 * 3600;
    let file = serde_json::json!({
        "minutes": [sample(now - 120, 5), sample(now - 60, 6), sample(now - 3 * 86_400, 9)],
        "hours": [sample(hour - 7200, 100), sample(hour - 3600, 50)],
        "hour": sample(hour, 11),
    });
    std::fs::write(dir.join("history.json"), file.to_string()).unwrap();
    {
        let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path.clone())).unwrap();
        // The minute from three days ago is too old to keep.
        let minutes = hub.history(100);
        assert_eq!(
            minutes.iter().map(|s| s.accepted).collect::<Vec<_>>(),
            [5, 6]
        );
        assert_eq!(minutes[0].connections, 4);
        let hours = hub.history_hours(100);
        assert_eq!(
            hours.iter().map(|s| s.accepted).collect::<Vec<_>>(),
            [100, 50, 11]
        );
        assert_eq!(hub.history_hours(1)[0].accepted, 11);
    }
    // A file that cannot be read does not keep the filter down.
    std::fs::write(dir.join("history.json"), "{ not json").unwrap();
    let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path)).unwrap();
    assert!(hub.history(100).is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn maintenance_is_kept_across_a_restart() {
    let dir =
        std::env::temp_dir().join(format!("openfilter-e2e-maintenance-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("bans.json");
    {
        let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path.clone())).unwrap();
        hub.set_maintenance(true, "patch day", "owner", false);
    }
    {
        let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path.clone())).unwrap();
        let kept = hub.maintenance().unwrap();
        assert_eq!(kept.by, "owner");
        assert_eq!(kept.note, "patch day");
        hub.set_maintenance(false, "", "owner", false);
    }
    assert!(!dir.join("maintenance.json").exists());
    let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path)).unwrap();
    assert!(hub.maintenance().is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn account_bans_are_written_and_read_back() {
    let dir = std::env::temp_dir().join(format!(
        "openfilter-e2e-account-bans-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    let path = dir.join("bans.json");
    {
        let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path.clone())).unwrap();
        hub.ban_account("Pain", "botting", "owner", None);
        hub.ban_account("Konan", "short", "owner", Some(3_600));
        hub.ban_account("Gone", "lifted", "owner", None);
        hub.unban_account("gone", "owner");
        hub.housekeeping();
    }
    assert!(dir.join("account-bans.json").is_file());
    let hub = Hub::new(Policy::default(), GateConfig::default(), Some(path)).unwrap();
    let mut accounts: Vec<String> = hub.account_bans().into_iter().map(|b| b.account).collect();
    accounts.sort();
    assert_eq!(accounts, ["Konan", "Pain"]);
    assert!(hub.bans().is_empty());

    // A damaged file stops the filter rather than starting without its bans.
    std::fs::write(dir.join("account-bans.json"), "{ not json").unwrap();
    assert!(Hub::new(
        Policy::default(),
        GateConfig::default(),
        Some(dir.join("bans.json"))
    )
    .is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn events_are_numbered_and_listed_in_order() {
    let rig = rig(Policy::default()).await;
    rig.hub
        .ban("203.0.113.9".parse().unwrap(), "a", "admin", None);
    rig.hub.unban(&"203.0.113.9".parse().unwrap(), "admin");
    let all = rig.hub.recent_events(100);
    assert_eq!(all.len(), 2);
    assert_eq!(all[0].seq + 1, all[1].seq);
    assert_eq!(rig.hub.events_after(all[0].seq, 100).len(), 1);
    assert!(rig.hub.events_after(all[1].seq, 100).is_empty());
    let mut stream = rig.hub.subscribe();
    rig.hub
        .ban("203.0.113.9".parse().unwrap(), "b", "admin", None);
    let live = timeout(WAIT, stream.recv()).await.unwrap().unwrap();
    assert_eq!(live.seq, all[1].seq + 1);
}

/// A session whose server listens on a Unix socket: the header names the
/// player, and what is said passes whole both ways, far past the system's
/// own buffer.
#[cfg(unix)]
#[tokio::test]
async fn the_server_behind_a_unix_socket() {
    let path = std::env::temp_dir().join(format!("of-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let server = tokio::net::UnixListener::bind(&path).unwrap();
    let hub = Hub::new(Policy::default(), GateConfig::default(), None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (_shutdown, rx) = watch::channel(false);
    let mut cfg = listener_config(format!("unix:{}", path.display()), Mode::Opaque);
    cfg.proxy_header = true;
    let task = tokio::spawn(serve(hub, cfg, listener, rx));

    let mut client = TcpStream::connect(addr).await.unwrap();
    let me = client.local_addr().unwrap();
    let (mut stream, _) = server.accept().await.unwrap();
    let header = openfilter_proxy::proxyproto::v2_header(me, addr);
    let mut got = vec![0u8; header.len()];
    stream.read_exact(&mut got).await.unwrap();
    assert_eq!(got, header);

    let said: Vec<u8> = (0..2_000_000u32).map(|i| (i % 251) as u8).collect();
    let (heard, _) = tokio::join!(
        async {
            let mut all = vec![0u8; said.len()];
            client.read_exact(&mut all).await.unwrap();
            all
        },
        async { stream.write_all(&said).await.unwrap() }
    );
    assert_eq!(heard, said);
    client.write_all(b"hello").await.unwrap();
    let mut five = [0u8; 5];
    stream.read_exact(&mut five).await.unwrap();
    assert_eq!(&five, b"hello");
    task.abort();
    let _ = std::fs::remove_file(&path);
}

/// A server whose queue is full refuses a Unix socket at once: the filter
/// asks again until it has room, and nobody is turned away.
#[cfg(unix)]
#[tokio::test]
async fn a_full_unix_socket_is_tried_again() {
    const PLAYERS: usize = 24;
    let path = std::env::temp_dir().join(format!("of-full-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let socket = socket2::Socket::new(socket2::Domain::UNIX, socket2::Type::STREAM, None).unwrap();
    socket
        .bind(&socket2::SockAddr::unix(&path).unwrap())
        .unwrap();
    socket.listen(1).unwrap();
    socket.set_nonblocking(true).unwrap();
    let server = tokio::net::UnixListener::from_std(socket.into()).unwrap();
    let hub = Hub::new(Policy::default(), GateConfig::default(), None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (_shutdown, rx) = watch::channel(false);
    let mut cfg = listener_config(format!("unix:{}", path.display()), Mode::Opaque);
    cfg.proxy_header = true;
    let task = tokio::spawn(serve(hub, cfg, listener, rx));

    let mut clients = Vec::new();
    for _ in 0..PLAYERS {
        clients.push(TcpStream::connect(addr).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut streams = Vec::new();
    for _ in 0..PLAYERS {
        let (mut stream, _) = timeout(WAIT, server.accept()).await.unwrap().unwrap();
        stream.write_all(b"in").await.unwrap();
        streams.push(stream);
    }
    for client in &mut clients {
        let mut said = [0u8; 2];
        timeout(WAIT, client.read_exact(&mut said))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&said, b"in");
    }
    task.abort();
    let _ = std::fs::remove_file(&path);
}

/// A client that stops reading for a while holds the server up and loses
/// nothing: every frame arrives, in order, on the same connection.
#[cfg(unix)]
#[tokio::test]
async fn a_client_that_pauses_behind_a_unix_socket_loses_nothing() {
    const FRAMES: u32 = 1500;
    const SIZE: usize = 32_000;
    let path = std::env::temp_dir().join(format!("of-slow-{}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let server = tokio::net::UnixListener::bind(&path).unwrap();
    let hub = Hub::new(Policy::default(), GateConfig::default(), None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (_shutdown, rx) = watch::channel(false);
    let mut cfg = listener_config(format!("unix:{}", path.display()), Mode::Truesro);
    cfg.proxy_header = true;
    cfg.write_timeout = Duration::from_secs(10);
    let task = tokio::spawn(serve(hub, cfg, listener, rx));

    let mut client = TcpStream::connect(addr).await.unwrap();
    client
        .write_all(Frame::new(ECHO, b"hi").unwrap().as_bytes())
        .await
        .unwrap();
    let (mut stream, _) = timeout(WAIT, server.accept()).await.unwrap().unwrap();
    let sent = Arc::new(AtomicUsize::new(0));
    let count = Arc::clone(&sent);
    let writer = tokio::spawn(async move {
        for i in 0..FRAMES {
            let mut payload = vec![(i % 251) as u8; SIZE];
            payload[..4].copy_from_slice(&i.to_le_bytes());
            stream
                .write_all(Frame::new(ECHO_REPLY, &payload).unwrap().as_bytes())
                .await
                .unwrap();
            count.fetch_add(1, Ordering::SeqCst);
        }
        stream
    });
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(
        sent.load(Ordering::SeqCst) < FRAMES as usize,
        "nothing held the server up"
    );
    let mut reader = FrameReader::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut next = 0u32;
    while next < FRAMES {
        let n = timeout(WAIT, client.read(&mut buf)).await.unwrap().unwrap();
        assert!(n > 0, "closed after {next} frames");
        reader.push(&buf[..n]);
        while let Some(frame) = reader.next_frame().unwrap() {
            assert_eq!(frame.payload().len(), SIZE);
            assert_eq!(frame.payload()[..4], next.to_le_bytes());
            next += 1;
        }
    }
    drop(writer.await.unwrap());
    task.abort();
    let _ = std::fs::remove_file(&path);
}
