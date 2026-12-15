//! The asset packs the filter names to clients and serves to them.
//!
//! This is the filter's half of OpenSRO's "server packs"
//! (`docs/protocol/asset_packs.md` in OpenSRO): the operator puts the
//! `.pk3` / `.zip` packs every player must have in one folder; the filter
//! hashes them at start, answers the client's pack question with the list
//! (name, size, SHA-256) and serves the files at `/packs/<name>`. The client
//! downloads what it lacks, checks size and hash, and layers exactly those
//! packs over its base archives. That is how a server ships its own items,
//! icons, art and text, and how a changed pack reaches every player at their
//! next login.
//!
//! The filter does not open the packs: build them with OpenSRO's `pk3pack`,
//! which applies the readers' checks. A file here that a client's reader
//! refuses would fail at the client.

use std::collections::HashMap;
use std::io::Read;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime};

use axum::body::Body;
use axum::extract::{ConnectInfo, Path as UrlPath, State};
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG, IF_RANGE, RANGE, RETRY_AFTER,
};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use futures_util::StreamExt;
use openfilter_core::bucket::{Rate, TokenBucket};
use openfilter_core::net::canonical;
use openfilter_core::opensro::{pack_name_problem, Pack, PackManifest};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_util::io::ReaderStream;

use crate::config::PacksSection;

/// One pack file, as it was when the filter started.
#[derive(Clone, Debug)]
pub struct PackFile {
    /// The file's name.
    pub name: String,
    /// Where it is.
    pub path: PathBuf,
    /// Its size in bytes.
    pub size: u64,
    /// When it was last changed.
    pub modified: SystemTime,
    /// The SHA-256 of the whole file.
    pub sha256: [u8; 32],
}

impl PackFile {
    /// The hash in lower-case hex.
    pub fn sha256_hex(&self) -> String {
        hex(&self.sha256)
    }
}

/// Bytes as lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        out.push_str(&format!("{b:02x}"));
    }
    out
}

fn hash_file(path: &Path) -> std::io::Result<[u8; 32]> {
    let mut file = std::fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(hasher.finalize().as_slice());
    Ok(out)
}

/// The key packs are ordered by: OpenSRO's cascade (asset_packs.md, rule 2)
/// is by file stem, lower-cased, compared code point by code point, a tie
/// broken by the exact file name in byte order. Later in that order wins,
/// and a manifest lists the lowest first.
fn cascade_key(name: &str) -> (String, String) {
    // A pack name ends in a 4-byte extension (.pk3 or .zip).
    let stem = &name[..name.len().saturating_sub(4)];
    (stem.to_ascii_lowercase(), name.to_string())
}

/// Reads the pack folder: every file in it must be a pack. Folders and
/// dot-files are skipped; anything else that is not a valid pack name stops
/// the filter, as it stops OpenSRO's server, because clients could not be
/// given what the operator meant them to have.
pub fn scan(dir: &Path) -> Result<Vec<PackFile>, String> {
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("the pack folder {}: {e}", dir.display()))?;
    let mut packs: Vec<PackFile> = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("the pack folder {}: {e}", dir.display()))?;
        let path = entry.path();
        let Some(name) = entry.file_name().to_str().map(str::to_string) else {
            return Err(format!("{}: the name is not text", path.display()));
        };
        // Following a link: a pack may be a link to a file kept elsewhere.
        let meta = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.is_dir() || name.starts_with('.') {
            continue;
        }
        if let Some(why) = pack_name_problem(&name) {
            return Err(format!("{}: {why}", path.display()));
        }
        if packs.iter().any(|p| p.name.eq_ignore_ascii_case(&name)) {
            return Err(format!(
                "{}: two packs have this name when case is ignored",
                path.display()
            ));
        }
        let modified = meta
            .modified()
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let sha256 = hash_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        // A file that changed while it was read would be named with a hash
        // it no longer has.
        let after = std::fs::metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if after.len() != meta.len() || after.modified().ok() != Some(modified) {
            return Err(format!(
                "{}: changed while it was being read",
                path.display()
            ));
        }
        packs.push(PackFile {
            name,
            path,
            size: meta.len(),
            modified,
            sha256,
        });
    }
    packs.sort_by_key(|p| cascade_key(&p.name));
    Ok(packs)
}

