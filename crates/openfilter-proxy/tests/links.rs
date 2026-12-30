//! Shared links, against a server's end written from OpenSRO's
//! `docs/protocol/proxy_link.md` and not with the filter's own code.
#![cfg(unix)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use openfilter_core::gate::GateConfig;
use openfilter_core::policy::Policy;
use openfilter_proxy::{serve, Hub, ListenerConfig, Mode};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UnixListener, UnixStream};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::timeout;

const HELLO: &[u8; 16] = b"OPENSRO-LINK/1\r\n";
const WINDOW: usize = 256 * 1024;

fn socket_path() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("ofl-{}-{n}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

struct Filter {
    addr: SocketAddr,
    _shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl Drop for Filter {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn filter(path: &std::path::Path, shared_links: usize) -> Filter {
    let hub = Hub::new(Policy::default(), GateConfig::default(), None).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (shutdown, rx) = watch::channel(false);
    let cfg = ListenerConfig {
        name: "game".into(),
        upstream: format!("unix:{}", path.display()),
        mode: Mode::Opaque,
        proxy_header: true,
        shared_links,
        connect_timeout: Duration::from_secs(5),
        write_timeout: Duration::from_secs(5),
    };
    let task = tokio::spawn(serve(hub, cfg, listener, rx));
    Filter {
        addr,
        _shutdown: shutdown,
        task,
    }
}

async fn send(link: &mut UnixStream, player: u32, kind: u8, payload: &[u8]) {
    let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(&player.to_le_bytes());
    frame.push(kind);
    frame.extend_from_slice(payload);
    link.write_all(&frame).await.unwrap();
}

/// The next frame: player, kind, payload.
async fn next(link: &mut UnixStream) -> std::io::Result<(u32, u8, Vec<u8>)> {
    let mut h = [0u8; 9];
    link.read_exact(&mut h).await?;
    let len = u32::from_le_bytes(h[..4].try_into().unwrap()) as usize;
    let mut payload = vec![0u8; len];
    link.read_exact(&mut payload).await?;
    Ok((
        u32::from_le_bytes(h[4..8].try_into().unwrap()),
        h[8],
        payload,
    ))
}

async fn accept_link(server: &UnixListener) -> UnixStream {
    let (mut link, _) = server.accept().await.unwrap();
    let mut hello = [0u8; 16];
    link.read_exact(&mut hello).await.unwrap();
    assert_eq!(&hello, HELLO);
    link.write_all(HELLO).await.unwrap();
    link
}

/// Says back to every player what it sent, once its PROXY header is off.
async fn echo(mut link: UnixStream, players: Arc<AtomicU32>) {
    let mut headers: HashMap<u32, Vec<u8>> = HashMap::new();
    // What each may still be sent, and what waits for that.
    let mut live: HashMap<u32, (usize, Vec<u8>)> = HashMap::new();
    while let Ok((player, kind, payload)) = next(&mut link).await {
        match kind {
            1 => {
                assert!(
                    headers.insert(player, Vec::new()).is_none(),
                    "a number twice"
                );
            }
            2 => {
                send(&mut link, player, 4, &(payload.len() as u32).to_le_bytes()).await;
                let mut said = payload;
                if let Some(mut head) = headers.remove(&player) {
                    head.extend_from_slice(&said);
                    if head.len() < 28 {
                        headers.insert(player, head);
                        continue;
                    }
                    assert_eq!(&head[..12], b"\r\n\r\n\0\r\nQUIT\n");
                    said = head.split_off(28);
                    live.insert(player, (WINDOW, Vec::new()));
                    players.fetch_add(1, Ordering::Relaxed);
                }
                live.get_mut(&player).unwrap().1.extend_from_slice(&said);
            }
            3 => {
                live.remove(&player);
            }
            4 => {
                if let Some((credit, _)) = live.get_mut(&player) {
                    *credit += u32::from_le_bytes(payload.try_into().unwrap()) as usize;
                    assert!(*credit <= WINDOW, "more credit than a window");
                }
            }
            _ => panic!("kind {kind}"),
        }
        if let Some((credit, owed)) = live.get_mut(&player) {
            while *credit > 0 && !owed.is_empty() {
                let n = owed.len().min(*credit).min(60_000);
                let said: Vec<u8> = owed.drain(..n).collect();
                *credit -= n;
                send(&mut link, player, 2, &said).await;
            }
        }
    }
}

/// Sixty players over two links: two connections for all, and everyone hears
/// back exactly their own, far past a window.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn players_share_two_links() {
    let path = socket_path();
    let server = UnixListener::bind(&path).unwrap();
    let filter = filter(&path, 2).await;
    let players = Arc::new(AtomicU32::new(0));
    let links = Arc::new(AtomicU32::new(0));
    tokio::spawn({
        let (players, links) = (Arc::clone(&players), Arc::clone(&links));
        async move {
            loop {
                let link = accept_link(&server).await;
                links.fetch_add(1, Ordering::Relaxed);
                tokio::spawn(echo(link, Arc::clone(&players)));
            }
        }
    });
    let mut all = Vec::new();
    for n in 0..60u32 {
        let addr = filter.addr;
        all.push(tokio::spawn(async move {
            let said: Vec<u8> = (0..700_000 + n * 1000)
                .map(|i| (i.wrapping_mul(n + 7) >> 3) as u8)
                .collect();
            let client = TcpStream::connect(addr).await.unwrap();
            let (mut read, mut write) = client.into_split();
            let sent = said.clone();
            let writer = tokio::spawn(async move {
                write.write_all(&sent).await.unwrap();
                write
            });
            let mut heard = vec![0u8; said.len()];
            read.read_exact(&mut heard).await.unwrap();
            assert!(heard == said, "player {n} heard something else");
            writer.await.unwrap();
        }));
    }
    for player in all {
        timeout(Duration::from_secs(30), player)
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(players.load(Ordering::Relaxed), 60);
    assert_eq!(links.load(Ordering::Relaxed), 2);
    let _ = std::fs::remove_file(&path);
}

/// The first player reads nothing: the filter takes a window for it and gives
/// no credit past that, while the second goes on.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_slow_player_holds_up_nobody() {
    let path = socket_path();
    let server = UnixListener::bind(&path).unwrap();
    let filter = filter(&path, 1).await;
    let mut slow = TcpStream::connect(filter.addr).await.unwrap();
    let mut link = accept_link(&server).await;
    assert_eq!(next(&mut link).await.unwrap().0, 1);
    let mut quick = TcpStream::connect(filter.addr).await.unwrap();
    let mut credit = WINDOW;
    let mut sent = 0usize;
    let mut rounds = 0;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    quick.write_all(b"x").await.unwrap();
    let mut byte = [0u8; 1];
    let mut dry = 0;
    // The sockets between filter and client hold some megabytes at most: the
    // slow player's credit runs dry, and stays so for fifty of the other's.
    while dry < 50 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "credit never ran dry: {sent}"
        );
        if credit > 0 {
            let n = credit.min(60_000);
            send(&mut link, 1, 2, &vec![7u8; n]).await;
            credit -= n;
            sent += n;
        }
        // One round trip of the other player.
        loop {
            let (player, kind, payload) = next(&mut link).await.unwrap();
            if player == 1 && kind == 4 {
                credit += u32::from_le_bytes(payload.try_into().unwrap()) as usize;
                dry = 0;
            } else if player == 2 && kind == 2 && payload.ends_with(b"x") {
                break;
            }
        }
        send(&mut link, 2, 2, b"y").await;
        timeout(Duration::from_secs(5), quick.read_exact(&mut byte))
            .await
            .unwrap()
            .unwrap();
        quick.write_all(b"x").await.unwrap();
        rounds += 1;
        if credit == 0 {
            dry += 1;
        }
    }
    assert!(rounds > 50);
    // It reads after all: every byte is there.
    let mut heard = vec![0u8; sent];
    timeout(Duration::from_secs(20), slow.read_exact(&mut heard))
        .await
        .unwrap()
        .unwrap();
    assert!(heard.iter().all(|b| *b == 7));
    let _ = std::fs::remove_file(&path);
}

