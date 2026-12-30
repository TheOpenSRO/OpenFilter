//! Shared links to the game server: a few connections of its Unix socket that
//! carry every player's stream, where each player had a connection of its own.
//!
//! What all the players of a link say while its last write is under way leaves
//! in the next one, and what the server says to them arrives in one read.
//! Nothing is held back for it. Each stream has a window in each direction, so
//! a player who reads slowly holds up nobody else.
//!
//! The protocol is OpenSRO's (`docs/protocol/proxy_link.md` there): the filter
//! greets with [`HELLO`] and is answered the same. Then frames in both
//! directions, little-endian: `u32` length of the payload, `u32` player, `u8`
//! kind, the payload. A server that knows no links closes the connection; the
//! filter then opens one for each player, as before.

use std::collections::HashMap;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixStream;
use tokio::sync::Notify;
use tokio::time::{timeout, Instant};

/// What either side of a link says first.
const HELLO: &[u8; 16] = b"OPENSRO-LINK/1\r\n";
const HEADER: usize = 9;

const OPEN: u8 = 1;
const DATA: u8 = 2;
const CLOSE: u8 = 3;
const CREDIT: u8 = 4;

/// How many bytes of one stream may be under way in each direction.
const WINDOW: usize = 256 * 1024;
/// The most one data frame carries.
const FRAME_MAX: usize = 64 * 1024;
/// How much may wait for a link's writer before the players wait too.
const QUEUE_MAX: usize = 32 * 1024 * 1024;
/// How long the server may take to answer the greeting.
const ANSWER_WITHIN: Duration = Duration::from_secs(3);
/// How long a server that refused a link is not asked again.
const ASK_AGAIN: Duration = Duration::from_secs(60);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The links of one listener. They are opened when a player needs one.
pub(crate) struct Links {
    path: String,
    slots: Vec<tokio::sync::Mutex<Option<Arc<Link>>>>,
    next: AtomicUsize,
    refused: Mutex<Option<Instant>>,
}

impl Links {
    pub(crate) fn new(path: &str, count: usize) -> Self {
        Self {
            path: path.to_string(),
            slots: (0..count.max(1)).map(|_| Default::default()).collect(),
            next: AtomicUsize::new(0),
            refused: Mutex::new(None),
        }
    }

    /// A stream for one player; `None` when the server knows no links.
    pub(crate) async fn open(&self) -> io::Result<Option<LinkStream>> {
        let turn = self.next.fetch_add(1, Ordering::Relaxed) % self.slots.len();
        let mut slot = self.slots[turn].lock().await;
        if let Some(stream) = slot.as_ref().and_then(Link::open) {
            return Ok(Some(stream));
        }
        if lock(&self.refused).is_some_and(|at| at.elapsed() < ASK_AGAIN) {
            return Ok(None);
        }
        let mut socket = crate::upstream::connect_unix(&self.path).await?;
        let mut answer = [0u8; HELLO.len()];
        let greeted = timeout(ANSWER_WITHIN, async {
            socket.write_all(HELLO).await?;
            socket.read_exact(&mut answer).await
        })
        .await;
        if !matches!(greeted, Ok(Ok(_))) || &answer != HELLO {
            *lock(&self.refused) = Some(Instant::now());
            tracing::warn!(
                socket = %self.path,
                "the server takes no shared links: each player gets a connection of its own"
            );
            return Ok(None);
        }
        let link = Link::start(socket);
        let stream = link.open();
        *slot = Some(link);
        Ok(stream)
    }
}

impl Drop for Links {
    fn drop(&mut self) {
        for slot in &mut self.slots {
            if let Some(link) = slot.get_mut().take() {
                link.fail();
            }
        }
    }
}

/// One shared connection.
struct Link {
    state: Mutex<State>,
    wake: Notify,
}

/// Its lock is taken under a player's, never the other way round.
#[derive(Default)]
struct State {
    out: Vec<u8>,
    players: HashMap<u32, Arc<Mutex<Player>>>,
    newest: u32,
    dead: bool,
    /// Players who found `out` full.
    waiting: Vec<Waker>,
}

/// One player's stream.
struct Player {
    /// Received and not read, from `at` on.
    data: Vec<u8>,
    at: usize,
    /// Read since the last credit.
    taken: usize,
    /// What may still be sent.
    credit: usize,
    over: bool,
    reader: Option<Waker>,
    writer: Option<Waker>,
}