/// The manifest that names `packs` (already in cascade order) to clients.
pub fn manifest(packs: &[PackFile], section: &PacksSection) -> Result<PackManifest, String> {
    let http_port = match (section.listen, section.public_port) {
        (Some(_), Some(port)) => port,
        (Some(listen), None) => listen.port(),
        (None, _) => 0,
    };
    let base = section
        .base_url
        .as_deref()
        .map(|b| b.trim_end_matches('/').to_string());
    let manifest = PackManifest {
        required: true,
        local_extras: section.local_extras,
        http_port,
        packs: packs
            .iter()
            .map(|p| Pack {
                name: p.name.clone(),
                size: p.size,
                sha256: p.sha256,
                url: base
                    .as_ref()
                    .map(|b| format!("{b}/{}", p.name))
                    .unwrap_or_default(),
            })
            .collect(),
    };
    manifest.check()?;
    Ok(manifest)
}

/// One pack as the API lists it.
#[derive(Clone, Debug, Serialize)]
pub struct PackInfo {
    /// The file's name.
    pub name: String,
    /// Its size in bytes.
    pub size: u64,
    /// Its SHA-256, in hex.
    pub sha256: String,
}

/// The listing for the API, lowest layer first.
pub fn listing(packs: &[PackFile]) -> Vec<PackInfo> {
    packs
        .iter()
        .map(|p| PackInfo {
            name: p.name.clone(),
            size: p.size,
            sha256: p.sha256_hex(),
        })
        .collect()
}

/// Which bytes a request asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ByteRange {
    /// The whole file.
    Full,
    /// `start..=end`.
    Partial {
        /// The first byte.
        start: u64,
        /// The last byte, inclusive.
        end: u64,
    },
    /// A range that lies outside the file.
    Unsatisfiable,
}

/// Reads a `Range` header against a file of `size` bytes. One range is
/// honoured; a header this does not understand, or that names several
/// ranges, is answered with the whole file, as HTTP allows.
pub fn parse_range(header: Option<&str>, size: u64) -> ByteRange {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else {
        return ByteRange::Full;
    };
    if spec.contains(',') {
        return ByteRange::Full;
    }
    let Some((first, last)) = spec.split_once('-') else {
        return ByteRange::Full;
    };
    let (first, last) = (first.trim(), last.trim());
    if first.is_empty() {
        // "-n": the last n bytes.
        let Ok(n) = last.parse::<u64>() else {
            return ByteRange::Full;
        };
        if n == 0 || size == 0 {
            return ByteRange::Unsatisfiable;
        }
        return ByteRange::Partial {
            start: size.saturating_sub(n),
            end: size - 1,
        };
    }
    let Ok(start) = first.parse::<u64>() else {
        return ByteRange::Full;
    };
    if start >= size {
        return ByteRange::Unsatisfiable;
    }
    let end = if last.is_empty() {
        size - 1
    } else {
        match last.parse::<u64>() {
            Ok(end) if end >= start => end.min(size - 1),
            _ => return ByteRange::Full,
        }
    };
    ByteRange::Partial { start, end }
}

struct RequestLimiter {
    rate: Rate,
    buckets: HashMap<IpAddr, TokenBucket>,
}

/// The pack listener's state.
pub struct PackHost {
    packs: Vec<PackFile>,
    started: Instant,
    downloads: Arc<Semaphore>,
    max_per_ip: u32,
    per_ip: Mutex<HashMap<IpAddr, u32>>,
    requests: Mutex<RequestLimiter>,
}

/// One address's place among its downloads, given back when dropped.
struct IpSlot {
    host: Arc<PackHost>,
    ip: IpAddr,
}

impl Drop for IpSlot {
    fn drop(&mut self) {
        let mut per_ip = self.host.per_ip.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = per_ip.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                per_ip.remove(&self.ip);
            }
        }
    }
}