/// A server from before the links closes the greeting unanswered: every
/// player gets a connection of its own, the first one too.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_older_server_gets_a_connection_each() {
    let path = socket_path();
    let server = UnixListener::bind(&path).unwrap();
    let filter = filter(&path, 4).await;
    let greeted = Arc::new(AtomicU32::new(0));
    tokio::spawn({
        let greeted = Arc::clone(&greeted);
        async move {
            loop {
                let (mut conn, _) = server.accept().await.unwrap();
                let mut head = [0u8; 16];
                conn.read_exact(&mut head).await.unwrap();
                if &head[..12] != b"\r\n\r\n\0\r\nQUIT\n" {
                    greeted.fetch_add(1, Ordering::Relaxed);
                    continue; // closed, as a bad header is
                }
                tokio::spawn(async move {
                    conn.read_exact(&mut [0u8; 12]).await.unwrap();
                    let mut said = [0u8; 5];
                    conn.read_exact(&mut said).await.unwrap();
                    conn.write_all(&said).await.unwrap();
                    let _ = conn.read(&mut said).await;
                });
            }
        }
    });
    for _ in 0..6 {
        let mut client = TcpStream::connect(filter.addr).await.unwrap();
        client.write_all(b"hello").await.unwrap();
        let mut heard = [0u8; 5];
        timeout(Duration::from_secs(5), client.read_exact(&mut heard))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(&heard, b"hello");
    }
    assert_eq!(
        greeted.load(Ordering::Relaxed),
        1,
        "it is asked once a minute"
    );
    let _ = std::fs::remove_file(&path);
}

/// A link that breaks ends its players, not the filter: the next player gets
/// a new link. A player the server closes hears the last words first.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_broken_link_is_replaced() {
    let path = socket_path();
    let server = UnixListener::bind(&path).unwrap();
    let filter = filter(&path, 1).await;
    let mut first = TcpStream::connect(filter.addr).await.unwrap();
    let mut link = accept_link(&server).await;
    assert_eq!(next(&mut link).await.unwrap(), (1, 1, Vec::new()));
    let mut second = TcpStream::connect(filter.addr).await.unwrap();
    while next(&mut link).await.unwrap().0 != 2 {}
    send(&mut link, 1, 2, b"bye").await;
    send(&mut link, 1, 3, b"").await;
    let mut heard = Vec::new();
    timeout(Duration::from_secs(5), first.read_to_end(&mut heard))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(heard, b"bye");
    // Past the window: the filter gives the link up.
    let mut h = [0u8; 9];
    h[..4].copy_from_slice(&(1u32 << 30).to_le_bytes());
    link.write_all(&h).await.unwrap();
    let mut byte = [0u8; 1];
    let ended = timeout(Duration::from_secs(5), second.read(&mut byte))
        .await
        .unwrap();
    assert!(!matches!(ended, Ok(1..)));
    let _third = TcpStream::connect(filter.addr).await.unwrap();
    let mut link = timeout(Duration::from_secs(5), accept_link(&server))
        .await
        .unwrap();
    assert_eq!(next(&mut link).await.unwrap(), (1, 1, Vec::new()));
    let _ = std::fs::remove_file(&path);
}