impl State {
    fn push(&mut self, player: u32, kind: u8, payload: &[u8]) {
        // A payload is at most FRAME_MAX.
        self.out
            .extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.out.extend_from_slice(&player.to_le_bytes());
        self.out.push(kind);
        self.out.extend_from_slice(payload);
    }
}

impl Link {
    fn start(socket: UnixStream) -> Arc<Self> {
        let link = Arc::new(Self {
            state: Mutex::default(),
            wake: Notify::new(),
        });
        let (read, write) = socket.into_split();
        tokio::spawn(Arc::clone(&link).write(write));
        tokio::spawn({
            let link = Arc::clone(&link);
            async move {
                let why = link.read(read).await;
                link.fail();
                tracing::info!(reason = %why, "a shared link to the server ended");
            }
        });
        link
    }

    /// A new player's stream; `None` when the link is over or out of numbers.
    fn open(self: &Arc<Self>) -> Option<LinkStream> {
        let player = Arc::new(Mutex::new(Player {
            data: Vec::new(),
            at: 0,
            taken: 0,
            credit: WINDOW,
            over: false,
            reader: None,
            writer: None,
        }));
        let id = {
            let mut state = lock(&self.state);
            if state.dead {
                return None;
            }
            let id = state.newest.checked_add(1)?;
            state.newest = id;
            state.players.insert(id, Arc::clone(&player));
            state.push(id, OPEN, &[]);
            id
        };
        self.wake.notify_one();
        Some(LinkStream {
            link: Arc::clone(self),
            id,
            player,
        })
    }

    /// Ends the link and every stream on it.
    fn fail(&self) {
        let (players, waiting) = {
            let mut state = lock(&self.state);
            state.dead = true;
            state.out = Vec::new();
            (
                std::mem::take(&mut state.players),
                std::mem::take(&mut state.waiting),
            )
        };
        self.wake.notify_one();
        for player in players.into_values() {
            end(&player);
        }
        waiting.into_iter().for_each(Waker::wake);
    }

    async fn write(self: Arc<Self>, mut socket: OwnedWriteHalf) {
        let mut spare = Vec::new();
        loop {
            let waiting = {
                let mut state = lock(&self.state);
                if state.dead {
                    return;
                }
                std::mem::swap(&mut state.out, &mut spare);
                std::mem::take(&mut state.waiting)
            };
            waiting.into_iter().for_each(Waker::wake);
            if spare.is_empty() {
                self.wake.notified().await;
                continue;
            }
            if socket.write_all(&spare).await.is_err() {
                self.fail();
                return;
            }
            spare.clear();
            if spare.capacity() > 4 * 1024 * 1024 {
                spare = Vec::new();
            }
        }
    }

    /// Reads until the connection ends or the server breaks the protocol.
    async fn read(&self, mut socket: OwnedReadHalf) -> String {
        let mut buf = vec![0u8; WINDOW + HEADER];
        let mut have = 0;
        loop {
            match socket.read(&mut buf[have..]).await {
                Ok(0) => return "the server closed it".to_string(),
                Ok(n) => have += n,
                Err(e) => return e.to_string(),
            }
            let mut at = 0;
            while let Some((header, rest)) = buf[at..have].split_first_chunk::<HEADER>() {
                let [l0, l1, l2, l3, p0, p1, p2, p3, kind] = *header;
                let len = u32::from_le_bytes([l0, l1, l2, l3]) as usize;
                if len > FRAME_MAX {
                    return format!("a frame of {len} bytes");
                }
                let Some(payload) = rest.get(..len) else {
                    break;
                };
                if let Err(why) = self.frame(u32::from_le_bytes([p0, p1, p2, p3]), kind, payload) {
                    return why.to_string();
                }
                at += HEADER + len;
            }
            buf.copy_within(at..have, 0);
            have -= at;
        }
    }