impl PackHost {
    /// A host for `packs` under the limits of `section`.
    pub fn new(packs: Vec<PackFile>, section: &PacksSection) -> Arc<PackHost> {
        let per_minute = section.requests_per_minute.max(1);
        Arc::new(PackHost {
            packs,
            started: Instant::now(),
            downloads: Arc::new(Semaphore::new(section.max_downloads.max(1) as usize)),
            max_per_ip: section.max_downloads_per_ip.max(1),
            per_ip: Mutex::new(HashMap::new()),
            requests: Mutex::new(RequestLimiter {
                rate: Rate {
                    burst: per_minute,
                    per_second: f64::from(per_minute) / 60.0,
                },
                buckets: HashMap::new(),
            }),
        })
    }

    /// The router: `GET` and `HEAD /packs/<name>`, nothing else.
    pub fn router(self: &Arc<Self>) -> Router {
        Router::new()
            .route("/packs/{name}", get(serve_pack))
            .with_state(Arc::clone(self))
    }

    fn request_allowed(&self, ip: IpAddr) -> bool {
        let now = self.started.elapsed().as_millis() as u64;
        let mut limiter = self.requests.lock().unwrap_or_else(|e| e.into_inner());
        let rate = limiter.rate;
        // Forget the addresses whose budget is full again before the table
        // can grow without bound.
        if limiter.buckets.len() >= 10_000 {
            limiter.buckets.retain(|_, b| !b.is_full(&rate, now));
        }
        limiter
            .buckets
            .entry(ip)
            .or_insert_with(|| TokenBucket::new(&rate, now))
            .try_take(&rate, now, 1.0)
    }

    fn take_ip_slot(self: &Arc<Self>, ip: IpAddr) -> Option<IpSlot> {
        let mut per_ip = self.per_ip.lock().unwrap_or_else(|e| e.into_inner());
        let n = per_ip.entry(ip).or_insert(0);
        if *n >= self.max_per_ip {
            return None;
        }
        *n += 1;
        Some(IpSlot {
            host: Arc::clone(self),
            ip,
        })
    }
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    (status, text).into_response()
}

fn busy(text: &'static str, status: StatusCode) -> Response {
    let mut response = plain(status, text);
    response
        .headers_mut()
        .insert(RETRY_AFTER, HeaderValue::from_static("5"));
    response
}

