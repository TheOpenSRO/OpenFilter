//! The connection to the game server: TCP, or a Unix socket on the same
//! machine (`upstream = "unix:/path"`).

use std::io;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
#[cfg(unix)]
use tokio::net::UnixStream;

/// What a Unix socket's upstream starts with in the configuration.
pub const UNIX_PREFIX: &str = "unix:";

/// What a connection may hold on its way in each direction. macOS gives a
/// Unix socket 8 KB, less than one answer of a crowded place.
#[cfg(unix)]
const SOCKET_BUFFER: usize = 256 * 1024;

/// How often a Unix socket that takes no connection is tried again, and how
/// long between two tries. A full queue refuses at once, where TCP waits.
#[cfg(unix)]
const RETRIES: u32 = 20;
#[cfg(unix)]
const RETRY_AFTER: std::time::Duration = std::time::Duration::from_millis(25);

/// The server's side of a session.
pub(crate) enum Upstream {
    Tcp(TcpStream),
    #[cfg(unix)]
    Unix(UnixStream),
    /// A player's stream on a shared link ([`crate::link`]).
    #[cfg(unix)]
    Link(crate::link::LinkStream),
}

/// How a listener reaches its server.
pub(crate) struct ServerSide {
    #[cfg(unix)]
    links: Option<crate::link::Links>,
}

impl ServerSide {
    #[cfg(unix)]
    pub(crate) fn new(cfg: &crate::ListenerConfig) -> Self {
        let path = cfg.upstream.strip_prefix(UNIX_PREFIX);
        Self {
            links: path
                .filter(|_| cfg.shared_links > 0)
                .map(|path| crate::link::Links::new(path, cfg.shared_links)),
        }
    }

    #[cfg(not(unix))]
    pub(crate) fn new(_: &crate::ListenerConfig) -> Self {
        Self {}
    }

    /// One player's connection to the server.
    pub(crate) async fn connect(&self, upstream: &str) -> io::Result<Upstream> {
        #[cfg(unix)]
        if let Some(links) = &self.links {
            if let Some(stream) = links.open().await? {
                return Ok(Upstream::Link(stream));
            }
        }
        Upstream::connect(upstream).await
    }
}

impl Upstream {
    async fn connect(upstream: &str) -> io::Result<Self> {
        if let Some(path) = upstream.strip_prefix(UNIX_PREFIX) {
            #[cfg(unix)]
            return Ok(Self::Unix(connect_unix(path).await?));
            #[cfg(not(unix))]
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("this system has no Unix sockets: {path}"),
            ));
        }
        let stream = TcpStream::connect(upstream).await?;
        stream.set_nodelay(true)?;
        Ok(Self::Tcp(stream))
    }
}

/// Connects to the server's Unix socket.
#[cfg(unix)]
pub(crate) async fn connect_unix(path: &str) -> io::Result<UnixStream> {
    let mut tries = 0;
    let stream = loop {
        match UnixStream::connect(path).await {
            Ok(stream) => break stream,
            Err(e)
                if tries < RETRIES
                    && matches!(
                        e.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::WouldBlock
                    ) =>
            {
                tries += 1;
                tokio::time::sleep(RETRY_AFTER).await;
            }
            Err(e) => return Err(e),
        }
    };
    let socket = socket2::SockRef::from(&stream);
    socket.set_send_buffer_size(SOCKET_BUFFER)?;
    socket.set_recv_buffer_size(SOCKET_BUFFER)?;
    Ok(stream)
}

impl AsyncRead for Upstream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_read(cx, buf),
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_read(cx, buf),
            #[cfg(unix)]
            Self::Link(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Upstream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_write(cx, buf),
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_write(cx, buf),
            #[cfg(unix)]
            Self::Link(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_flush(cx),
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_flush(cx),
            #[cfg(unix)]
            Self::Link(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            #[cfg(unix)]
            Self::Unix(s) => Pin::new(s).poll_shutdown(cx),
            #[cfg(unix)]
            Self::Link(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}