    fn frame(&self, id: u32, kind: u8, payload: &[u8]) -> Result<(), &'static str> {
        if !matches!(kind, DATA | CLOSE | CREDIT) {
            return Err("a frame of an unknown kind");
        }
        // A player who is gone: the frame crossed the close.
        let Some(player) = lock(&self.state).players.get(&id).cloned() else {
            return Ok(());
        };
        if kind == CLOSE {
            end(&player);
            return Ok(());
        }
        let mut p = lock(&player);
        let waker = if kind == DATA {
            if p.data.len() - p.at + p.taken + payload.len() > WINDOW {
                return Err("more than a player's window");
            }
            if p.at > 0 && p.at >= p.data.len() - p.at {
                // What was read makes room, for a stream that never runs dry
                // too.
                let at = std::mem::take(&mut p.at);
                p.data.drain(..at);
            }
            p.data.extend_from_slice(payload);
            p.reader.take()
        } else {
            let Ok(more) = <[u8; 4]>::try_from(payload) else {
                return Err("a credit of a wrong length");
            };
            p.credit = p.credit.saturating_add(u32::from_le_bytes(more) as usize);
            if p.credit > WINDOW {
                return Err("more credit than a window");
            }
            p.writer.take()
        };
        drop(p);
        if let Some(waker) = waker {
            waker.wake();
        }
        Ok(())
    }
}

fn end(player: &Mutex<Player>) {
    let wakers = {
        let mut p = lock(player);
        p.over = true;
        [p.reader.take(), p.writer.take()]
    };
    wakers.into_iter().flatten().for_each(Waker::wake);
}

/// One player's stream on a link. Dropping it closes the stream.
pub(crate) struct LinkStream {
    link: Arc<Link>,
    id: u32,
    player: Arc<Mutex<Player>>,
}

impl Drop for LinkStream {
    fn drop(&mut self) {
        {
            let mut state = lock(&self.link.state);
            if state.dead {
                return;
            }
            state.players.remove(&self.id);
            state.push(self.id, CLOSE, &[]);
        }
        self.link.wake.notify_one();
    }
}

impl AsyncRead for LinkStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let mut p = lock(&self.player);
        let n = buf.remaining().min(p.data.len() - p.at);
        if n == 0 {
            // Over, with all of it read: the end of the stream.
            if p.over || buf.remaining() == 0 {
                return Poll::Ready(Ok(()));
            }
            p.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        buf.put_slice(&p.data[p.at..p.at + n]);
        p.at += n;
        if p.at == p.data.len() {
            p.at = 0;
            p.data.clear();
            // A crowd's burst is given back; a quiet player holds little.
            p.data.shrink_to(READ_KEEP);
        }
        p.taken += n;
        if p.taken >= WINDOW / 2 && !p.over {
            // At most a window, which fits.
            let more = (p.taken as u32).to_le_bytes();
            p.taken = 0;
            let mut state = lock(&self.link.state);
            if !state.dead {
                state.push(self.id, CREDIT, &more);
                drop(state);
                self.link.wake.notify_one();
            }
        }
        Poll::Ready(Ok(()))
    }
}

/// The room a player's stream keeps between two bursts.
const READ_KEEP: usize = 4 * 1024;

impl AsyncWrite for LinkStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let mut p = lock(&self.player);
        if p.over {
            return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
        }
        let n = buf.len().min(p.credit).min(FRAME_MAX);
        if n == 0 {
            p.writer = Some(cx.waker().clone());
            return Poll::Pending;
        }
        {
            let mut state = lock(&self.link.state);
            if state.dead {
                return Poll::Ready(Err(io::ErrorKind::BrokenPipe.into()));
            }
            if state.out.len() > QUEUE_MAX {
                state.waiting.push(cx.waker().clone());
                return Poll::Pending;
            }
            state.push(self.id, DATA, &buf[..n]);
        }
        p.credit -= n;
        drop(p);
        self.link.wake.notify_one();
        Poll::Ready(Ok(n))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stream that is read as fast as it comes, but never dry, holds no
    /// more than about what is unread, and stays in order.
    #[tokio::test]
    async fn a_busy_stream_holds_no_more_than_its_window() {
        let link = Arc::new(Link {
            state: Mutex::default(),
            wake: Notify::new(),
        });
        let mut stream = link.open().unwrap();
        let (mut said, mut heard) = (0u32, 0u32);
        let mut chunk = || {
            let bytes: Vec<u8> = (said..said + 1000).map(|i| (i % 251) as u8).collect();
            said += 1000;
            bytes
        };
        link.frame(1, DATA, &chunk()).unwrap();
        for _ in 0..5000 {
            link.frame(1, DATA, &chunk()).unwrap();
            let mut got = [0u8; 1000];
            stream.read_exact(&mut got).await.unwrap();
            for b in got {
                assert_eq!(u32::from(b), heard % 251);
                heard += 1;
            }
        }
        assert!(lock(&stream.player).data.capacity() <= 16 * 1024);
    }
}