async fn serve_pack(
    State(host): State<Arc<PackHost>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    UrlPath(name): UrlPath<String>,
    headers: HeaderMap,
) -> Response {
    let ip = canonical(peer.ip());
    if !host.request_allowed(ip) {
        return busy("too many requests", StatusCode::TOO_MANY_REQUESTS);
    }
    // Exactly the names the manifest gives, case-sensitive. The name is only
    // ever compared, never joined to a path.
    let Some(pack) = host.packs.iter().find(|p| p.name == name) else {
        return plain(StatusCode::NOT_FOUND, "no such pack");
    };

    // The file must still be the one that was hashed.
    let unchanged = match tokio::fs::metadata(&pack.path).await {
        Ok(meta) => meta.len() == pack.size && meta.modified().ok() == Some(pack.modified),
        Err(_) => false,
    };
    if !unchanged {
        tracing::error!(
            pack = %pack.name,
            "a pack changed on disk since the filter started; restart the filter to name the new one"
        );
        return plain(
            StatusCode::SERVICE_UNAVAILABLE,
            "this pack is being replaced",
        );
    }

    let etag = format!("\"{}\"", pack.sha256_hex());
    let text = |name| {
        headers
            .get(name)
            .and_then(|v: &HeaderValue| v.to_str().ok())
    };
    // A range is honoured only for the version the client already has part of.
    let range_header = match text(IF_RANGE) {
        Some(condition) if condition.trim() != etag => None,
        _ => text(RANGE),
    };
    let range = parse_range(range_header, pack.size);

    let mut response_headers = HeaderMap::new();
    response_headers.insert(
        CONTENT_TYPE,
        HeaderValue::from_static("application/octet-stream"),
    );
    response_headers.insert(ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(value) = HeaderValue::from_str(&etag) {
        response_headers.insert(ETAG, value);
    }
    response_headers.insert(
        "x-content-type-options",
        HeaderValue::from_static("nosniff"),
    );

    let (status, start, len) = match range {
        ByteRange::Full => (StatusCode::OK, 0, pack.size),
        ByteRange::Partial { start, end } => {
            let value = format!("bytes {start}-{end}/{}", pack.size);
            if let Ok(value) = HeaderValue::from_str(&value) {
                response_headers.insert(CONTENT_RANGE, value);
            }
            (StatusCode::PARTIAL_CONTENT, start, end - start + 1)
        }
        ByteRange::Unsatisfiable => {
            if let Ok(value) = HeaderValue::from_str(&format!("bytes */{}", pack.size)) {
                response_headers.insert(CONTENT_RANGE, value);
            }
            return (
                StatusCode::RANGE_NOT_SATISFIABLE,
                response_headers,
                "range not satisfiable",
            )
                .into_response();
        }
    };
    response_headers.insert(CONTENT_LENGTH, HeaderValue::from(len));

    if method == Method::HEAD {
        return (status, response_headers).into_response();
    }

    // A download takes one of the host's places and one of its address's.
    let Some(slot) = host.take_ip_slot(ip) else {
        return busy(
            "too many downloads from this address",
            StatusCode::TOO_MANY_REQUESTS,
        );
    };
    let permit: OwnedSemaphorePermit = match Arc::clone(&host.downloads).try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => return busy("the pack host is busy", StatusCode::SERVICE_UNAVAILABLE),
    };

    let mut file = match tokio::fs::File::open(&pack.path).await {
        Ok(file) => file,
        Err(_) => {
            return plain(
                StatusCode::SERVICE_UNAVAILABLE,
                "this pack is being replaced",
            )
        }
    };
    if start > 0 && file.seek(std::io::SeekFrom::Start(start)).await.is_err() {
        return plain(
            StatusCode::SERVICE_UNAVAILABLE,
            "this pack is being replaced",
        );
    }
    tracing::info!(pack = %pack.name, ip = %ip, start, bytes = len, "client pack served");
    // The places are held for as long as the body is being sent.
    let held = (permit, slot);
    let stream = ReaderStream::new(file.take(len)).map(move |chunk| {
        let _ = &held;
        chunk
    });
    (status, response_headers, Body::from_stream(stream)).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openfilter-packs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn section(toml_text: &str) -> PacksSection {
        toml::from_str(toml_text).unwrap()
    }

    #[test]
    fn hex_is_lower_case_and_padded() {
        assert_eq!(hex(&[0x00, 0x0f, 0xa0, 0xff]), "000fa0ff");
    }

    #[test]
    fn hashes_a_file() {
        let dir = temp_dir("hash");
        let path = dir.join("a.pk3");
        std::fs::write(&path, b"abc").unwrap();
        // SHA-256("abc"), FIPS 180-2's own example.
        assert_eq!(
            hex(&hash_file(&path).unwrap()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scans_a_folder_into_cascade_order() {
        let dir = temp_dir("scan");
        for name in [
            "z_last.pk3",
            "B_mid.zip",
            "a_first.pk3",
            "pack9.pk3",
            "pack10.pk3",
        ] {
            std::fs::write(dir.join(name), name.as_bytes()).unwrap();
        }
        std::fs::write(dir.join(".hidden"), b"x").unwrap();
        std::fs::create_dir(dir.join("sub")).unwrap();
        let packs = scan(&dir).unwrap();
        let names: Vec<&str> = packs.iter().map(|p| p.name.as_str()).collect();
        // By stem, lower-cased, as text: pack10 before pack9.
        assert_eq!(
            names,
            [
                "a_first.pk3",
                "B_mid.zip",
                "pack10.pk3",
                "pack9.pk3",
                "z_last.pk3"
            ]
        );
        assert_eq!(packs[0].size, "a_first.pk3".len() as u64);
        assert_eq!(
            packs[0].sha256,
            hash_file(&dir.join("a_first.pk3")).unwrap()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_is_not_a_pack_stops_the_scan() {
        for bad in ["readme.txt", "Data.pk3", "old.pk2", "a b.pk3"] {
            let dir = temp_dir("bad");
            std::fs::write(dir.join("ok.pk3"), b"x").unwrap();
            std::fs::write(dir.join(bad), b"x").unwrap();
            let e = scan(&dir).unwrap_err();
            assert!(e.contains(bad), "{bad}: {e}");
            let _ = std::fs::remove_dir_all(&dir);
        }
        assert!(scan(Path::new("/no/such/openfilter/folder")).is_err());
    }

    #[test]
    fn the_same_stem_is_ordered_by_the_whole_name() {
        assert!(cascade_key("a.pk3") < cascade_key("a.zip"));
        assert!(cascade_key("A.pk3") < cascade_key("b.pk3"));
        assert!(cascade_key("a.zip") < cascade_key("B.pk3"));
    }

    #[test]
    fn builds_the_manifest() {
        let dir = temp_dir("manifest");
        std::fs::write(dir.join("b.pk3"), b"bb").unwrap();
        std::fs::write(dir.join("a.pk3"), b"a").unwrap();
        let packs = scan(&dir).unwrap();

        let own = manifest(&packs, &section("dir = \"p\"\nlisten = \"0.0.0.0:15780\"")).unwrap();
        assert!(own.required);
        assert!(!own.local_extras);
        assert_eq!(own.http_port, 15780);
        assert_eq!(own.packs.len(), 2);
        assert_eq!(own.packs[0].name, "a.pk3");
        assert_eq!(own.packs[0].size, 1);
        assert_eq!(own.packs[0].url, "");
        own.encode().unwrap();

        let forwarded = manifest(
            &packs,
            &section(
                "dir = \"p\"\nlisten = \"0.0.0.0:8080\"\npublic_port = 15780\nlocal_extras = true",
            ),
        )
        .unwrap();
        assert_eq!(forwarded.http_port, 15780);
        assert!(forwarded.local_extras);

        let cdn = manifest(
            &packs,
            &section("dir = \"p\"\nbase_url = \"https://cdn.example.com/p/\""),
        )
        .unwrap();
        assert_eq!(cdn.http_port, 0);
        assert_eq!(cdn.packs[1].url, "https://cdn.example.com/p/b.pk3");
        cdn.encode().unwrap();

        // An empty folder names no packs but still says "exactly these".
        let empty = manifest(&[], &section("dir = \"p\"\nlisten = \"0.0.0.0:15780\"")).unwrap();
        assert!(empty.required && empty.packs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_ranges() {
        use ByteRange::*;
        assert_eq!(parse_range(None, 100), Full);
        assert_eq!(
            parse_range(Some("bytes=0-"), 100),
            Partial { start: 0, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=40-"), 100),
            Partial { start: 40, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=40-49"), 100),
            Partial { start: 40, end: 49 }
        );
        assert_eq!(
            parse_range(Some("bytes=40-400"), 100),
            Partial { start: 40, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=99-99"), 100),
            Partial { start: 99, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=-10"), 100),
            Partial { start: 90, end: 99 }
        );
        assert_eq!(
            parse_range(Some("bytes=-500"), 100),
            Partial { start: 0, end: 99 }
        );
        assert_eq!(parse_range(Some("bytes=100-"), 100), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=-0"), 100), Unsatisfiable);
        assert_eq!(parse_range(Some("bytes=0-"), 0), Unsatisfiable);
        // What is not understood is answered with the whole file.
        for odd in [
            "items=0-5",
            "bytes=5-2",
            "bytes=a-b",
            "bytes=0-5,10-15",
            "bytes=",
            "bytes=5",
        ] {
            assert_eq!(parse_range(Some(odd), 100), Full, "{odd}");
        }
    }
}
