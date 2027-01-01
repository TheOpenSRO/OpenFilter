//! The web server launchers download from.
//!
//! It has a port of its own: 443 with a certificate, so that it passes through
//! networks that let only web traffic out, and 15781 without one. It serves
//! what is below `v1` in the host's folder and nothing else. With
//! `client_authorities` only launchers that carry a certificate from one of
//! these get in (mTLS).

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use axum::body::Body;
use axum::extract::{ConnectInfo, Path as UrlPath, State};
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, RETRY_AFTER};
use axum::http::{HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use axum_server::tls_rustls::RustlsConfig;
use openfilter_core::net::canonical;
use openlauncher_format::{Hash, NEWS_PATH, RELEASE_PATH};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::io::ReaderStream;

use crate::config::ReleasesSection;

/// How often the certificate's files are looked at for a renewed one.
const RENEW: Duration = Duration::from_secs(600);

/// The host's state.
pub struct Host {
    root: PathBuf,
    all: Arc<Semaphore>,
    per_ip: u32,
    open: Mutex<HashMap<IpAddr, u32>>,
}

/// A download's place, given back when its last byte is sent.
struct Place {
    host: Arc<Host>,
    ip: IpAddr,
    _all: OwnedSemaphorePermit,
}

impl Drop for Place {
    fn drop(&mut self) {
        let mut open = self
            .host
            .open
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = open.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                open.remove(&self.ip);
            }
        }
    }
}

impl Host {
    /// Serves the folder `root`.
    pub fn new(root: PathBuf, section: &ReleasesSection) -> Arc<Self> {
        Arc::new(Self {
            root,
            all: Arc::new(Semaphore::new(section.max_downloads as usize)),
            per_ip: section.max_downloads_per_ip,
            open: Mutex::default(),
        })
    }

    fn place(self: &Arc<Self>, ip: IpAddr) -> Option<Place> {
        let all = Arc::clone(&self.all).try_acquire_owned().ok()?;
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        let n = open.entry(ip).or_insert(0);
        if *n >= self.per_ip {
            return None;
        }
        *n += 1;
        drop(open);
        Some(Place {
            host: Arc::clone(self),
            ip,
            _all: all,
        })
    }

    /// The routes.
    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/v1/release", get(release))
            .route("/v1/news", get(news))
            .route("/v1/objects/{dir}/{name}", get(object))
            .fallback(|| async { StatusCode::NOT_FOUND })
            .with_state(Arc::clone(self))
    }
}

async fn release(
    State(host): State<Arc<Host>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    send(&host, peer, RELEASE_PATH, "no-cache").await
}

async fn news(
    State(host): State<Arc<Host>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
) -> Response {
    send(&host, peer, NEWS_PATH, "no-cache").await
}

