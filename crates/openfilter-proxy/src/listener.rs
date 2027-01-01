//! One listener: accept, ask the gate, start a session.

use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::hub::Hub;
use crate::session;
use crate::upstream::ServerSide;

/// How a listener treats the bytes it carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// TrueSRO's own framing: every frame is read and the policy applies.
    /// Files from before the project's rename say `opensro`.
    #[serde(alias = "opensro")]
    Truesro,
    /// Bytes are relayed unread. Only the gate applies (address lists, bans,
    /// connection limits). For a listener whose protocol the filter does not
    /// read, such as TrueSRO's retail-protocol listeners.
    Opaque,
}

/// One listener's settings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListenerConfig {
    /// The listener's name in events, the session list and the log.
    pub name: String,
    /// The server's address, `host:port`, or `unix:/path`.
    pub upstream: String,
    /// How the bytes are treated.
    pub mode: Mode,
    /// Send a PROXY protocol v2 header to the server on each connection
    /// ([`crate::proxyproto`]). Only for a server that reads it.
    pub proxy_header: bool,
    /// How many shared links carry the players to a `unix:` server; 0 gives
    /// each player a connection of its own. A server that knows no links gets
    /// those too.
    pub shared_links: usize,
    /// How long connecting to the server may take.
    pub connect_timeout: Duration,
    /// How long one write to either side may block before the connection is
    /// given up.
    pub write_timeout: Duration,
}

/// Runs a listener until `shutdown` turns true, then until its open
/// connections have ended.
pub async fn serve(
    hub: Arc<Hub>,
    cfg: ListenerConfig,
    listener: TcpListener,
    mut shutdown: watch::Receiver<bool>,
) {
    let links = Arc::new(ServerSide::new(&cfg));
    let cfg = Arc::new(cfg);
    let mut sessions = tokio::task::JoinSet::new();
    tracing::info!(
        listener = %cfg.name,
        bind = ?listener.local_addr().ok(),
        upstream = %cfg.upstream,
        mode = ?cfg.mode,
        "listening"
    );
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (stream, peer) = match accepted {
                    Ok(pair) => pair,
                    Err(e) => {
                        // Out of descriptors, or a connection that was reset
                        // before it was accepted: neither ends the listener.
                        tracing::warn!(listener = %cfg.name, error = %e, "accept failed");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        continue;
                    }
                };
                // A refused connection is closed at once and told nothing.
                let Ok(shared) = hub.admit(&cfg.name, peer) else {
                    continue;
                };
                let hub = Arc::clone(&hub);
                let cfg = Arc::clone(&cfg);
                let links = Arc::clone(&links);
                let shutdown = shutdown.clone();
                sessions.spawn(async move {
                    let reason = session::run(&hub, &cfg, &links, stream, &shared, shutdown).await;
                    hub.release(&shared, reason.as_str());
                });
            }
            // Reap finished sessions so the set does not grow.
            Some(_) = sessions.join_next(), if !sessions.is_empty() => {}
            changed = shutdown.changed() => {
                if changed.is_err() || *shutdown.borrow() {
                    break;
                }
            }
        }
    }
    drop(listener);
    // Every session watches the same signal and ends itself.
    while sessions.join_next().await.is_some() {}
    tracing::info!(listener = %cfg.name, "listener stopped");
}