async fn object(
    State(host): State<Arc<Host>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    UrlPath((dir, name)): UrlPath<(String, String)>,
) -> Response {
    // The path comes from the hash, never from the request.
    match Hash::parse(&name).map(|h| h.object_path()) {
        Ok(path) if path == format!("v1/objects/{dir}/{name}") => {
            send(&host, peer, &path, "public, max-age=31536000, immutable").await
        }
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn send(host: &Arc<Host>, peer: SocketAddr, path: &str, cache: &'static str) -> Response {
    let Some(place) = host.place(canonical(peer.ip())) else {
        return (StatusCode::SERVICE_UNAVAILABLE, [(RETRY_AFTER, "1")]).into_response();
    };
    let file = match tokio::fs::File::open(host.root.join(path)).await {
        Ok(f) => f,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return StatusCode::NOT_FOUND.into_response()
        }
        Err(e) => {
            tracing::warn!("reading {path}: {e}");
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        }
    };
    let size = match file.metadata().await {
        Ok(m) => m.len(),
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    };
    let stream =
        futures_util::StreamExt::map(ReaderStream::with_capacity(file, 64 * 1024), move |part| {
            let _ = &place;
            part
        });
    let mut response = Response::new(Body::from_stream(stream));
    let headers = response.headers_mut();
    headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    headers.insert(CACHE_CONTROL, HeaderValue::from_static(cache));
    headers.insert("content-length", HeaderValue::from(size));
    response
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn certificates(path: &Path) -> Result<Vec<CertificateDer<'static>>, String> {
    let all: Result<Vec<_>, _> = CertificateDer::pem_slice_iter(&read(path)?).collect();
    match all {
        Ok(all) if !all.is_empty() => Ok(all),
        Ok(_) => Err(format!("{}: there is no certificate in it", path.display())),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

/// The TLS settings, or nothing without a certificate.
pub fn tls(section: &ReleasesSection) -> Result<Option<ServerConfig>, String> {
    let (Some(certificate), Some(key)) = (&section.certificate, &section.key) else {
        return Ok(None);
    };
    // ring builds for all six systems OpenFilter is released for; aws-lc does
    // not with the cross toolchain. What ring lacks, a key exchange that holds
    // against quantum computers, would keep secret what anybody may download.
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let builder = ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?;
    let builder = match &section.client_authorities {
        Some(path) => {
            let mut roots = RootCertStore::empty();
            for c in certificates(path)? {
                roots
                    .add(c)
                    .map_err(|e| format!("{}: {e}", path.display()))?;
            }
            let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
                .build()
                .map_err(|e| format!("{}: {e}", path.display()))?;
            builder.with_client_cert_verifier(verifier)
        }
        None => builder.with_no_client_auth(),
    };
    let private = PrivateKeyDer::from_pem_slice(&read(key)?)
        .map_err(|_| format!("{}: there is no private key in it", key.display()))?;
    let mut config = builder
        .with_single_cert(certificates(certificate)?, private)
        .map_err(|e| format!("{} and {}: {e}", certificate.display(), key.display()))?;
    config.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok(Some(config))
}

fn changed(section: &ReleasesSection) -> Vec<Option<SystemTime>> {
    [
        &section.certificate,
        &section.key,
        &section.client_authorities,
    ]
    .into_iter()
    .flatten()
    .map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok())
    .collect()
}

/// Serves launchers on `socket` until `stop`.
pub async fn serve(
    socket: std::net::TcpListener,
    host: Arc<Host>,
    section: ReleasesSection,
    stop: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<(), String> {
    let app = host
        .router()
        .into_make_service_with_connect_info::<SocketAddr>();
    let handle = axum_server::Handle::new();
    let stopper = handle.clone();
    tokio::spawn(async move {
        stop.await;
        stopper.graceful_shutdown(Some(Duration::from_secs(5)));
    });
    let Some(config) = tls(&section)? else {
        let server = axum_server::from_tcp(socket).map_err(|e| e.to_string())?;
        return server
            .handle(handle)
            .serve(app)
            .await
            .map_err(|e| e.to_string());
    };
    let live = RustlsConfig::from_config(Arc::new(config));
    let renewed = live.clone();
    let renewing = tokio::spawn(async move {
        let mut seen = changed(&section);
        loop {
            tokio::time::sleep(RENEW).await;
            let now = changed(&section);
            if now == seen {
                continue;
            }
            match tls(&section) {
                Ok(Some(config)) => {
                    renewed.reload_from_config(Arc::new(config));
                    tracing::info!("the launchers' host uses the renewed certificate");
                    seen = now;
                }
                // Half written, perhaps: the old one stays until it is right.
                Ok(None) => {}
                Err(e) => tracing::warn!("the renewed certificate cannot be used: {e}"),
            }
        }
    });
    let server = axum_server::from_tcp_rustls(socket, live).map_err(|e| e.to_string())?;
    let served = server
        .handle(handle)
        .serve(app)
        .await
        .map_err(|e| e.to_string());
    renewing.abort();
    served
}

// Where the tests run, and the launcher's own downloading builds (Cargo.toml).
#[cfg(all(test, target_os = "linux", target_arch = "x86_64"))]
mod tests {
    use super::*;
    use openlauncher_engine::source::{Http, Source, Web};
    use openlauncher_engine::Error;
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};

    struct Authority(CertifiedIssuer<'static, KeyPair>);

    impl Authority {
        fn new() -> Self {
            let mut params = CertificateParams::new(Vec::<String>::new()).unwrap();
            params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
            Self(CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap())
        }
        fn pem(&self) -> String {
            self.0.pem()
        }
        /// A certificate and its key.
        fn gives(&self, name: &str) -> (String, String) {
            let key = KeyPair::generate().unwrap();
            let params = CertificateParams::new(vec![name.to_string()]).unwrap();
            (
                params.signed_by(&key, &self.0).unwrap().pem(),
                key.serialize_pem(),
            )
        }
    }

    struct Rig {
        dir: PathBuf,
        address: String,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = self.stop.take().map(|s| s.send(()));
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn rig(name: &str, files: &[(&str, &str)], more: &str) -> Rig {
        let dir =
            std::env::temp_dir().join(format!("openfilter-host-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("host/v1")).unwrap();
        std::fs::write(dir.join("host/v1/release"), b"signed").unwrap();
        std::fs::write(dir.join("host/secret"), b"not for anybody").unwrap();
        let mut text = more.to_string();
        for (setting, pem) in files {
            let path = dir.join(setting);
            std::fs::write(&path, pem).unwrap();
            text += &format!("\n{setting} = {path:?}");
        }
        let section: ReleasesSection = toml::from_str(&text).unwrap();
        let socket = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        socket.set_nonblocking(true).unwrap();
        let port = socket.local_addr().unwrap().port();
        let scheme = if files.is_empty() { "http" } else { "https" };
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        let host = Host::new(dir.join("host"), &section);
        tokio::spawn(serve(socket, host, section, async move {
            let _ = stopped.await;
        }));
        Rig {
            dir,
            address: format!("{scheme}://localhost:{port}"),
            stop: Some(stop),
        }
    }

    async fn ask(web: &Web, address: &str, path: &'static str) -> Result<Vec<u8>, Error> {
        let mut web = web.clone();
        web.addresses = vec![address.to_string()];
        tokio::task::spawn_blocking(move || Http::new(&web)?.get(path, 1000))
            .await
            .unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn only_what_launchers_need_is_served() {
        let rig = rig("plain", &[], "");
        let web = Web::default();
        assert_eq!(
            ask(&web, &rig.address, "v1/release").await.unwrap(),
            b"signed"
        );
        for path in [
            "secret",
            "v1/../secret",
            "v1/%2e%2e/secret",
            "v1/objects/%2e%2e/release",
            "v1/news",
            "",
        ] {
            let got = ask(&web, &rig.address, path).await;
            assert!(matches!(got, Err(Error::Gone(_))), "{path}: {got:?}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn tls_and_then_only_with_a_certificate() {
        let (host, players, strangers) = (Authority::new(), Authority::new(), Authority::new());
        let (certificate, key) = host.gives("localhost");
        let open = rig("tls", &[("certificate", &certificate), ("key", &key)], "");
        let trusting = Web {
            authorities: host.pem(),
            ..Web::default()
        };
        assert_eq!(
            ask(&trusting, &open.address, "v1/release").await.unwrap(),
            b"signed"
        );
        let other = Web {
            authorities: strangers.pem(),
            ..Web::default()
        };
        assert!(ask(&other, &open.address, "v1/release").await.is_err());

        let files = [
            ("certificate", &*certificate),
            ("key", &*key),
            ("client_authorities", &*players.pem()),
        ];
        let closed = rig("mtls", &files, "");
        assert!(ask(&trusting, &closed.address, "v1/release").await.is_err());
        for (from, good) in [(&players, true), (&strangers, false)] {
            let (certificate, key) = from.gives("launcher");
            let web = Web {
                certificate,
                key,
                ..trusting.clone()
            };
            assert_eq!(ask(&web, &closed.address, "v1/release").await.is_ok(), good);
        }
    }

    #[test]
    fn one_address_gets_so_many_places_and_gives_them_back() {
        let section: ReleasesSection =
            toml::from_str("max_downloads = 3\nmax_downloads_per_ip = 2").unwrap();
        let host = Host::new(PathBuf::new(), &section);
        let (a, b): (IpAddr, IpAddr) = ("192.0.2.1".parse().unwrap(), "192.0.2.2".parse().unwrap());
        let held = [host.place(a).unwrap(), host.place(a).unwrap()];
        assert!(host.place(a).is_none());
        let third = host.place(b).unwrap();
        assert!(host.place(b).is_none(), "three in all");
        drop((held, third));
        assert!(host.place(a).is_some() && host.open.lock().unwrap().is_empty());
    }
}
