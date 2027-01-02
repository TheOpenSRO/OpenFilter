//! The REST API and the web panel.
//!
//! Everything an operator can do, the panel does through this API, and so
//! can any other program: another filter's tooling, a Discord bot, a web
//! site. `docs/API.md` describes every route.
//!
//! Who may use it is decided in three steps, in this order:
//!
//! 1. **The address.** A request from an address outside `[admin] allow` is
//!    refused before anything else is looked at.
//! 2. **The token.** Every route but `/api/v1/health` needs
//!    `Authorization: Bearer <token>`. Tokens are random, shown once by
//!    `openfilter token`, and only their SHA-256 is in the configuration.
//!    There is no "no token on loopback" mode: a page open in the operator's
//!    browser can make requests to loopback, and without a token it could
//!    place bans.
//! 3. **The role.** A `read` token reads; only an `admin` token changes
//!    anything.
//!
//! An address that keeps presenting wrong tokens is refused for a while
//! without its tokens being looked at.

use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use axum::body::Bytes;
use axum::extract::rejection::JsonRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path, Query, RawQuery, Request, State};
use axum::http::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_TYPE};
use axum::http::Method;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{any, delete, get, post, put};
use axum::{Extension, Json, Router};
use futures_util::Stream;
use openfilter_core::accounts::{account_key, account_name_problem};
use openfilter_core::bucket::{Rate, TokenBucket};
use openfilter_core::chat::MuteKind;
use openfilter_core::net::{any_contains, canonical, Cidr};
use openfilter_proxy::Hub;
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::watch;

use crate::assets::Assets;
use crate::automations::Automator;
use crate::config::{Config, Role};
use crate::control::{self, Access, Control, ControlError};
use crate::packs::PackInfo;
use crate::schedule::Scheduler;
use openfilter_core::event::Event;

/// The filter's version.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Wrong tokens one address may present: ten at once, then one every six
/// seconds.
const AUTH_FAILURES: Rate = Rate {
    burst: 10,
    per_second: 1.0 / 6.0,
};

/// The largest request body the API reads.
const MAX_BODY: usize = 16 * 1024;
/// The most events one request lists.
const MAX_EVENTS: usize = 1_000;
/// The longest ban reason kept.
const MAX_REASON: usize = 200;

const INDEX_HTML: &str = include_str!("../ui/index.html");
const APP_JS: &str = concat!(
    include_str!("../ui/model.js"),
    "\n",
    include_str!("../ui/inspector-stats.js"),
    "\n",
    include_str!("../ui/inspector.js"),
    "\n",
    include_str!("../ui/app.js"),
    "\n",
    include_str!("../ui/releases.js"),
    "\n",
    include_str!("../ui/designer.js"),
    "\n",
    include_str!("../ui/map.js")
);
const APP_CSS: &str = concat!(
    include_str!("../ui/app.css"),
    "\n",
    include_str!("../ui/inspector.css")
);

mod inspection;
mod paging;
mod releases_api;

use paging::{any_holds, by, by_text, PageQuery, Roster};

/// How long the game server's list of players serves every page that shows
/// it, before it is read again.
const ROSTER_FOR: std::time::Duration = std::time::Duration::from_secs(5);

/// Who a request comes from.
#[derive(Clone, Debug)]
pub struct Identity {
    /// The token's name.
    pub name: String,
    /// What it may do.
    pub role: Role,
}

struct Token {
    name: String,
    sha256: [u8; 32],
    role: Role,
}

/// The API's state.
pub struct Admin {
    hub: Arc<Hub>,
    config_path: PathBuf,
    assets: Mutex<Arc<Assets>>,
    render_slots: Arc<tokio::sync::Semaphore>,
    /// The configuration in force, for `/config` and to tell what a reload
    /// could not apply.
    running: Mutex<Config>,
    allow: Vec<Cidr>,
    tokens: Vec<Token>,
    packs: Vec<PackInfo>,
    /// The pack manifest's payload, carried over a reload.
    packs_answer: Option<Vec<u8>>,
    failures: Mutex<HashMap<IpAddr, TokenBucket>>,
    started: Instant,
    shutdown: watch::Receiver<bool>,
    /// The game server's control API, when `[control]` names it.
    control: Option<Control>,
    /// Who is in the world, as the game server last said, and when. Held
    /// while it is asked, so that many viewers ask once.
    roster: tokio::sync::Mutex<Option<(Instant, Option<Arc<Roster>>)>>,
    /// Held while the configuration file is read or replaced.
    editing: tokio::sync::Mutex<()>,
    /// The planned operations.
    scheduler: Arc<Scheduler>,
    /// The automations.
    automator: Arc<Automator>,
    rewarder: Arc<crate::rewards::Rewarder>,
    ranker: Arc<crate::rankings::Ranker>,
    gamelog: Arc<crate::gamelog::GameLog>,
    games: Arc<crate::chatgames::Host>,
    /// The launcher's releases, when `[releases]` is there.
    releases: Option<Arc<crate::releases::Releases>>,
}

/// What runs beside the API and is managed through it.
pub struct Workers {
    /// The planned operations.
    pub scheduler: Arc<Scheduler>,
    /// The automations.
    pub automator: Arc<Automator>,
    /// Silk per hour.
    pub rewarder: Arc<crate::rewards::Rewarder>,
    /// The rankings.
    pub ranker: Arc<crate::rankings::Ranker>,
    /// The game log.
    pub gamelog: Arc<crate::gamelog::GameLog>,
    /// The chat games.
    pub games: Arc<crate::chatgames::Host>,
    /// The launcher's releases.
    pub releases: Option<Arc<crate::releases::Releases>>,
}

fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out.copy_from_slice(Sha256::digest(bytes).as_slice());
    out
}

/// The SHA-256 of a token, in hex: what the configuration stores.
pub fn token_hash_hex(token: &str) -> String {
    crate::packs::hex(&sha256(token.as_bytes()))
}

fn unhex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, pair) in s.as_bytes().chunks(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out[i] = (hi * 16 + lo) as u8;
    }
    Some(out)
}

/// Compares two hashes in time that does not depend on where they differ.
fn same(a: &[u8; 32], b: &[u8; 32]) -> bool {
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn error(status: StatusCode, message: &str) -> Response {
    (status, Json(json!({ "error": message }))).into_response()
}

impl Admin {
    /// The API's state for a validated `config`.
    pub fn new(
        hub: Arc<Hub>,
        config_path: PathBuf,
        config: Config,
        packs: Vec<PackInfo>,
        packs_answer: Option<Vec<u8>>,
        shutdown: watch::Receiver<bool>,
        workers: Workers,
    ) -> Arc<Admin> {
        let tokens = config
            .admin
            .tokens
            .iter()
            .filter_map(|t| {
                Some(Token {
                    name: t.name.clone(),
                    sha256: unhex(&t.sha256)?,
                    role: t.role,
                })
            })
            .collect();
        Arc::new(Admin {
            hub,
            // Validated before this is called; a bad one means no client.
            control: config.control().ok().flatten(),
            roster: tokio::sync::Mutex::new(None),
            editing: tokio::sync::Mutex::new(()),
            assets: Mutex::new(Assets::load(&config_path, config.assets.as_ref())),
            render_slots: Arc::new(tokio::sync::Semaphore::new(4)),
            config_path,
            allow: config.admin.allow.clone(),
            tokens,
            running: Mutex::new(config),
            packs,
            packs_answer,
            failures: Mutex::new(HashMap::new()),
            started: Instant::now(),
            shutdown,
            scheduler: workers.scheduler,
            automator: workers.automator,
            rewarder: workers.rewarder,
            ranker: workers.ranker,
            gamelog: workers.gamelog,
            games: workers.games,
            releases: workers.releases,
        })
    }

    fn authenticate(&self, ip: IpAddr, headers: &HeaderMap) -> Result<Identity, Response> {
        let now = self.started.elapsed().as_millis() as u64;
        {
            let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(bucket) = failures.get_mut(&ip) {
                if bucket.available(&AUTH_FAILURES, now) < 1.0 {
                    return Err(error(
                        StatusCode::TOO_MANY_REQUESTS,
                        "too many wrong tokens from this address; wait a minute",
                    ));
                }
            }
        }
        let presented = headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim);
        let Some(presented) = presented else {
            // No token at all is not a guess: the panel's first request.
            return Err(error(
                StatusCode::UNAUTHORIZED,
                "send Authorization: Bearer <token>",
            ));
        };
        let hash = sha256(presented.as_bytes());
        // Every token is compared, so the time taken does not say which.
        let mut found: Option<&Token> = None;
        for token in &self.tokens {
            if same(&token.sha256, &hash) {
                found = Some(token);
            }
        }
        match found {
            Some(token) => Ok(Identity {
                name: token.name.clone(),
                role: token.role,
            }),
            None => {
                let mut failures = self.failures.lock().unwrap_or_else(|e| e.into_inner());
                if failures.len() >= 10_000 {
                    failures.retain(|_, b| !b.is_full(&AUTH_FAILURES, now));
                }
                failures
                    .entry(ip)
                    .or_insert_with(|| TokenBucket::new(&AUTH_FAILURES, now))
                    .try_take(&AUTH_FAILURES, now, 1.0);
                tracing::warn!(ip = %ip, "a wrong API token was presented");
                Err(error(StatusCode::UNAUTHORIZED, "unknown token"))
            }
        }
    }

    /// The router for the API and the panel.
    pub fn router(self: &Arc<Self>) -> Router {
        let api = Router::new()
            .route("/health", get(health))
            .route("/whoami", get(whoami))
            .route("/status", get(status))
            .route("/inspect/assets", post(inspection::lookup))
            .route("/releases", get(releases_api::view))
            .route("/releases/settings", post(releases_api::settings))
            .route("/releases/remove", post(releases_api::remove))
            .route("/releases/start", post(releases_api::start))
            .route("/releases/kind", post(releases_api::kind))
            .route("/releases/undo", post(releases_api::undo))
            .route("/releases/incoming", post(releases_api::incoming))
            .route("/releases/uploads", post(releases_api::begin))
            .route(
                "/releases/uploads/{id}",
                get(releases_api::ended)
                    .put(releases_api::part)
                    .post(releases_api::finish)
                    .delete(releases_api::cancel),
            )
            .route("/releases/publish", post(releases_api::publish))
            .route("/releases/key/generate", post(releases_api::generate_key))
            .route(
                "/releases/design",
                get(releases_api::design).put(releases_api::set_design),
            )
            .route("/releases/design/look", post(releases_api::take_look))
            .route("/releases/design/files", post(releases_api::add_asset))
            .route("/releases/design/files/{hash}", get(releases_api::asset))
            .route(
                "/releases/start-window",
                axum::routing::put(releases_api::set_start_window),
            )
            .route(
                "/releases/launcher",
                axum::routing::put(releases_api::set_launcher),
            )
            .route("/releases/launcher/build", post(releases_api::build))
            .route(
                "/releases/launcher/icon",
                get(releases_api::icon).put(releases_api::set_icon),
            )
            .route("/releases/launcher/{system}", get(releases_api::built))
            .route("/releases/programs", post(releases_api::fetch_programs))
            .route(
                "/releases/programs/{system}",
                axum::routing::put(releases_api::set_program),
            )
            .route(
                "/releases/key",
                axum::routing::put(releases_api::set_key).delete(releases_api::forget_key),
            )
            .route(
                "/releases/notices",
                get(releases_api::notices).put(releases_api::set_notices),
            )
            .route("/inspect/icon/{kind}/{id}", get(inspection::icon))
            .route("/inspect/model/{name}", get(inspection::model))
            .route("/map", get(map_regions))
            .route("/map/players", get(map_players))
            .route("/map/tiles/{span}/{id}", get(map_tile))
            .route("/sessions", get(sessions))
            .route("/sessions/{id}", delete(kick))
            .route("/bans", get(bans).post(ban).delete(unban))
            .route(
                "/account-bans",
                get(account_bans).post(ban_account).delete(unban_account),
            )
            .route("/accounts", get(accounts))
            .route("/accounts/{name}", get(account))
            .route("/records", get(records))
            .route("/accounts/{name}/sessions", delete(kick_account))
            .route("/characters/{name}/sessions", delete(kick_character))
            .route("/chat", get(chat))
            .route("/mutes", get(mutes).post(mute).delete(unmute))
            .route("/maintenance", get(maintenance).put(set_maintenance))
            .route("/metrics", get(metrics))
            .route("/history", get(history))
            .route("/top", get(top))
            .route("/opcodes", get(opcodes))
            .route("/opcodes/names", get(opcode_names))
            .route("/events", get(events))
            .route("/audit", get(audit))
            .route("/events/stream", get(events_stream))
            .route("/packs", get(packs))
            .route("/config", get(config).patch(edit_config))
            .route("/reload", post(reload))
            .route("/alerts/test", post(test_alerts))
            .route("/schedule", get(schedule_list).post(schedule_add))
            .route("/schedule/{id}", delete(schedule_remove))
            .route("/schedule/{id}/stop", post(schedule_stop))
            .route("/rankings", get(rankings).delete(rankings_reset))
            .route("/uniques", get(uniques))
            .route("/gamelog", get(gamelog))
            .route("/handout", post(handout))
            .route("/chatgames", get(chatgames_list).post(chatgame_add))
            .route("/chatgames/stop", post(chatgame_stop))
            .route(
                "/chatgames/{id}",
                put(chatgame_replace).delete(chatgame_remove),
            )
            .route("/chatgames/{id}/start", post(chatgame_start))
            .route("/automations", get(automations_list).post(automation_add))
            .route(
                "/automations/{id}",
                put(automation_replace).delete(automation_remove),
            )
            .route("/server/{*path}", any(server_control))
            .route("/site/status", get(site_status))
            .route("/site/online", get(site_online))
            .route("/site/rankings", get(site_rankings))
            .route("/site/uniques", get(site_uniques))
            .route("/site/events", get(site_events))
            .fallback(|| async { error(StatusCode::NOT_FOUND, "no such route") });
        Router::new()
            .route(
                "/",
                get(|| async { asset("text/html; charset=utf-8", INDEX_HTML) }),
            )
            .route(
                "/app.js",
                get(|| async { asset("text/javascript; charset=utf-8", APP_JS) }),
            )
            .route(
                "/app.css",
                get(|| async { asset("text/css; charset=utf-8", APP_CSS) }),
            )
            .nest("/api/v1", api)
            .fallback(|| async { error(StatusCode::NOT_FOUND, "no such route") })
            .layer(DefaultBodyLimit::max(MAX_BODY))
            .layer(middleware::from_fn_with_state(Arc::clone(self), guard))
            .with_state(Arc::clone(self))
    }
}

fn asset(content_type: &'static str, body: &'static str) -> Response {
    ([(CONTENT_TYPE, content_type)], body).into_response()
}

/// The door: the address, then the token, then the handler; and the headers
/// every answer carries.
async fn guard(
    State(admin): State<Arc<Admin>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    mut request: Request,
    next: Next,
) -> Response {
    let ip = canonical(peer.ip());
    let path = request.uri().path().to_string();
    let mut response = if !any_contains(&admin.allow, ip) {
        tracing::warn!(ip = %ip, "an address outside [admin] allow tried the API");
        error(StatusCode::FORBIDDEN, "this address may not use the API")
    } else if path.starts_with("/api/") && path != "/api/v1/health" {
        match admin.authenticate(ip, request.headers()) {
            Ok(identity)
                if identity.role == Role::Site
                    && !path.starts_with("/api/v1/site/")
                    && path != "/api/v1/whoami" =>
            {
                error(
                    StatusCode::FORBIDDEN,
                    "this token is a website's: it reads /api/v1/site/ only",
                )
            }
            Ok(identity) => {
                request.extensions_mut().insert(identity);
                next.run(request).await
            }
            Err(refused) => refused,
        }
    } else {
        next.run(request).await
    };
    let headers = response.headers_mut();
    for (name, value) in [
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob: data:; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'",
        ),
        ("x-frame-options", "DENY"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
    ] {
        headers.insert(name, HeaderValue::from_static(value));
    }
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn admin_only(identity: &Identity) -> Result<(), Response> {
    match identity.role {
        Role::Admin => Ok(()),
        Role::Read | Role::Site => Err(error(
            StatusCode::FORBIDDEN,
            "this token may read but not change anything",
        )),
    }
}

async fn health() -> Response {
    Json(json!({ "status": "ok", "version": VERSION })).into_response()
}

async fn whoami(Extension(identity): Extension<Identity>) -> Response {
    Json(json!({ "name": identity.name, "role": identity.role })).into_response()
}

#[derive(Serialize)]
struct ListenerView {
    name: String,
    bind: SocketAddr,
    upstream: String,
    mode: openfilter_proxy::Mode,
    proxy_header: bool,
    shared_links: usize,
}

fn assets(admin: &Admin) -> Arc<Assets> {
    admin
        .assets
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

async fn map_regions(State(admin): State<Arc<Admin>>) -> Response {
    let map = assets(&admin);
    Json(json!({"regions":map.regions(),"layers":map.layers()})).into_response()
}

// Project the control roster onto the indexed artwork without passing account,
// device or connection information to the map.
async fn map_players(State(admin): State<Arc<Admin>>) -> Response {
    let Some(client) = &admin.control else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Control API unavailable");
    };
    let Ok(answer) = client.call("GET", "players", None).await else {
        return error(StatusCode::BAD_GATEWAY, "Player positions unavailable");
    };
    let Ok(body) = serde_json::from_slice::<serde_json::Value>(&answer.body) else {
        return error(StatusCode::BAD_GATEWAY, "Invalid player snapshot");
    };
    let Some(players) = body["players"].as_array().filter(|_| answer.status == 200) else {
        return error(StatusCode::BAD_GATEWAY, "Player list unavailable");
    };
    let map = assets(&admin);
    let rows: Vec<_> = players
        .iter()
        .map(|p| {
            json!({
                "name":p["name"],"level":p["level"],"bot":p["bot"],"zone":p["zone"],
                "local":p["local"],"layer":map.layer(&p["local"])
            })
        })
        .collect();
    Json(json!({"players":rows})).into_response()
}

async fn map_tile(State(admin): State<Arc<Admin>>, Path((span, id)): Path<(u8, u32)>) -> Response {
    let Ok(_slot) = admin.render_slots.acquire().await else {
        return error(StatusCode::SERVICE_UNAVAILABLE, "Map unavailable");
    };
    let map = assets(&admin);
    match tokio::task::spawn_blocking(move || map.render(span, id)).await {
        Ok(Some(bytes)) => ([(CONTENT_TYPE, "image/png")], bytes).into_response(),
        _ => error(StatusCode::NOT_FOUND, "No such map tile"),
    }
}

async fn status(State(admin): State<Arc<Admin>>) -> Response {
    let listeners: Vec<ListenerView> = admin
        .running
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .listeners
        .iter()
        .map(|l| ListenerView {
            name: l.name.clone(),
            bind: l.bind,
            upstream: l.upstream.clone(),
            mode: l.mode,
            proxy_header: l.proxy_header,
            shared_links: l.shared_links,
        })
        .collect();
    let policy = admin.hub.policy();
    Json(json!({
        "version": VERSION,
        "now_unix": admin.hub.now_unix(),
        "stats": admin.hub.stats(),
        "listeners": listeners,
        "bans": admin.hub.bans().len(),
        "account_bans": admin.hub.account_bans().len(),
        "mutes": admin.hub.mutes().len(),
        "maintenance": admin.hub.maintenance(),
        "map": assets(&admin).status(),
        "packs": admin.packs.len(),
        "control": admin.control.is_some(),
        "alerts": admin.running.lock().unwrap_or_else(|e| e.into_inner()).alerts.len(),
        "silk_per_hour": admin.rewarder.state(),
        "answers": {
            "theme": policy.edge_theme.is_some(),
            "packs": policy.edge_packs.is_some(),
        },
    }))
    .into_response()
}

impl Admin {
    /// Who is in the world, at most [`ROSTER_FOR`] old; `None` when there is
    /// no game server to ask, or it does not say.
    async fn roster(&self) -> Option<Arc<Roster>> {
        let client = self.control.as_ref()?;
        let mut kept = self.roster.lock().await;
        if let Some((at, roster)) = &*kept {
            if at.elapsed() < ROSTER_FOR {
                return roster.clone();
            }
        }
        let answer = client.call("GET", "players", None).await.ok();
        let roster = match answer.filter(|a| a.status == 200) {
            Some(a) => tokio::task::spawn_blocking(move || Roster::read(&a.body))
                .await
                .ok()
                .flatten()
                .map(Arc::new),
            None => None,
        };
        *kept = Some((Instant::now(), roster.clone()));
        roster
    }
}

/// Answers with what `work` makes of a long list, away from the threads that
/// carry the players' traffic.
async fn listed(
    work: impl FnOnce() -> Result<serde_json::Value, String> + Send + 'static,
) -> Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(answer)) => Json(answer).into_response(),
        Ok(Err(why)) => error(StatusCode::BAD_REQUEST, &why),
        Err(_) => error(StatusCode::INTERNAL_SERVER_ERROR, "the list failed"),
    }
}

async fn sessions(State(admin): State<Arc<Admin>>, Query(query): Query<PageQuery>) -> Response {
    if query.is_whole() {
        return Json(json!({ "sessions": admin.hub.sessions() })).into_response();
    }
    let roster = admin.roster().await;
    listed(move || paging::session_page(&query, admin.hub.sessions(), roster.as_deref())).await
}

async fn kick(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<u64>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    if admin.hub.kick(id, &identity.name) {
        Json(json!({ "kicked": id })).into_response()
    } else {
        error(StatusCode::NOT_FOUND, "no such session")
    }
}

/// When a ban or a mute ends, for sorting: one without an end comes last.
fn ends(expires_unix: Option<u64>) -> u64 {
    expires_unix.unwrap_or(u64::MAX)
}

async fn bans(State(admin): State<Arc<Admin>>, Query(query): Query<PageQuery>) -> Response {
    listed(move || {
        let all = admin.hub.bans();
        if query.is_whole() {
            return Ok(json!({ "bans": all }));
        }
        let total = all.len();
        let (rows, matched) = query.cut(
            all,
            |b, q| any_holds([b.target.to_string().as_str(), &b.reason, &b.by], q),
            |column| {
                Some(match column {
                    "target" => Box::new(|a, b| {
                        paging::natural(&a.target.to_string(), &b.target.to_string())
                    }),
                    "reason" => by_text(|b: &openfilter_core::gate::Ban| &b.reason),
                    "by" => by_text(|b: &openfilter_core::gate::Ban| &b.by),
                    "placed" => {
                        by(|b: &openfilter_core::gate::Ban| std::cmp::Reverse(b.created_unix))
                    }
                    "ends" => by(|b: &openfilter_core::gate::Ban| ends(b.expires_unix)),
                    _ => return None,
                })
            },
        )?;
        Ok(json!({ "bans": rows, "matched": matched, "total": total }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BanRequest {
    /// An address or a range.
    target: String,
    /// Why.
    #[serde(default)]
    reason: String,
    /// For how long (omit: until lifted).
    duration_secs: Option<u64>,
}

async fn ban(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<BanRequest>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(request) = match body {
        Ok(body) => body,
        // The rejection's own status: 413 for a body past the limit, 415 for
        // a body that is not JSON, 400 or 422 for JSON that does not fit.
        Err(e) => return error(e.status(), &e.body_text()),
    };
    let target: Cidr = match request.target.parse() {
        Ok(target) => target,
        Err(why) => return error(StatusCode::BAD_REQUEST, &why),
    };
    // A ban on everybody is a typing error, not a ban.
    if target.prefix() == 0 {
        return error(
            StatusCode::BAD_REQUEST,
            "a /0 range is every address; to refuse everybody, stop the listener",
        );
    }
    if request.duration_secs == Some(0) {
        return error(
            StatusCode::BAD_REQUEST,
            "duration_secs must be above 0 (leave it out to ban until lifted)",
        );
    }
    let reason: String = request
        .reason
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_REASON)
        .collect();
    let placed = admin
        .hub
        .ban(target, reason.trim(), &identity.name, request.duration_secs);
    (StatusCode::CREATED, Json(json!({ "ban": placed }))).into_response()
}

#[derive(Deserialize)]
struct UnbanQuery {
    target: String,
}

async fn unban(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Query(query): Query<UnbanQuery>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let target: Cidr = match query.target.parse() {
        Ok(target) => target,
        Err(why) => return error(StatusCode::BAD_REQUEST, &why),
    };
    if admin.hub.unban(&target, &identity.name) {
        Json(json!({ "unbanned": target })).into_response()
    } else {
        error(StatusCode::NOT_FOUND, "no ban on exactly that target")
    }
}

async fn account_bans(State(admin): State<Arc<Admin>>, Query(query): Query<PageQuery>) -> Response {
    listed(move || {
        let all = admin.hub.account_bans();
        if query.is_whole() {
            return Ok(json!({ "bans": all }));
        }
        let total = all.len();
        let (rows, matched) = query.cut(
            all,
            |b, q| any_holds([b.account.as_str(), &b.reason, &b.by], q),
            |column| {
                Some(match column {
                    "account" => by_text(|b: &openfilter_core::accounts::AccountBan| &b.account),
                    "reason" => by_text(|b: &openfilter_core::accounts::AccountBan| &b.reason),
                    "by" => by_text(|b: &openfilter_core::accounts::AccountBan| &b.by),
                    "placed" => by(|b: &openfilter_core::accounts::AccountBan| {
                        std::cmp::Reverse(b.created_unix)
                    }),
                    "ends" => by(|b: &openfilter_core::accounts::AccountBan| ends(b.expires_unix)),
                    _ => return None,
                })
            },
        )?;
        Ok(json!({ "bans": rows, "matched": matched, "total": total }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AccountBanRequest {
    /// The account's name.
    account: String,
    /// Why. The player is shown this.
    #[serde(default)]
    reason: String,
    /// For how long (omit: until lifted).
    duration_secs: Option<u64>,
}

async fn ban_account(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<AccountBanRequest>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(request) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    let account = request.account.trim();
    if let Some(why) = account_name_problem(account) {
        return error(StatusCode::BAD_REQUEST, &why);
    }
    if request.duration_secs == Some(0) {
        return error(
            StatusCode::BAD_REQUEST,
            "duration_secs must be above 0 (leave it out to ban until lifted)",
        );
    }
    let reason: String = request
        .reason
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_REASON)
        .collect();
    let placed = admin.hub.ban_account(
        account,
        reason.trim(),
        &identity.name,
        request.duration_secs,
    );
    (StatusCode::CREATED, Json(json!({ "ban": placed }))).into_response()
}

#[derive(Deserialize)]
struct UnbanAccountQuery {
    account: String,
}

async fn unban_account(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Query(query): Query<UnbanAccountQuery>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    if admin.hub.unban_account(&query.account, &identity.name) {
        Json(json!({ "unbanned": query.account })).into_response()
    } else {
        error(StatusCode::NOT_FOUND, "no ban on that account")
    }
}

async fn kick_character(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(name): Path<String>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    match admin.hub.kick_character(&name, &identity.name) {
        0 => error(StatusCode::NOT_FOUND, "that character is not in the world"),
        kicked => Json(json!({ "kicked": kicked })).into_response(),
    }
}

/// The most chat lines one request lists.
const MAX_CHAT: usize = 1000;

async fn chat(State(admin): State<Arc<Admin>>, Query(query): Query<EventsQuery>) -> Response {
    let limit = query.limit.unwrap_or(200).clamp(1, MAX_CHAT);
    let lines = match query.after {
        Some(after) => admin.hub.chat_after(after, limit),
        None => admin.hub.recent_chat(limit),
    };
    let rules = admin.hub.chat_config();
    Json(json!({
        "lines": lines,
        "logging": { "public": rules.log, "private": rules.log && rules.log_private },
    }))
    .into_response()
}

async fn mutes(State(admin): State<Arc<Admin>>, Query(query): Query<PageQuery>) -> Response {
    listed(move || {
        let all = admin.hub.mutes();
        if query.is_whole() {
            return Ok(json!({ "mutes": all }));
        }
        let total = all.len();
        let (rows, matched) = query.cut(
            all,
            |m, q| any_holds([m.name.as_str(), &m.reason, &m.by], q),
            |column| {
                Some(match column {
                    "name" => by_text(|m: &openfilter_core::chat::Mute| &m.name),
                    "kind" => by(|m: &openfilter_core::chat::Mute| m.kind == MuteKind::Account),
                    "reason" => by_text(|m: &openfilter_core::chat::Mute| &m.reason),
                    "by" => by_text(|m: &openfilter_core::chat::Mute| &m.by),
                    "placed" => {
                        by(|m: &openfilter_core::chat::Mute| std::cmp::Reverse(m.created_unix))
                    }
                    "ends" => by(|m: &openfilter_core::chat::Mute| ends(m.expires_unix)),
                    _ => return None,
                })
            },
        )?;
        Ok(json!({ "mutes": rows, "matched": matched, "total": total }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MuteRequest {
    /// `account` or `character`.
    kind: MuteKind,
    /// The account's or the character's name.
    name: String,
    /// Why. The player is not shown it.
    #[serde(default)]
    reason: String,
    /// For how long (omit: until lifted).
    duration_secs: Option<u64>,
}

async fn mute(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<MuteRequest>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(request) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    if request.duration_secs == Some(0) {
        return error(
            StatusCode::BAD_REQUEST,
            "duration_secs must be above 0 (leave it out to mute until lifted)",
        );
    }
    let reason: String = request
        .reason
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_REASON)
        .collect();
    match admin.hub.mute(
        request.kind,
        request.name.trim(),
        reason.trim(),
        &identity.name,
        request.duration_secs,
    ) {
        Ok(placed) => (StatusCode::CREATED, Json(json!({ "mute": placed }))).into_response(),
        Err(why) => error(StatusCode::BAD_REQUEST, &why),
    }
}

#[derive(Deserialize)]
struct UnmuteQuery {
    kind: MuteKind,
    name: String,
}

async fn unmute(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Query(query): Query<UnmuteQuery>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    if admin.hub.unmute(query.kind, &query.name, &identity.name) {
        Json(json!({ "unmuted": query.name })).into_response()
    } else {
        error(StatusCode::NOT_FOUND, "no mute on that name")
    }
}

/// The message of a control API error body, `{"error":{"code","message"}}`.
pub(crate) fn control_message(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let message = value.get("error")?.get("message")?.as_str()?;
    Some(
        message
            .chars()
            .filter(|c| !c.is_control())
            .take(500)
            .collect(),
    )
}

/// Passes a request on to the game server's control API and answers with
/// what the server answered. Only that API's own routes are passed on; a
/// request that changes something needs an admin token and is recorded as an
/// event. An error is answered in this API's own shape, with the server's
/// message.
async fn server_control(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    method: Method,
    Path(path): Path<String>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    let Some(access) = control::route(method.as_str(), &path) else {
        return error(
            StatusCode::NOT_FOUND,
            "the game server's control API has no such route",
        );
    };
    let mut target = control::wire_path(&path);
    if let Some(query) = query.as_deref().filter(|q| !q.is_empty()) {
        match control::wire_query(method.as_str(), access, query) {
            Some(query) => {
                target.push('?');
                target.push_str(query);
            }
            _ => {
                return error(
                    StatusCode::BAD_REQUEST,
                    "a list takes only q, limit and offset, a removal only request_id and count",
                )
            }
        }
    }
    if let Access::Change(_) = access {
        if let Err(refused) = admin_only(&identity) {
            return refused;
        }
    }
    let Some(client) = &admin.control else {
        return error(
            StatusCode::SERVICE_UNAVAILABLE,
            "the game server's control API is not set up: add [control] to the configuration and restart the filter",
        );
    };
    let sent: Option<&[u8]> = match access {
        Access::Read => None,
        Access::Change(_) if body.is_empty() => None,
        Access::Change(_) => {
            let object = serde_json::from_slice::<serde_json::Value>(&body)
                .is_ok_and(|value| value.is_object());
            if !object {
                return error(StatusCode::BAD_REQUEST, "the body must be one JSON object");
            }
            Some(&body)
        }
    };
    let note = |refused: Option<String>| {
        if let Access::Change(what) = access {
            let mut detail = format!("{method} {path}");
            if let Some(sent) = sent {
                detail.push(' ');
                detail.extend(
                    String::from_utf8_lossy(sent)
                        .chars()
                        .filter(|c| !c.is_control()),
                );
            }
            admin.hub.emit(Event::ServerControl {
                by: identity.name.clone(),
                what,
                detail: detail.chars().take(300).collect(),
                refused,
            });
        }
    };
    let answer = match client.call(method.as_str(), &target, sent).await {
        Ok(answer) => answer,
        Err(ControlError::Token(why)) => {
            tracing::warn!(file = %client.token_file().display(), %why, "the control API token could not be read");
            return error(
                StatusCode::SERVICE_UNAVAILABLE,
                "the filter's token for the game server's control API could not be read ([control] token_file)",
            );
        }
        Err(ControlError::Unreachable(why)) => {
            return error(
                StatusCode::BAD_GATEWAY,
                &format!("the game server's control API did not answer: {why}"),
            );
        }
        Err(ControlError::Answer(why)) => {
            return error(
                StatusCode::BAD_GATEWAY,
                &format!("the game server's control API answered something else: {why}"),
            );
        }
    };
    if (200..300).contains(&answer.status) {
        note(None);
        let status = StatusCode::from_u16(answer.status).unwrap_or(StatusCode::OK);
        return (status, [(CONTENT_TYPE, "application/json")], answer.body).into_response();
    }
    // The server's 401 is about the filter's token for it, not the
    // operator's: said so, and never passed on as a 401, which would tell
    // the operator's own tool its token is wrong.
    if answer.status == 401 {
        return error(
            StatusCode::BAD_GATEWAY,
            "the game server did not accept the filter's control token ([control] token_file)",
        );
    }
    let message = control_message(&answer.body)
        .unwrap_or_else(|| format!("the game server answered {}", answer.status));
    let status = match answer.status {
        400 => StatusCode::BAD_REQUEST,
        404 => StatusCode::NOT_FOUND,
        409 => StatusCode::CONFLICT,
        413 => StatusCode::PAYLOAD_TOO_LARGE,
        503 => StatusCode::SERVICE_UNAVAILABLE,
        _ => StatusCode::BAD_GATEWAY,
    };
    note(Some(message.clone()));
    error(status, &message)
}

async fn accounts(State(admin): State<Arc<Admin>>, Query(query): Query<PageQuery>) -> Response {
    listed(move || {
        let all = admin.hub.accounts();
        if query.is_whole() {
            return Ok(json!({ "accounts": all }));
        }
        let total = all.len();
        let (rows, matched) = query.cut(
            all,
            |a, q| {
                any_holds([a.account.as_str()], q)
                    || a.addresses.iter().any(|ip| ip.to_string().contains(q))
            },
            |column| {
                Some(match column {
                    "account" => by_text(|a: &openfilter_proxy::AccountInfo| &a.account),
                    "connections" => by(|a: &openfilter_proxy::AccountInfo| a.sessions.len()),
                    "from" => by(|a: &openfilter_proxy::AccountInfo| a.addresses.clone()),
                    _ => return None,
                })
            },
        )?;
        Ok(json!({ "accounts": rows, "matched": matched, "total": total }))
    })
    .await
}

/// The most events and the most chat lines one account's page lists.
const MAX_ACCOUNT_LINES: usize = 300;

/// Whether an event, as the API writes it, is about the account `key`.
fn names_account(event: &serde_json::Value, key: &str) -> bool {
    let is = |v: &serde_json::Value| v.as_str().is_some_and(|s| account_key(s) == key);
    is(&event["username"])
        || is(&event["account"])
        || is(&event["ban"]["account"])
        || (event["mute"]["kind"] == "account" && is(&event["mute"]["name"]))
        || (event["kind"] == "account" && is(&event["name"]))
}

/// Adds `value` to `list` when it is a string the list does not hold yet.
fn note(list: &mut Vec<String>, value: &serde_json::Value) {
    if let Some(s) = value.as_str() {
        if !s.is_empty() && !list.iter().any(|have| have == s) {
            list.push(s.to_string());
        }
    }
}

/// Everything the filter knows about one account: its connections, its ban
/// and mutes, what the event list and the chat log still hold about it, and
/// what the players' records remember (`record`), with the other accounts
/// that share an address or a PC with it (`alts`).
async fn account(State(admin): State<Arc<Admin>>, Path(name): Path<String>) -> Response {
    if let Some(why) = account_name_problem(&name) {
        return error(StatusCode::BAD_REQUEST, &why);
    }
    let key = account_key(&name);
    let sessions: Vec<_> = admin
        .hub
        .sessions()
        .into_iter()
        .filter(|s| s.username.as_deref().is_some_and(|u| account_key(u) == key))
        .collect();

    let roster = if sessions.is_empty() {
        None
    } else {
        admin.roster().await
    };

    let (mut characters, mut addresses, mut devices) = (Vec::new(), Vec::new(), Vec::new());
    let mut numbers: Vec<u64> = sessions.iter().map(|s| s.id).collect();
    for s in &sessions {
        let listed = serde_json::to_value(s).unwrap_or_default();
        note(&mut characters, &listed["character"]);
        note(&mut addresses, &listed["ip"]);
        note(&mut devices, &listed["device"]);
    }

    // The events that name the account, then the ones that only name a
    // connection it was on (a close, a kick).
    let all: Vec<serde_json::Value> = admin
        .hub
        .recent_events(usize::MAX)
        .iter()
        .filter_map(|e| serde_json::to_value(e).ok())
        .collect();
    for e in all.iter().filter(|e| names_account(e, &key)) {
        // An event the game server reported names whom it is about, not who
        // is connected: its character and address are that event's own.
        if e["type"] != "server" {
            note(&mut characters, &e["character"]);
            note(&mut addresses, &e["ip"]);
            note(&mut devices, &e["device"]);
        }
        if let Some(n) = e["session"].as_u64() {
            if !numbers.contains(&n) {
                numbers.push(n);
            }
        }
    }
    let mut events: Vec<serde_json::Value> = all
        .into_iter()
        .filter(|e| {
            names_account(e, &key)
                || (matches!(e["type"].as_str(), Some("session_closed" | "kicked"))
                    && e["session"].as_u64().is_some_and(|n| numbers.contains(&n)))
        })
        .collect();
    let skip = events.len().saturating_sub(MAX_ACCOUNT_LINES);
    events.drain(..skip);

    let mut chat: Vec<_> = admin
        .hub
        .recent_chat(usize::MAX)
        .into_iter()
        .filter(|c| c.account.as_deref().is_some_and(|a| account_key(a) == key))
        .collect();
    for c in &chat {
        if let Some(character) = &c.character {
            note(&mut characters, &json!(character));
        }
    }
    let skip = chat.len().saturating_sub(MAX_ACCOUNT_LINES);
    chat.drain(..skip);

    let ban = admin
        .hub
        .account_bans()
        .into_iter()
        .find(|b| account_key(&b.account) == key);
    let mutes: Vec<_> = admin
        .hub
        .mutes()
        .into_iter()
        .filter(|m| match m.kind {
            MuteKind::Account => account_key(&m.name) == key,
            MuteKind::Character => characters
                .iter()
                .any(|c| account_key(c) == account_key(&m.name)),
        })
        .collect();
    let record = admin.hub.record(&name);
    let alts = admin.hub.alts(&name);
    if let Some(record) = &record {
        for seen in &record.characters {
            note(&mut characters, &json!(seen.value));
        }
        for seen in &record.addresses {
            note(&mut addresses, &json!(seen.value));
        }
        for seen in &record.devices {
            note(&mut devices, &json!(seen.value));
        }
    }
    let account = sessions
        .iter()
        .find_map(|s| s.username.clone())
        .or_else(|| record.as_ref().map(|r| r.account.clone()))
        .unwrap_or(name);
    Json(json!({
        "account": account,
        "record": record,
        "alts": alts,
        "online": !sessions.is_empty(),
        "sessions": paging::with_game(sessions, roster.as_deref()),
        "game": roster.is_some(),
        "characters": characters,
        "addresses": addresses,
        "devices": devices,
        "ban": ban,
        "mutes": mutes,
        "events": events,
        "chat": chat,
    }))
    .into_response()
}

/// Searches every account the filter remembers, online or not.
async fn records(State(admin): State<Arc<Admin>>, Query(query): Query<PageQuery>) -> Response {
    listed(move || {
        // The search knows more than a text match: addresses and PCs count
        // from their start, and it says what matched.
        let (found, total) = admin.hub.find_records(query.needle());
        let (rows, matched) = query.or_limit(50).cut(
            found,
            |_, _| true,
            |column| {
                Some(match column {
                    "account" => by_text(|r: &openfilter_core::records::Hit| &r.account),
                    "characters" => by(|r: &openfilter_core::records::Hit| {
                        r.characters.join(", ").to_lowercase()
                    }),
                    "found" => by(|r: &openfilter_core::records::Hit| r.matched),
                    "logins" => by(|r: &openfilter_core::records::Hit| r.logins),
                    "last" => {
                        by(|r: &openfilter_core::records::Hit| std::cmp::Reverse(r.last_unix))
                    }
                    "first" => {
                        by(|r: &openfilter_core::records::Hit| std::cmp::Reverse(r.first_unix))
                    }
                    _ => return None,
                })
            },
        )?;
        Ok(json!({
            "remember_days": admin.hub.records_days(),
            "total": total,
            "matched": matched,
            "records": rows,
        }))
    })
    .await
}

async fn kick_account(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(name): Path<String>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    match admin.hub.kick_account(&name, &identity.name) {
        0 => error(StatusCode::NOT_FOUND, "that account is not logged in"),
        kicked => Json(json!({ "kicked": kicked })).into_response(),
    }
}

async fn maintenance(State(admin): State<Arc<Admin>>) -> Response {
    Json(json!({ "maintenance": admin.hub.maintenance() })).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MaintenanceRequest {
    /// Turn it on, or off.
    on: bool,
    /// A note for the other operators.
    #[serde(default)]
    note: String,
    /// When turning it on, also end the connections of everyone who is not
    /// staff.
    #[serde(default)]
    kick: bool,
}

async fn set_maintenance(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<MaintenanceRequest>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(request) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    if request.kick && !request.on {
        return error(
            StatusCode::BAD_REQUEST,
            "kick goes with turning maintenance on",
        );
    }
    let note: String = request
        .note
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_REASON)
        .collect();
    let kicked = admin
        .hub
        .set_maintenance(request.on, note.trim(), &identity.name, request.kick);
    Json(json!({ "maintenance": admin.hub.maintenance(), "kicked": kicked })).into_response()
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The plans, and the time now by the filter's clock (the panel shows the
/// times as its own clock would, and says when the two differ).
async fn schedule_list(State(admin): State<Arc<Admin>>) -> Response {
    Json(json!({
        "now_unix": now_unix(),
        "control": admin.scheduler.has_control(),
        "schedule": admin.scheduler.list(),
    }))
    .into_response()
}

async fn schedule_add(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<openfilter_core::schedule::Plan>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(plan) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    match admin.scheduler.add(plan, &identity.name) {
        Ok(entry) => (StatusCode::CREATED, Json(json!({ "entry": entry }))).into_response(),
        Err(why) => error(StatusCode::UNPROCESSABLE_ENTITY, &why),
    }
}

async fn schedule_remove(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<u64>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    match admin.scheduler.remove(id, &identity.name).await {
        Some(entry) => Json(json!({ "removed": entry })).into_response(),
        None => error(StatusCode::NOT_FOUND, "there is no such plan"),
    }
}

async fn schedule_stop(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<u64>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    match admin.scheduler.stop(id, &identity.name).await {
        Ok(()) => Json(json!({ "stopped": id })).into_response(),
        Err(why) => error(StatusCode::CONFLICT, &why),
    }
}

/// `GET /rankings`'s query.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RankingsQuery {
    board: Option<String>,
    limit: Option<usize>,
    character: Option<String>,
}

async fn rankings(
    State(admin): State<Arc<Admin>>,
    query: Result<Query<RankingsQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    use openfilter_core::ranking::{Board, TOP_MAX};
    let Ok(Query(query)) = query else {
        return error(
            StatusCode::BAD_REQUEST,
            "the rankings take board, limit or character",
        );
    };
    if let Some(name) = &query.character {
        return match admin.ranker.character(name) {
            Some(answer) => Json(answer).into_response(),
            None => error(
                StatusCode::NOT_FOUND,
                "nothing ranked is counted for that character",
            ),
        };
    }
    let board = match query.board.as_deref() {
        None => Board::Uniques,
        Some(name) => match Board::parse(name) {
            Some(board) => board,
            None => {
                let names: Vec<&str> = Board::ALL.iter().map(|b| b.as_str()).collect();
                return error(
                    StatusCode::BAD_REQUEST,
                    &format!("no board called {name}: {}", names.join(", ")),
                );
            }
        },
    };
    let limit = query.limit.unwrap_or(100).clamp(1, TOP_MAX);
    Json(admin.ranker.board(board, limit)).into_response()
}

async fn handout(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<openfilter_core::reward::Handout>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(handout) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    if let Err(why) = handout.validate() {
        return error(StatusCode::UNPROCESSABLE_ENTITY, &why);
    }
    match admin.rewarder.hand_out(&handout, &identity.name).await {
        Ok(answer) => Json(answer).into_response(),
        Err(why) => error(StatusCode::SERVICE_UNAVAILABLE, &why),
    }
}

async fn gamelog(
    State(admin): State<Arc<Admin>>,
    query: Result<Query<openfilter_core::gamelog::Query>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return error(
            StatusCode::BAD_REQUEST,
            "the game log takes character, account, kind, q, from, to, limit or before",
        );
    };
    if let Err(why) = query.validate() {
        return error(StatusCode::BAD_REQUEST, &why);
    }
    let log = Arc::clone(&admin.gamelog);
    match tokio::task::spawn_blocking(move || log.search(&query, now_unix())).await {
        Ok(answer) => Json(answer).into_response(),
        Err(_) => error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "the game log could not be read",
        ),
    }
}

async fn uniques(State(admin): State<Arc<Admin>>) -> Response {
    Json(admin.ranker.uniques()).into_response()
}

async fn rankings_reset(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    admin
        .ranker
        .reset(&identity.name, u64::try_from(now_unix()).unwrap_or(0));
    Json(json!({ "reset": true })).into_response()
}

async fn automations_list(State(admin): State<Arc<Admin>>) -> Response {
    Json(crate::automations::listed(&admin.automator)).into_response()
}

async fn automation_add(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<openfilter_core::automation::Rule>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(rule) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    match admin.automator.add(rule, &identity.name) {
        Ok(entry) => (StatusCode::CREATED, Json(json!({ "automation": entry }))).into_response(),
        Err(why) => error(StatusCode::UNPROCESSABLE_ENTITY, &why),
    }
}

async fn automation_replace(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<u64>,
    body: Result<Json<openfilter_core::automation::Rule>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(rule) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    match admin.automator.replace(id, rule, &identity.name) {
        Ok(Some(entry)) => Json(json!({ "automation": entry })).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "there is no such automation"),
        Err(why) => error(StatusCode::UNPROCESSABLE_ENTITY, &why),
    }
}

async fn automation_remove(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<u64>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    match admin.automator.remove(id, &identity.name) {
        Some(entry) => Json(json!({ "removed": entry })).into_response(),
        None => error(StatusCode::NOT_FOUND, "there is no such automation"),
    }
}

// --- for a server's website: public facts only, never an account, an
// address, a device or an answer.

async fn site_status(State(admin): State<Arc<Admin>>) -> Response {
    let online = admin
        .hub
        .sessions()
        .iter()
        .filter(|s| s.character.is_some())
        .count();
    Json(json!({
        "online": online,
        "maintenance": admin.hub.maintenance().is_some(),
    }))
    .into_response()
}

/// `GET /site/online`'s query.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteOnlineQuery {
    hours: Option<usize>,
}

/// How many accounts were logged in, hour by hour (the most at once in
/// each), for a website's chart.
async fn site_online(
    State(admin): State<Arc<Admin>>,
    query: Result<Query<SiteOnlineQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    let Ok(Query(query)) = query else {
        return error(StatusCode::BAD_REQUEST, "the online chart takes hours");
    };
    let hours = query.hours.unwrap_or(24).clamp(1, MAX_HISTORY_HOURS);
    let history = admin.hub.history_hours(hours);
    let peak = history.iter().map(|s| s.accounts).max().unwrap_or(0);
    let samples: Vec<serde_json::Value> = history
        .iter()
        .map(|s| json!({"unix": s.unix, "online": s.accounts}))
        .collect();
    Json(json!({"every": "hour", "samples": samples, "peak": peak})).into_response()
}

/// `GET /site/rankings`'s query.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SiteRankingsQuery {
    board: Option<String>,
    limit: Option<usize>,
}

async fn site_rankings(
    State(admin): State<Arc<Admin>>,
    query: Result<Query<SiteRankingsQuery>, axum::extract::rejection::QueryRejection>,
) -> Response {
    use openfilter_core::ranking::Board;
    let Ok(Query(query)) = query else {
        return error(StatusCode::BAD_REQUEST, "the rankings take board or limit");
    };
    let board = match query.board.as_deref() {
        None => Board::Uniques,
        Some(name) => match Board::parse(name) {
            Some(board) => board,
            None => return error(StatusCode::BAD_REQUEST, &format!("no board called {name}")),
        },
    };
    let mut answer = admin
        .ranker
        .board(board, query.limit.unwrap_or(50).clamp(1, 100));
    if let Some(rows) = answer["rows"].as_array_mut() {
        for row in rows {
            if let Some(row) = row.as_object_mut() {
                row.remove("account");
            }
        }
    }
    if let Some(answer) = answer.as_object_mut() {
        answer.remove("dropped");
    }
    Json(answer).into_response()
}

async fn site_uniques(State(admin): State<Arc<Admin>>) -> Response {
    let all = admin.ranker.uniques();
    let uniques: Vec<serde_json::Value> = all["uniques"]
        .as_array()
        .map(|list| {
            list.iter()
                .map(|u| {
                    json!({
                        "code": u["code"],
                        "name": u["name"],
                        "alive": u["alive"].as_array().map_or(0, Vec::len),
                        "zone": u["zone"],
                        "spawned_unix": u["spawned_unix"],
                        "killed_unix": u["killed_unix"],
                        "killer": u["killer"],
                        "by_gm": u["by_gm"],
                        "spawns": u["spawns"],
                        "kills": u["kills"],
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Json(json!({ "uniques": uniques, "history":all["history"] })).into_response()
}

async fn site_events(State(admin): State<Arc<Admin>>) -> Response {
    let mut planned: Vec<serde_json::Value> = admin
        .scheduler
        .list()
        .iter()
        .filter(|e| e.next_unix.is_some() || e.running.is_some())
        .map(|e| {
            json!({
                "name": e.plan.name,
                "kind": e.plan.action.kind(),
                "next_unix": e.running.as_ref().map(|r| r.started_unix).or(e.next_unix),
                "running": e.running.is_some(),
                "ends_unix": e.running.as_ref().map(|r| r.ends_unix),
                "duration_secs": e.plan.duration_secs,
                "every_days": e.plan.every_days,
            })
        })
        .collect();
    planned.sort_by_key(|p| p["next_unix"].as_i64().unwrap_or(i64::MAX));
    let playing = admin.games.list()["playing"].clone();
    let game = (playing.is_object() && playing["over"] != true).then(|| {
        let winners: Vec<serde_json::Value> = playing["winners"]
            .as_array()
            .map(|w| w.iter().map(|w| w["character"].clone()).collect())
            .unwrap_or_default();
        json!({
            "name": playing["name"],
            "kind": playing["kind"],
            "round": playing["round"],
            "rounds": playing["rounds"],
            "ends_unix": playing["ends_unix"],
            "winners": winners,
        })
    });
    Json(json!({ "planned": planned, "chat_game": game })).into_response()
}

async fn chatgames_list(State(admin): State<Arc<Admin>>) -> Response {
    Json(admin.games.list()).into_response()
}

async fn chatgame_add(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<openfilter_core::chatgame::Game>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(game) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    match admin.games.add(game, &identity.name) {
        Ok(entry) => (StatusCode::CREATED, Json(json!({ "game": entry }))).into_response(),
        Err(why) => error(StatusCode::UNPROCESSABLE_ENTITY, &why),
    }
}

async fn chatgame_replace(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<u64>,
    body: Result<Json<openfilter_core::chatgame::Game>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(game) = match body {
        Ok(body) => body,
        Err(e) => return error(e.status(), &e.body_text()),
    };
    match admin.games.replace(id, game, &identity.name) {
        Ok(Some(entry)) => Json(json!({ "game": entry })).into_response(),
        Ok(None) => error(StatusCode::NOT_FOUND, "there is no such game"),
        Err(why) => error(StatusCode::UNPROCESSABLE_ENTITY, &why),
    }
}

async fn chatgame_remove(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<u64>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    match admin.games.remove(id, &identity.name) {
        Some(entry) => Json(json!({ "removed": entry })).into_response(),
        None => error(StatusCode::NOT_FOUND, "there is no such game"),
    }
}

async fn chatgame_start(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    Path(id): Path<u64>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    if !admin.games.has(id) {
        return error(StatusCode::NOT_FOUND, "there is no such game");
    }
    match admin.games.start(id, &identity.name).await {
        Ok(playing) => Json(json!({ "playing": playing })).into_response(),
        Err(why) => error(StatusCode::CONFLICT, &why),
    }
}

async fn chatgame_stop(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    match admin.games.stop(&identity.name).await {
        Ok(()) => Json(json!({ "stopped": true })).into_response(),
        Err(why) => error(StatusCode::CONFLICT, &why),
    }
}

/// One metric in Prometheus' text format.
fn metric(out: &mut String, name: &str, kind: &str, help: &str, samples: &[(String, u64)]) {
    out.push_str(&format!("# HELP openfilter_{name} {help}\n"));
    out.push_str(&format!("# TYPE openfilter_{name} {kind}\n"));
    for (labels, value) in samples {
        out.push_str(&format!("openfilter_{name}{labels} {value}\n"));
    }
}

/// The counters in Prometheus' text exposition format. Label values are the
/// filter's own reason names: nothing a player sent is ever a label.
fn metrics_text(admin: &Admin) -> String {
    let s = admin.hub.stats();
    let one = |v: u64| vec![(String::new(), v)];
    let by_reason = |map: &std::collections::BTreeMap<&'static str, u64>| -> Vec<(String, u64)> {
        map.iter()
            .map(|(reason, n)| (format!("{{reason=\"{reason}\"}}"), *n))
            .collect()
    };
    let mut out = String::new();
    let m = &mut out;
    metric(
        m,
        "uptime_seconds",
        "gauge",
        "Seconds since the filter started.",
        &one(s.uptime_secs),
    );
    metric(
        m,
        "connections",
        "gauge",
        "Connections open now.",
        &one(u64::from(s.connections)),
    );
    metric(
        m,
        "addresses",
        "gauge",
        "Addresses with a connection open now.",
        &one(s.addresses as u64),
    );
    metric(
        m,
        "accounts",
        "gauge",
        "Accounts logged in now.",
        &one(s.accounts as u64),
    );
    metric(
        m,
        "bans",
        "gauge",
        "Address bans in force.",
        &one(admin.hub.bans().len() as u64),
    );
    metric(
        m,
        "account_bans",
        "gauge",
        "Account bans in force.",
        &one(admin.hub.account_bans().len() as u64),
    );
    metric(
        m,
        "maintenance",
        "gauge",
        "1 while maintenance is on.",
        &one(u64::from(admin.hub.maintenance().is_some())),
    );
    metric(
        m,
        "accepted_total",
        "counter",
        "Connections let in.",
        &one(s.accepted),
    );
    metric(
        m,
        "closed_total",
        "counter",
        "Connections that have ended.",
        &one(s.closed),
    );
    metric(
        m,
        "rejected_total",
        "counter",
        "Connections not let in, by reason.",
        &by_reason(&s.rejected),
    );
    metric(
        m,
        "violations_total",
        "counter",
        "Refused frames and timeouts, by reason.",
        &by_reason(&s.violations),
    );
    metric(
        m,
        "client_frames_total",
        "counter",
        "Frames read from clients.",
        &one(s.client_frames),
    );
    metric(
        m,
        "client_bytes_total",
        "counter",
        "Bytes of frames read from clients.",
        &one(s.client_bytes),
    );
    metric(
        m,
        "server_frames_total",
        "counter",
        "Frames read from the server.",
        &one(s.server_frames),
    );
    metric(
        m,
        "server_bytes_total",
        "counter",
        "Bytes of frames read from the server.",
        &one(s.server_bytes),
    );
    metric(
        m,
        "forwarded_frames_total",
        "counter",
        "Client frames sent on to the server.",
        &one(s.forwarded_frames),
    );
    metric(
        m,
        "refused_frames_total",
        "counter",
        "Client frames refused.",
        &one(s.refused_frames),
    );
    metric(
        m,
        "answered_total",
        "counter",
        "Questions the filter answered itself.",
        &one(s.answered),
    );
    metric(
        m,
        "logins_total",
        "counter",
        "Logins the server accepted.",
        &one(s.logins),
    );
    metric(
        m,
        "login_failures_total",
        "counter",
        "Logins the server refused for a wrong name or password.",
        &one(s.login_failures),
    );
    metric(
        m,
        "login_refusals_total",
        "counter",
        "Logins the filter refused and did not send on.",
        &one(s.login_refusals),
    );
    metric(
        m,
        "chat_lines_total",
        "counter",
        "Chat lines clients sent.",
        &one(s.chat_lines),
    );
    metric(
        m,
        "chat_refused_total",
        "counter",
        "Chat lines the chat rules dropped.",
        &one(s.chat_refused),
    );
    metric(
        m,
        "gm_commands_total",
        "counter",
        "GM console lines clients sent.",
        &one(s.gm_commands),
    );
    metric(
        m,
        "gm_refused_total",
        "counter",
        "GM console lines the GM rules dropped.",
        &one(s.gm_refused),
    );
    metric(
        m,
        "upstream_failures_total",
        "counter",
        "Connections that could not reach the server.",
        &one(s.upstream_failures),
    );
    out
}

async fn metrics(State(admin): State<Arc<Admin>>) -> Response {
    (
        [(CONTENT_TYPE, "text/plain; version=0.0.4; charset=utf-8")],
        metrics_text(&admin),
    )
        .into_response()
}

async fn opcodes(State(admin): State<Arc<Admin>>) -> Response {
    Json(json!({ "opcodes": admin.hub.opcodes() })).into_response()
}

/// TrueSRO's names for its opcodes, for a tool that shows them to people.
async fn opcode_names() -> Response {
    let names: Vec<_> = openfilter_core::truesro::opcode_names()
        .iter()
        .map(|&(opcode, name)| json!({ "opcode": opcode, "hex": format!("0x{opcode:04X}"), "name": name }))
        .collect();
    Json(json!({ "names": names })).into_response()
}

#[derive(Deserialize)]
struct EventsQuery {
    /// List the events numbered above this.
    after: Option<u64>,
    /// At most this many.
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct HistoryQuery {
    /// How many minutes back.
    minutes: Option<usize>,
    /// How many hours back, a sample an hour, instead of minutes.
    hours: Option<usize>,
}

/// The most minutes of history kept: a day.
const MAX_HISTORY: usize = 24 * 60;
/// The most hours of history kept: thirty days.
const MAX_HISTORY_HOURS: usize = 24 * 30;

#[derive(Deserialize)]
struct TopQuery {
    /// How many addresses.
    limit: Option<usize>,
}

/// The most addresses `/top` lists in one answer.
const MAX_TOP: usize = 200;

/// The addresses there has been the most trouble with, each with whether a
/// ban holds for it now.
async fn top(State(admin): State<Arc<Admin>>, Query(query): Query<TopQuery>) -> Response {
    let limit = query.limit.unwrap_or(20).clamp(1, MAX_TOP);
    let bans = admin.hub.bans();
    let addresses: Vec<_> = admin
        .hub
        .troubled(limit)
        .into_iter()
        .map(|t| {
            let banned = bans.iter().any(|b| b.target.contains(t.ip));
            let mut row = serde_json::to_value(&t).unwrap_or_default();
            row["banned"] = json!(banned);
            row
        })
        .collect();
    Json(json!({ "addresses": addresses })).into_response()
}

async fn history(State(admin): State<Arc<Admin>>, Query(query): Query<HistoryQuery>) -> Response {
    if let Some(hours) = query.hours {
        let hours = hours.clamp(1, MAX_HISTORY_HOURS);
        return Json(json!({ "every": "hour", "samples": admin.hub.history_hours(hours) }))
            .into_response();
    }
    let minutes = query.minutes.unwrap_or(60).clamp(1, MAX_HISTORY);
    Json(json!({ "every": "minute", "samples": admin.hub.history(minutes) })).into_response()
}

async fn events(State(admin): State<Arc<Admin>>, Query(query): Query<EventsQuery>) -> Response {
    let limit = query.limit.unwrap_or(200).clamp(1, MAX_EVENTS);
    let list = match query.after {
        Some(after) => admin.hub.events_after(after, limit),
        None => admin.hub.recent_events(limit),
    };
    Json(json!({ "events": list })).into_response()
}

/// The most audit entries one request lists: all the trail keeps.
const MAX_AUDIT: usize = 1_000;

async fn audit(State(admin): State<Arc<Admin>>, Query(query): Query<EventsQuery>) -> Response {
    let limit = query.limit.unwrap_or(200).clamp(1, MAX_AUDIT);
    Json(json!({ "audit": admin.hub.audit(limit) })).into_response()
}

async fn stopped(shutdown: &mut watch::Receiver<bool>) {
    loop {
        if *shutdown.borrow() {
            return;
        }
        if shutdown.changed().await.is_err() {
            return;
        }
    }
}

async fn events_stream(
    State(admin): State<Arc<Admin>>,
) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let state = (admin.hub.subscribe(), admin.shutdown.clone());
    let stream = futures_util::stream::unfold(state, |(mut events, mut shutdown)| async move {
        let next = tokio::select! {
            got = events.recv() => got,
            // The filter is stopping: end the stream so the listener can.
            _ = stopped(&mut shutdown) => return None,
        };
        let event = match next {
            Ok(stamped) => SseEvent::default()
                .id(stamped.seq.to_string())
                .json_data(&stamped)
                .unwrap_or_else(|_| SseEvent::default().comment("an event could not be encoded")),
            // The reader was too slow: say how many it missed, and go on.
            Err(RecvError::Lagged(missed)) => {
                SseEvent::default().event("lagged").data(missed.to_string())
            }
            Err(RecvError::Closed) => return None,
        };
        Some((Ok(event), (events, shutdown)))
    });
    Sse::new(stream).keep_alive(KeepAlive::default())
}

async fn packs(State(admin): State<Arc<Admin>>) -> Response {
    Json(json!({ "packs": admin.packs })).into_response()
}

/// The configuration with what must not leave the machine taken out.
fn redacted(config: &Config) -> Config {
    let mut shown = config.clone();
    shown.assets = None;
    for token in &mut shown.admin.tokens {
        token.sha256 = "(hidden)".to_string();
    }
    shown
}

async fn config(State(admin): State<Arc<Admin>>) -> Response {
    let running = admin.running.lock().unwrap_or_else(|e| e.into_inner());
    Json(json!({ "config": redacted(&running), "editable": &crate::edit::EDITABLE[..] }))
        .into_response()
}

/// Posts one line to every alert, so that an operator sees each webhook
/// work, or hears why it does not. The answer never holds an address.
async fn test_alerts(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let alerts = {
        let running = admin.running.lock().unwrap_or_else(|e| e.into_inner());
        running.alerts().unwrap_or_default()
    };
    if alerts.is_empty() {
        return error(
            StatusCode::NOT_FOUND,
            "no alert is set up: add an [[alert]] to the configuration and restart the filter",
        );
    }
    let line = format!("Test alert from OpenFilter, sent by {}.", identity.name);
    let mut results = Vec::new();
    for alert in &alerts {
        let sent = alert.post(std::slice::from_ref(&line), &[], 0).await;
        results.push(json!({
            "name": alert.name,
            "ok": sent.is_ok(),
            "error": sent.err().map(|why| why.to_string()),
        }));
    }
    Json(json!({ "alerts": results })).into_response()
}

fn differs<T: Serialize>(a: &T, b: &T) -> bool {
    serde_json::to_value(a).ok() != serde_json::to_value(b).ok()
}

/// The parts of a configuration a reload puts in force, built and checked.
struct Checked {
    warnings: Vec<String>,
    policy: openfilter_core::policy::Policy,
    gate: openfilter_core::gate::GateConfig,
    accounts: openfilter_core::accounts::AccountsConfig,
    chat: openfilter_core::chat::ChatConfig,
    gm: openfilter_core::gm::GmConfig,
}

/// Everything a reload checks, on `new`. Nothing is changed.
fn check(admin: &Admin, new: &Config) -> Result<Checked, crate::config::ConfigError> {
    let warnings = new.validate()?;
    Ok(Checked {
        warnings,
        policy: new.policy(admin.packs_answer.clone())?,
        gate: new.gate()?,
        accounts: new.accounts()?,
        chat: new.chat()?,
        gm: new.gm()?,
    })
}

/// Puts a checked configuration in force and answers what a reload answers.
fn install(admin: &Admin, new: &Config, checked: Checked, by: &str) -> serde_json::Value {
    // What only a restart can apply: sockets, tokens, the pack set.
    let mut restart: Vec<&str> = Vec::new();
    {
        let mut running = admin.running.lock().unwrap_or_else(|e| e.into_inner());
        if differs(&running.listeners, &new.listeners) {
            restart.push("listener");
        }
        if differs(&running.admin, &new.admin) {
            restart.push("admin");
        }
        if differs(&running.packs, &new.packs) {
            restart.push("packs");
        }
        if differs(&running.releases, &new.releases) {
            restart.push("releases");
        }
        if differs(&running.state, &new.state) {
            restart.push("state");
        }
        if differs(&running.log, &new.log) {
            restart.push("log");
        }
        if differs(&running.control, &new.control) {
            restart.push("control");
        }
        if differs(&running.alerts, &new.alerts) {
            restart.push("alert");
        }
        // The parts that are in force now replace the running ones; the
        // rest stay as they are until the restart.
        running.gate = new.gate.clone();
        running.session = new.session.clone();
        running.strikes = new.strikes.clone();
        running.accounts = new.accounts.clone();
        running.chat = new.chat.clone();
        running.gm = new.gm.clone();
        running.opcodes = new.opcodes.clone();
        running.theme = new.theme.clone();
        running.assets = new.assets.clone();
        *admin.assets.lock().unwrap_or_else(|e| e.into_inner()) =
            Assets::load(&admin.config_path, new.assets.as_ref());
        running.server = new.server.clone();
        running.silk_per_hour = new.silk_per_hour.clone();
    }
    admin.rewarder.set(new.silk_per_hour.clone());
    admin.hub.set_accounts(checked.accounts);
    admin.hub.set_chat(checked.chat);
    admin.hub.set_gm(checked.gm);
    admin.hub.reload(checked.policy, checked.gate, by);
    json!({
        "reloaded": true,
        "warnings": checked.warnings,
        "restart_needed_for": restart,
    })
}

async fn reload(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    // One change at a time: a reload does not read a file half replaced.
    let _one = admin.editing.lock().await;
    let path = admin.config_path.clone();
    // Reading a file blocks: keep it off the request threads.
    let loaded = tokio::task::spawn_blocking(move || Config::load(&path)).await;
    let new = match loaded {
        Ok(Ok(config)) => config,
        Ok(Err(e)) => return error(StatusCode::UNPROCESSABLE_ENTITY, &e.0),
        Err(_) => {
            return error(
                StatusCode::INTERNAL_SERVER_ERROR,
                "the file could not be read",
            )
        }
    };
    match check(&admin, &new) {
        Ok(checked) => Json(install(&admin, &new, checked, &identity.name)).into_response(),
        // Nothing is changed: the running configuration stays in force.
        Err(e) => error(StatusCode::UNPROCESSABLE_ENTITY, &e.0),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EditRequest {
    /// Settings to write, by `section.key`.
    #[serde(default)]
    set: serde_json::Map<String, serde_json::Value>,
    /// Settings to take out of the file, so that their defaults hold.
    #[serde(default)]
    unset: Vec<String>,
}

/// Why an edit of the file was not made.
enum EditRefusal {
    /// The change itself cannot be made, or its result is not a
    /// configuration the filter accepts.
    Unacceptable(String),
    /// The file could not be read or written.
    File(String),
}

/// Writes `text` to `new`, readable by nobody the file `like` is not
/// readable by: the new file takes that file's permissions, and where the
/// system has owner-only files it is one from the moment it is made.
fn write_as(new: &std::path::Path, text: &str, like: &std::path::Path) -> std::io::Result<()> {
    use std::io::Write;
    let permissions = std::fs::metadata(like)?.permissions();
    // One left by an edit that was cut short would keep its own permissions.
    let _ = std::fs::remove_file(new);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(new)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()?;
    drop(file);
    std::fs::set_permissions(new, permissions)
}

/// Changes settings in the configuration file and puts the result in force.
///
/// The new text is written beside the file and loaded and checked exactly as
/// a reload would. Only when it passes is the file replaced, the one before
/// it kept as `<name>.bak`. A change that does not pass leaves the file and
/// the running configuration as they were.
async fn edit_config(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Result<Json<EditRequest>, JsonRejection>,
) -> Response {
    if let Err(refused) = admin_only(&identity) {
        return refused;
    }
    let Json(request) = match body {
        Ok(body) => body,
        Err(e) => return error(StatusCode::BAD_REQUEST, &e.body_text()),
    };
    if request.set.is_empty() && request.unset.is_empty() {
        return error(
            StatusCode::BAD_REQUEST,
            "nothing to change: give set or unset",
        );
    }
    let _one = admin.editing.lock().await;
    let path = admin.config_path.clone();
    let changes = crate::edit::describe(&request.set, &request.unset);
    let written = tokio::task::spawn_blocking(move || {
        let io = |what: &str, e: std::io::Error| EditRefusal::File(format!("{what}: {}", e.kind()));
        let text =
            std::fs::read_to_string(&path).map_err(|e| io("the file could not be read", e))?;
        let new_text = crate::edit::apply(&text, &request.set, &request.unset)
            .map_err(EditRefusal::Unacceptable)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "openfilter.toml".to_string());
        // Beside the file, so that paths in it mean what they will mean.
        let candidate = path.with_file_name(format!(".{name}.new"));
        write_as(&candidate, &new_text, &path)
            .map_err(|e| io("the new file could not be written", e))?;
        match Config::load(&candidate) {
            Ok(config) => Ok((config, candidate, name)),
            Err(e) => {
                let _ = std::fs::remove_file(&candidate);
                // The candidate's own name means nothing to the operator.
                let why = e.0.replace(&candidate.display().to_string(), &name);
                Err(EditRefusal::Unacceptable(why))
            }
        }
    })
    .await;
    let (new, candidate, name) = match written {
        Ok(Ok(parts)) => parts,
        Ok(Err(EditRefusal::Unacceptable(why))) => {
            return error(StatusCode::UNPROCESSABLE_ENTITY, &why)
        }
        Ok(Err(EditRefusal::File(why))) => return error(StatusCode::INTERNAL_SERVER_ERROR, &why),
        Err(_) => return error(StatusCode::INTERNAL_SERVER_ERROR, "the edit was cut short"),
    };
    let checked = match check(&admin, &new) {
        Ok(checked) => checked,
        Err(e) => {
            let _ = std::fs::remove_file(&candidate);
            return error(StatusCode::UNPROCESSABLE_ENTITY, &e.0);
        }
    };
    // It passes: keep the file as it was, and put the new one in its place.
    let path = admin.config_path.clone();
    let backup = path.with_file_name(format!("{name}.bak"));
    let swapped = std::fs::copy(&path, &backup).and_then(|_| std::fs::rename(&candidate, &path));
    if let Err(e) = swapped {
        let _ = std::fs::remove_file(&candidate);
        return error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &format!("the file could not be replaced: {}", e.kind()),
        );
    }
    admin.hub.emit(Event::ConfigEdited {
        by: identity.name.clone(),
        changes,
    });
    let mut answer = install(&admin, &new, checked, &identity.name);
    answer["backup"] = json!(format!("{name}.bak"));
    Json(answer).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use axum::http::{Method, Request as HttpRequest};
    use openfilter_core::gate::GateConfig;
    use openfilter_core::policy::Policy;
    use tower::ServiceExt;

    const ADMIN: &str = "of_admin_token";
    const READER: &str = "of_reader_token";
    const SITE: &str = "of_site_token";

    struct Rig {
        admin: Arc<Admin>,
        hub: Arc<Hub>,
        dir: PathBuf,
        _shutdown: watch::Sender<bool>,
    }

    fn config_text(extra: &str) -> String {
        format!(
            r#"
[[listener]]
name = "game"
bind = "127.0.0.1:15779"
upstream = "127.0.0.1:15778"

[admin]
listen = "127.0.0.1:15790"
allow = ["127.0.0.1", "198.51.100.0/24"]

[[admin.token]]
name = "owner"
sha256 = "{}"

[[admin.token]]
name = "viewer"
sha256 = "{}"
role = "read"

[[admin.token]]
name = "website"
sha256 = "{}"
role = "site"

{extra}
"#,
            token_hash_hex(ADMIN),
            token_hash_hex(READER),
            token_hash_hex(SITE)
        )
    }

    fn rig(name: &str) -> Rig {
        rig_with(name, "")
    }

    fn rig_with(name: &str, extra: &str) -> Rig {
        rig_in(name, extra, None)
    }

    /// A rig whose hub keeps its state in the rig's folder, starting with
    /// these players' records.
    fn rig_remembering(name: &str, players: &openfilter_core::records::Records) -> Rig {
        rig_in(name, "", Some(players))
    }

    fn rig_in(name: &str, extra: &str, players: Option<&openfilter_core::records::Records>) -> Rig {
        let dir =
            std::env::temp_dir().join(format!("openfilter-api-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("openfilter.toml");
        std::fs::write(&path, config_text(extra)).unwrap();
        let config = Config::load(&path).unwrap();
        config.validate().unwrap();
        let bans = players.map(|players| {
            std::fs::write(
                dir.join("players.json"),
                serde_json::to_string(players).unwrap(),
            )
            .unwrap();
            dir.join("bans.json")
        });
        let hub = Hub::new(Policy::default(), GateConfig::default(), bans).unwrap();
        let (tx, rx) = watch::channel(false);
        let control = config.control().ok().flatten();
        let rewarder =
            crate::rewards::Rewarder::new(Arc::clone(&hub), control.clone(), Default::default());
        let games = crate::chatgames::Host::load(
            Some(dir.join("chatgames.json")),
            Arc::clone(&hub),
            control.clone(),
        )
        .unwrap();
        let scheduler = crate::schedule::Scheduler::load(
            Some(dir.join("schedule.json")),
            Arc::clone(&hub),
            control.clone(),
            Arc::clone(&rewarder),
            Arc::clone(&games),
        )
        .unwrap();
        let automator = crate::automations::Automator::load(
            Some(dir.join("automations.json")),
            Arc::clone(&hub),
            None,
        )
        .unwrap();
        let releases = config.releases.clone().map(|mut section| {
            section.dir = dir.join("releases");
            Arc::new(crate::releases::Releases::open(&section).unwrap())
        });
        let admin = Admin::new(
            Arc::clone(&hub),
            path,
            config,
            Vec::new(),
            None,
            rx,
            Workers {
                scheduler,
                automator,
                rewarder,
                ranker: crate::rankings::Ranker::load(None, Arc::clone(&hub)).unwrap(),
                gamelog: crate::gamelog::GameLog::new(Some(dir.join("gamelog")), 30, 64),
                games,
                releases,
            },
        );
        Rig {
            admin,
            hub,
            dir,
            _shutdown: tx,
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    struct Call<'a> {
        method: Method,
        path: &'a str,
        from: &'a str,
        token: Option<&'a str>,
        body: Option<&'a str>,
    }

    fn get_as<'a>(path: &'a str, token: &'a str) -> Call<'a> {
        Call {
            method: Method::GET,
            path,
            from: "127.0.0.1",
            token: Some(token),
            body: None,
        }
    }

    async fn call(rig: &Rig, call: Call<'_>) -> (StatusCode, HeaderMap, serde_json::Value) {
        let mut request = HttpRequest::builder().method(call.method).uri(call.path);
        if let Some(token) = call.token {
            request = request.header(AUTHORIZATION, format!("Bearer {token}"));
        }
        let body = match call.body {
            Some(body) => {
                request = request.header(CONTENT_TYPE, "application/json");
                Body::from(body.to_string())
            }
            None => Body::empty(),
        };
        let mut request = request.body(body).unwrap();
        let peer: SocketAddr = format!("{}:40000", call.from).parse().unwrap();
        request.extensions_mut().insert(ConnectInfo(peer));
        let response = rig.admin.router().oneshot(request).await.unwrap();
        let status = response.status();
        let headers = response.headers().clone();
        let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
        let value = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, headers, value)
    }

    #[tokio::test]
    async fn a_download_is_encrypted_and_never_replaces_the_installed_key() {
        use openlauncher_engine::trust;
        use pgp::{
            composed::{Deserializable, SignedSecretKey},
            types::KeyDetails,
        };
        let rig = rig_with("make-key", "[releases]\nserve = false\n");
        let request = async |body: serde_json::Value| {
            call(
                &rig,
                Call {
                    method: Method::POST,
                    path: "/api/v1/releases/key/generate",
                    from: "127.0.0.1",
                    token: Some(ADMIN),
                    body: Some(&body.to_string()),
                },
            )
            .await
        };
        let word = "  preserve the spaces  ";
        for bad in [
            json!({}),
            json!({"passphrase":"   "}),
            json!({"algorithm":"unsupported", "passphrase":word}),
        ] {
            let (status, _, answer) = request(bad).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
            assert!(!answer.to_string().contains(word));
        }
        let mut first = None;
        for algorithm in ["p384", "p256", "ed25519"] {
            let mut input = json!({"passphrase": word});
            if algorithm != "p384" {
                input["algorithm"] = json!(algorithm);
            }
            let (status, headers, answer) = request(input).await;
            assert_eq!(status, StatusCode::OK);
            assert_eq!(headers[CACHE_CONTROL], "no-store");
            assert!(!answer.to_string().contains(word));
            let private = answer["private"].as_str().unwrap();
            let (key, _) = SignedSecretKey::from_armor_single(private.as_bytes()).unwrap();
            let alg = format!("{:?}", key.primary_key.public_params());
            assert!(alg.to_ascii_lowercase().contains(algorithm));
            let (public, fp) = trust::public_key(private).unwrap();
            assert_eq!(answer["fingerprint"], fp);
            assert!(trust::sign(b"test", private, "").is_err());
            assert!(trust::sign(b"test", private, word.trim()).is_err());
            let sig = trust::sign(b"test", private, word).unwrap();
            assert_eq!(trust::verify(b"test", &sig, &[public]).unwrap(), fp);
            let (_, _, view) = call(&rig, get_as("/api/v1/releases", READER)).await;
            assert!(!view.to_string().contains("PRIVATE"));
            assert_eq!(view["key"]["fingerprint"], json!(first));
            if first.is_none() {
                let data = json!({"private":private,"passphrase":word}).to_string();
                let (status, _, _) = call(
                    &rig,
                    Call {
                        method: Method::PUT,
                        path: "/api/v1/releases/key",
                        from: "127.0.0.1",
                        token: Some(ADMIN),
                        body: Some(&data),
                    },
                )
                .await;
                assert_eq!(status, StatusCode::OK);
                first = Some(fp);
            }
        }
    }

    #[tokio::test]
    async fn a_release_is_made_over_the_api() {
        const KEY: &str = include_str!("../testdata/launcher-test-key.asc");
        let off = rig("releases-off");
        let (status, _, body) = call(&off, get_as("/api/v1/releases", READER)).await;
        assert_eq!((status, &body["releases"]), (StatusCode::OK, &json!(null)));
        let rig = rig_with("releases", "[releases]\nserve = false\n");
        let send = async |method: Method, path: &str, token: &str, body: serde_json::Value| {
            let body = body.to_string();
            let path = format!("/api/v1/releases{path}");
            let (status, _, answer) = call(
                &rig,
                Call {
                    method,
                    path: &path,
                    from: "127.0.0.1",
                    token: Some(token),
                    body: Some(&body),
                },
            )
            .await;
            (status, answer)
        };
        // Reading is not changing.
        for (method, path) in [
            (Method::POST, "/settings"),
            (Method::POST, "/publish"),
            (Method::POST, "/uploads"),
            (Method::PUT, "/uploads/x?offset=0"),
            (Method::POST, "/key/generate"),
            (Method::PUT, "/key"),
            (Method::DELETE, "/key"),
            (Method::PUT, "/notices"),
            (Method::POST, "/undo"),
        ] {
            let (status, _) = send(method, path, READER, json!({})).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        send(
            Method::POST,
            "/settings",
            ADMIN,
            json!({ "name": "Jade Road" }),
        )
        .await;
        let file = "x".repeat(40_000);
        let begin = json!({ "group": "windows-x86_64", "path": "Game.exe", "size": file.len() });
        let (status, begun) = send(Method::POST, "/uploads", ADMIN, begin).await;
        assert_eq!(status, StatusCode::CREATED);
        let upload = format!("/uploads/{}", begun["id"].as_str().unwrap());
        // A part is larger than what other requests may carry.
        let path = format!("/api/v1/releases{upload}?offset=0");
        let part = Call {
            method: Method::PUT,
            path: &path,
            from: "127.0.0.1",
            token: Some(ADMIN),
            body: Some(&file),
        };
        let (status, _, body) = call(&rig, part).await;
        assert_eq!((status, &body["have"]), (StatusCode::OK, &json!(40_000)));
        let (status, _) = send(Method::POST, &upload, ADMIN, json!({})).await;
        assert_eq!(status, StatusCode::ACCEPTED);
        for n in 0.. {
            let (status, body) = send(Method::GET, &upload, ADMIN, json!({})).await;
            assert_eq!(status, StatusCode::OK);
            if body["done"] == json!(true) {
                break;
            }
            assert!(n < 500, "it never ended");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        let (status, body) = send(
            Method::PUT,
            "/key",
            ADMIN,
            json!({ "private": KEY, "passphrase": "wrong" }),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(!body.to_string().contains("PRIVATE"));
        let key = json!({ "private": KEY, "passphrase": "only for tests" });
        send(Method::PUT, "/key", ADMIN, key).await;
        let (_, body) = send(Method::POST, "/publish", ADMIN, json!({})).await;
        assert_eq!(body["error"], "the key's passphrase is needed");
        let word = json!({ "passphrase": "only for tests" });
        let (status, body) = send(Method::POST, "/publish", ADMIN, word).await;
        assert_eq!(
            (status, &body["version"]),
            (StatusCode::OK, &json!("1.0.0"))
        );
        let notices = json!({ "notices": [{ "title": "Welcome", "text": "<b>Hi</b>" }], "passphrase": "only for tests" });
        let (status, _) = send(Method::PUT, "/notices", ADMIN, notices).await;
        assert_eq!(status, StatusCode::OK);
        let (_, body) = send(Method::GET, "/notices", READER, json!({})).await;
        assert_eq!(body["notices"][0]["title"], "Welcome");
        let (_, body) = send(Method::GET, "", READER, json!({})).await;
        assert_eq!(body["releases"]["version"], "1.0.0");
        let text = body.to_string();
        assert!(!text.contains("PRIVATE") && !text.contains("only for tests"));
        // Who did it is in the audit trail, and no passphrase with it.
        let trail = serde_json::to_string(&rig.hub.audit(10)).unwrap();
        for what in ["published", "notices", "key"] {
            assert!(trail.contains(&format!("\"what\":\"{what}\"")), "{trail}");
        }
        assert!(!trail.contains("only for tests"));
    }

    #[tokio::test]
    async fn inspection_private_bounded_and_optional() {
        let rig = rig("inspect");
        for path in [
            "/api/v1/inspect/icon/item/42",
            "/api/v1/inspect/model/Hero",
            "/api/v1/inspect/assets",
        ] {
            for (token, want) in [
                (None, StatusCode::UNAUTHORIZED),
                (Some(SITE), StatusCode::FORBIDDEN),
                (Some(READER), StatusCode::NOT_FOUND),
            ] {
                let mut req = Call {
                    token,
                    ..get_as(path, READER)
                };
                if path.ends_with("/assets") {
                    req.method = Method::POST;
                    req.body = Some(r#"{"items":[42],"skills":[]}"#);
                }
                assert_eq!(call(&rig, req).await.0, want);
            }
        }
        let too_many = json!({"items":vec![42;257],"skills":[]}).to_string();
        for body in [
            too_many.as_str(),
            r#"{"items":[],"skills":[],"path":"private"}"#,
        ] {
            let req = Call {
                method: Method::POST,
                body: Some(body),
                ..get_as("/api/v1/inspect/assets", READER)
            };
            assert!(call(&rig, req).await.0.is_client_error());
        }
        assert_eq!(
            call(&rig, get_as("/api/v1/inspect/model/a%2Fb", READER))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
    }

    #[tokio::test]
    async fn map_requires_operator_and_reloads_optional_assets() {
        use truesro_native::core::pk3::synth::{build, Item};
        let rig = rig_with("local-map", "[assets]\ndir = 'local'");
        let list = "/api/v1/map";
        let tile = "/api/v1/map/tiles/1/258";
        for path in [list, tile, "/api/v1/map/players"] {
            assert_eq!(
                call(&rig, get_as(path, SITE)).await.0,
                StatusCode::FORBIDDEN
            );
            assert_eq!(
                call(
                    &rig,
                    Call {
                        token: None,
                        ..get_as(path, READER)
                    }
                )
                .await
                .0,
                StatusCode::UNAUTHORIZED
            );
        }
        assert_eq!(
            call(&rig, get_as(tile, READER)).await.0,
            StatusCode::NOT_FOUND
        );
        let dir = rig.dir.join("local");
        std::fs::create_dir(&dir).unwrap();
        let reload = || Call {
            method: Method::POST,
            ..get_as("/api/v1/reload", ADMIN)
        };
        for valid in [false, true] {
            let mut out = std::io::Cursor::new(Vec::new());
            if valid {
                image::DynamicImage::new_rgb8(4, 4)
                    .write_to(&mut out, image::ImageFormat::Png)
                    .unwrap();
            } else {
                out.get_mut().extend_from_slice(b"broken");
            }
            std::fs::write(
                dir.join("map.pk3"),
                build(&[Item::new("minimap/2x1.png", out.get_ref(), true)], false),
            )
            .unwrap();
            assert_eq!(call(&rig, reload()).await.0, StatusCode::OK);
            tokio::time::timeout(std::time::Duration::from_secs(5), async {
                while assets(&rig.admin).status()["regions"].is_null() {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            let (_, _, body) = call(&rig, get_as(list, READER)).await;
            assert_eq!(
                body["regions"],
                if valid { json!([258]) } else { json!([]) }
            );
        }
        let (status, headers, _) = call(&rig, get_as(tile, READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[CONTENT_TYPE], "image/png");
        std::fs::write(rig.dir.join("openfilter.toml"), config_text("")).unwrap();
        assert_eq!(call(&rig, reload()).await.0, StatusCode::OK);
        assert_eq!(
            call(&rig, get_as(tile, READER)).await.0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn an_address_outside_the_list_reaches_nothing() {
        let rig = rig("outside");
        for path in ["/", "/app.js", "/api/v1/health", "/api/v1/status"] {
            let (status, _, _) = call(
                &rig,
                Call {
                    from: "203.0.113.5",
                    ..get_as(path, ADMIN)
                },
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        // An address inside an allowed range, with the token, is served.
        let (status, _, _) = call(
            &rig,
            Call {
                from: "198.51.100.9",
                ..get_as("/api/v1/status", ADMIN)
            },
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn every_route_but_health_needs_a_token() {
        let rig = rig("token");
        let anon = |path| Call {
            method: Method::GET,
            path,
            from: "127.0.0.1",
            token: None,
            body: None,
        };
        let (status, _, body) = call(&rig, anon("/api/v1/health")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "ok");
        for path in [
            "/api/v1/status",
            "/api/v1/sessions",
            "/api/v1/bans",
            "/api/v1/opcodes",
            "/api/v1/events",
            "/api/v1/events/stream",
            "/api/v1/packs",
            "/api/v1/config",
            "/api/v1/whoami",
            "/api/v1/nothing-here",
        ] {
            let (status, _, _) = call(&rig, anon(path)).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "{path}");
        }
        let (status, _, _) = call(&rig, get_as("/api/v1/status", "of_wrong")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        // The panel's own files are not secret.
        let (status, headers, _) = call(&rig, anon("/")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(headers[CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/html"));
    }

    #[tokio::test]
    async fn names_the_caller() {
        let rig = rig("whoami");
        let (_, _, body) = call(&rig, get_as("/api/v1/whoami", ADMIN)).await;
        assert_eq!(body, json!({ "name": "owner", "role": "admin" }));
        let (_, _, body) = call(&rig, get_as("/api/v1/whoami", READER)).await;
        assert_eq!(body, json!({ "name": "viewer", "role": "read" }));
    }

    #[tokio::test]
    async fn a_read_token_changes_nothing() {
        let rig = rig("read");
        let (status, _, _) = call(&rig, get_as("/api/v1/bans", READER)).await;
        assert_eq!(status, StatusCode::OK);
        for (method, path, body) in [
            (
                Method::POST,
                "/api/v1/bans",
                Some(r#"{"target":"203.0.113.7"}"#),
            ),
            (Method::DELETE, "/api/v1/bans?target=203.0.113.7", None),
            (Method::DELETE, "/api/v1/sessions/1", None),
            (Method::POST, "/api/v1/reload", None),
        ] {
            let (status, _, _) = call(
                &rig,
                Call {
                    method,
                    path,
                    from: "127.0.0.1",
                    token: Some(READER),
                    body,
                },
            )
            .await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        assert!(rig.hub.bans().is_empty());
    }

    #[tokio::test]
    async fn places_lists_and_lifts_a_ban() {
        let rig = rig("bans");
        let post = |body| Call {
            method: Method::POST,
            path: "/api/v1/bans",
            from: "127.0.0.1",
            token: Some(ADMIN),
            body: Some(body),
        };
        let (status, _, body) = call(
            &rig,
            post(r#"{"target":"203.0.113.0/24","reason":"flood\u0007","duration_secs":600}"#),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        assert_eq!(body["ban"]["target"], "203.0.113.0/24");
        assert_eq!(body["ban"]["by"], "owner");
        assert_eq!(
            body["ban"]["reason"], "flood",
            "control characters are removed"
        );
        let created = body["ban"]["created_unix"].as_u64().unwrap();
        assert_eq!(body["ban"]["expires_unix"], created + 600);

        let (_, _, body) = call(&rig, get_as("/api/v1/bans", READER)).await;
        assert_eq!(body["bans"].as_array().unwrap().len(), 1);

        for bad in [
            r#"{"target":"nope"}"#,
            r#"{"target":"0.0.0.0/0"}"#,
            r#"{"target":"::/0"}"#,
            r#"{"target":"203.0.113.9","duration_secs":0}"#,
            r#"{"target":"203.0.113.9","forever":true}"#,
            r#"{"reason":"no target"}"#,
            "not json",
        ] {
            let (status, _, body) = call(&rig, post(bad)).await;
            assert!(status.is_client_error(), "{bad}: {status}");
            assert!(body["error"].is_string(), "{bad}");
        }
        assert_eq!(rig.hub.bans().len(), 1);

        let lift = |path| Call {
            method: Method::DELETE,
            path,
            from: "127.0.0.1",
            token: Some(ADMIN),
            body: None,
        };
        let (status, _, _) = call(&rig, lift("/api/v1/bans?target=203.0.113.1")).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "a ban is lifted by its exact target"
        );
        let (status, _, _) = call(&rig, lift("/api/v1/bans?target=203.0.113.0%2F24")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(rig.hub.bans().is_empty());
        let (status, _, _) = call(&rig, lift("/api/v1/bans?target=garbage")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn account_bans_are_placed_listed_and_lifted() {
        let rig = rig("accountbans");
        let post = |token, body| Call {
            method: Method::POST,
            path: "/api/v1/account-bans",
            from: "127.0.0.1",
            token: Some(token),
            body: Some(body),
        };
        // A read token may not place one.
        let (status, _, _) = call(&rig, post(READER, r#"{"account":"Pain"}"#)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(rig.hub.account_bans().is_empty());

        let (status, _, body) = call(
            &rig,
            post(
                ADMIN,
                r#"{"account":" Pain ","reason":"botting\u0007","duration_secs":600}"#,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["ban"]["account"], "Pain");
        assert_eq!(body["ban"]["reason"], "botting");
        assert_eq!(body["ban"]["by"], "owner");
        let created = body["ban"]["created_unix"].as_u64().unwrap();
        assert_eq!(body["ban"]["expires_unix"], created + 600);

        let (_, _, body) = call(&rig, get_as("/api/v1/account-bans", READER)).await;
        assert_eq!(body["bans"].as_array().unwrap().len(), 1);
        let (_, _, body) = call(&rig, get_as("/api/v1/status", READER)).await;
        assert_eq!(body["account_bans"], 1);
        assert_eq!(body["bans"], 0);

        let long = format!(r#"{{"account":"{}"}}"#, "x".repeat(65));
        for bad in [
            r#"{"account":""}"#,
            r#"{"account":"   "}"#,
            r#"{"account":"a\nb"}"#,
            r#"{"account":"Pain","duration_secs":0}"#,
            r#"{"account":"Pain","forever":true}"#,
            r#"{"reason":"no account"}"#,
            long.as_str(),
            "not json",
        ] {
            let (status, _, body) = call(&rig, post(ADMIN, bad)).await;
            assert!(status.is_client_error(), "{bad}: {status}");
            assert!(body["error"].is_string(), "{bad}");
        }
        assert_eq!(rig.hub.account_bans().len(), 1);

        let lift = |path, token| Call {
            method: Method::DELETE,
            path,
            from: "127.0.0.1",
            token: Some(token),
            body: None,
        };
        let (status, _, _) = call(&rig, lift("/api/v1/account-bans?account=pain", READER)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = call(&rig, lift("/api/v1/account-bans?account=Konan", ADMIN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // Lifted whatever the case it is written in.
        let (status, _, _) = call(&rig, lift("/api/v1/account-bans?account=pain", ADMIN)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(rig.hub.account_bans().is_empty());
    }

    #[tokio::test]
    async fn maintenance_is_turned_on_and_off_by_an_admin() {
        let rig = rig("maintenance");
        let put = |token, body| Call {
            method: Method::PUT,
            path: "/api/v1/maintenance",
            from: "127.0.0.1",
            token: Some(token),
            body: Some(body),
        };
        let (_, _, body) = call(&rig, get_as("/api/v1/maintenance", READER)).await;
        assert_eq!(body["maintenance"], serde_json::Value::Null);

        let (status, _, _) = call(&rig, put(READER, r#"{"on":true}"#)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(rig.hub.maintenance().is_none());

        let (status, _, body) = call(
            &rig,
            put(ADMIN, r#"{"on":true,"note":"patch day\u0007","kick":true}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["maintenance"]["by"], "owner");
        assert_eq!(body["maintenance"]["note"], "patch day");
        assert_eq!(body["kicked"], 0);
        let (_, _, body) = call(&rig, get_as("/api/v1/status", READER)).await;
        assert_eq!(body["maintenance"]["by"], "owner");

        for bad in [
            r#"{"on":false,"kick":true}"#,
            r#"{"note":"no on"}"#,
            r#"{"on":"yes"}"#,
            r#"{"on":true,"until":5}"#,
        ] {
            let (status, _, _) = call(&rig, put(ADMIN, bad)).await;
            assert!(status.is_client_error(), "{bad}: {status}");
        }
        assert!(rig.hub.maintenance().is_some());

        let (status, _, body) = call(&rig, put(ADMIN, r#"{"on":false}"#)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["maintenance"], serde_json::Value::Null);
        assert!(rig.hub.maintenance().is_none());
    }

    #[tokio::test]
    async fn lists_accounts_and_refuses_to_kick_one_that_is_not_there() {
        let rig = rig("accounts");
        let (status, _, body) = call(&rig, get_as("/api/v1/accounts", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["accounts"], json!([]));
        let kick = |token| Call {
            method: Method::DELETE,
            path: "/api/v1/accounts/Pain/sessions",
            from: "127.0.0.1",
            token: Some(token),
            body: None,
        };
        let (status, _, _) = call(&rig, kick(READER)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = call(&rig, kick(ADMIN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn an_account_is_listed_with_what_is_known_about_it() {
        let rig = rig("account");
        let ip: IpAddr = "198.51.100.4".parse().unwrap();
        rig.hub.emit(Event::Login {
            session: 7,
            ip,
            username: Some("Pain".into()),
            device: Some("a0b1c2d3e4f5".into()),
        });
        rig.hub.emit(Event::CharacterEntered {
            session: 7,
            ip,
            username: Some("pain".into()),
            character: "Nagato".into(),
        });
        // Somebody else, and a connection that is not this account's.
        rig.hub.emit(Event::Login {
            session: 8,
            ip: "198.51.100.9".parse().unwrap(),
            username: Some("Konan".into()),
            device: None,
        });
        rig.hub.emit(Event::Kicked {
            session: 8,
            by: "owner".into(),
        });
        rig.hub.emit(Event::Kicked {
            session: 7,
            by: "owner".into(),
        });
        rig.hub
            .mute(MuteKind::Character, "nagato", "spam", "owner", None)
            .unwrap();
        rig.hub
            .mute(MuteKind::Character, "Paper", "spam", "owner", None)
            .unwrap();

        let (status, _, body) = call(&rig, get_as("/api/v1/accounts/PAIN", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["account"], "PAIN");
        assert_eq!(body["online"], false);
        assert_eq!(body["characters"], json!(["Nagato"]));
        assert_eq!(body["addresses"], json!(["198.51.100.4"]));
        assert_eq!(body["devices"], json!(["a0b1c2d3e4f5"]));
        let kinds: Vec<&str> = body["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["type"].as_str().unwrap())
            .collect();
        assert_eq!(kinds, ["login", "character_entered", "kicked"]);
        assert_eq!(body["events"][2]["session"], 7);
        // The mute on its character is its own; the other is not.
        assert_eq!(body["mutes"].as_array().unwrap().len(), 1);
        assert_eq!(body["mutes"][0]["name"], "nagato");
        assert_eq!(body["ban"], json!(null));
        assert_eq!(body["chat"], json!([]));

        // An account nothing is known about is an empty page, not an error.
        let (status, _, body) = call(&rig, get_as("/api/v1/accounts/nobody", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["events"], json!([]));
        assert_eq!(body["online"], false);
    }

    /// A stand-in for the game server's control API: answers each request    /// by its first line, and keeps what it was sent.
    async fn control_stand_in() -> (String, Arc<Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = Arc::clone(&seen);
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut got = Vec::new();
                let mut buf = [0u8; 2048];
                loop {
                    let n = stream.read(&mut buf).await.unwrap_or(0);
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    let Some(head_end) = text.find("\r\n\r\n") else {
                        if n == 0 {
                            break;
                        }
                        continue;
                    };
                    let length: usize = text[..head_end]
                        .to_ascii_lowercase()
                        .split("content-length: ")
                        .nth(1)
                        .and_then(|rest| rest.split("\r\n").next().map(str::to_string))
                        .map_or(0, |n| n.parse().unwrap());
                    if n == 0 || got.len() >= head_end + 4 + length {
                        break;
                    }
                }
                let text = String::from_utf8_lossy(&got).to_string();
                let line = text.lines().next().unwrap_or("").to_string();
                let authorized =
                    text.contains("\r\nAuthorization: Bearer filter-control-secret\r\n");
                let (status, body) = if !authorized {
                    (
                        "401 Unauthorized",
                        r#"{"error":{"code":"unauthorized","message":"no"}}"#,
                    )
                } else if line.starts_with("PUT /v1/players/Aria/ui/windows/") {
                    ("200 OK", r#"{"ok":true}"#)
                } else if line.starts_with("POST /v1/characters/Aria/autoequip ") {
                    if text.contains(r#""mode":"all""#) {
                        ("200 OK", r#"{"ok":true,"worn":[{"slot":6}],"bag":[]}"#)
                    } else {
                        ("200 OK", r#"{"ok":true,"worn":[],"bag":[]}"#)
                    }
                } else if line.starts_with("POST /v1/characters/Bram/autoequip ") {
                    (
                        "409 Conflict",
                        r#"{"error":{"code":"no_room","message":"full"}}"#,
                    )
                } else if line.starts_with("POST /v1/message ") {
                    ("200 OK", r#"{"ok":true}"#)
                } else if line.starts_with("GET /v1/status ") {
                    ("200 OK", r#"{"api":"v1","players_online":3}"#)
                } else if line.starts_with("GET /v1/players ") {
                    (
                        "200 OK",
                        r#"{"count":3,"players":[{"name":"Aria","account":"alice","account_id":4,"level":40,"ip":"198.51.100.1","device":"aaaaaaaaaaaa"},{"name":"Alt","account":"alt","level":20,"ip":"198.51.100.1","device":"aaaaaaaaaaaa"},{"name":"Bram","account":"full","level":30,"ip":"198.51.100.2","device":"bbbbbbbbbbbb"}]}"#,
                    )
                } else if line.starts_with("POST /v1/silk ") && text.contains(r#""account":"full""#)
                {
                    (
                        "409 Conflict",
                        r#"{"error":{"code":"refused","message":"no such account"}}"#,
                    )
                } else if line.starts_with("POST /v1/silk ") {
                    ("200 OK", r#"{"ok":true,"changed":100,"balance":100}"#)
                } else if line.starts_with("POST /v1/notice ") {
                    ("200 OK", r#"{"ok":true,"reached":3}"#)
                } else if line.starts_with("POST /v1/kick ") {
                    (
                        "409 Conflict",
                        r#"{"error":{"code":"refused","message":"no character named Bram is in the world"}}"#,
                    )
                } else {
                    (
                        "404 Not Found",
                        r#"{"error":{"code":"not_found","message":"nothing here"}}"#,
                    )
                };
                kept.lock().unwrap().push(text);
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        (addr, seen)
    }

    #[tokio::test]
    async fn a_handout_reaches_one_account_per_pc_and_says_who_did_not_get_it() {
        let (addr, seen) = control_stand_in().await;
        let rig = rig_with(
            "handout",
            &format!("[control]\nurl = \"http://{addr}\"\ntoken_file = \"control-token.txt\"\n"),
        );
        std::fs::write(rig.dir.join("control-token.txt"), "filter-control-secret\n").unwrap();
        let post = |token, body: &'static str| Call {
            method: Method::POST,
            path: "/api/v1/handout",
            from: "127.0.0.1",
            token: Some(token),
            body: Some(body),
        };
        let silk = r#"{"silk": {"amount": 100, "balance": "gift"}, "request_id": "panel-h1"}"#;
        let (status, _, _) = call(&rig, post(READER, silk)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = call(
            &rig,
            post(ADMIN, r#"{"silk": {"amount": 0}, "request_id": "x"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);

        let (status, _, body) = call(
            &rig,
            post(
                ADMIN,
                r#"{"silk": {"amount": 100}, "request_id": "panel-h1", "dry_run": true}"#,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        // alice and alt share a PC: alice, the higher level.
        assert_eq!(body["would"], 2);
        assert_eq!(body["accounts"], json!(["alice", "full"]));
        let before = seen.lock().unwrap().len();

        let (status, _, body) = call(&rig, post(ADMIN, silk)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["given"], 1);
        assert_eq!(body["failures"], 1);
        assert_eq!(body["failed"][0], "full: no such account");
        let sent = seen.lock().unwrap().clone();
        let grants: Vec<&String> = sent[before..]
            .iter()
            .filter(|r| r.starts_with("POST /v1/silk "))
            .collect();
        assert_eq!(grants.len(), 2);
        assert!(grants[0].contains(r#""kind":"gift""#), "{}", grants[0]);
        assert!(
            grants[0].contains(r#""request_id":"of-all-"#),
            "{}",
            grants[0]
        );
        assert!(
            grants[0].contains("-4\""),
            "by the account's id: {}",
            grants[0]
        );

        let events = serde_json::to_value(rig.hub.recent_events(5)).unwrap();
        let handout = events
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["type"] == "handout")
            .unwrap();
        assert_eq!(handout["by"], "owner");
        assert_eq!(handout["what"], "100 gift");
        assert_eq!(handout["accounts"], json!(["alice"]));
    }

    #[tokio::test]
    async fn a_planned_hand_out_gives_at_its_time_under_the_plans_name() {
        let (addr, seen) = control_stand_in().await;
        let rig = rig_with(
            "planned-handout",
            &format!("[control]\nurl = \"http://{addr}\"\ntoken_file = \"control-token.txt\"\n"),
        );
        std::fs::write(rig.dir.join("control-token.txt"), "filter-control-secret\n").unwrap();
        let now = super::now_unix();
        let plan = format!(
            r#"{{"name": "Weekend silk", "action": {{"kind": "handout", "handout": {{"silk": {{"amount": 25}}}}}}, "start_unix": {now}, "every_days": 7}}"#
        );
        let (status, _, body) = call(
            &rig,
            Call {
                method: Method::POST,
                path: "/api/v1/schedule",
                from: "127.0.0.1",
                token: Some(ADMIN),
                body: Some(&plan),
            },
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");

        rig.admin.scheduler.tick().await;
        let sent = seen.lock().unwrap().clone();
        let grants: Vec<&String> = sent
            .iter()
            .filter(|r| r.starts_with("POST /v1/silk "))
            .collect();
        assert_eq!(grants.len(), 2, "{sent:?}");
        assert!(
            grants[0].contains(r#""reason":"Weekend silk""#),
            "{}",
            grants[0]
        );
        assert!(grants[0].contains(r#""amount":25"#), "{}", grants[0]);

        let events = serde_json::to_value(rig.hub.recent_events(10)).unwrap();
        let events = events.as_array().unwrap();
        let handout = events.iter().find(|e| e["type"] == "handout").unwrap();
        assert_eq!(handout["by"], "schedule: Weekend silk");
        let started = events
            .iter()
            .find(|e| e["type"] == "scheduled" && e["step"] == "started")
            .unwrap();
        assert_eq!(
            started["detail"], "25 silk given to 1, 1 could not get it",
            "{started}"
        );
        // It comes round next week, and has not run twice.
        rig.admin.scheduler.tick().await;
        let again = seen.lock().unwrap().len();
        assert_eq!(again, sent.len());
    }

    #[tokio::test]
    async fn register_opens_over_control_and_does_not_trust_form_identity() {
        let (addr, seen) = control_stand_in().await;
        let rig = rig_with(
            "register",
            &format!("[control]\nurl = \"http://{addr}\"\ntoken_file = \"control-token.txt\"\n"),
        );
        std::fs::write(rig.dir.join("control-token.txt"), "filter-control-secret\n").unwrap();
        let a = &rig.admin;
        let host = crate::ingame::Host::load(
            None,
            openfilter_core::ingame::InGame {
                enabled: true,
                ..Default::default()
            },
            a.control.clone().unwrap(),
            a.ranker.clone(),
            a.scheduler.clone(),
            a.games.clone(),
        )
        .unwrap();
        let game = serde_json::from_value(
            json!({"name":"Evening draw","game":{"kind":"lottery","word":"join"}}),
        )
        .unwrap();
        a.games.add(game, "owner").unwrap();
        let play = a.games.start(1, "owner").await.unwrap();
        let event = |button: Option<String>| Event::Ui {
            kind: if button.is_some() {
                "ui_action"
            } else {
                "ui_menu"
            }
            .to_string(),
            character: "Aria".into(),
            account: Some("os_test".into()),
            entry: Some("of.events".into()),
            window: Some("of.events".into()),
            button,
            inputs: [("account".into(), "forged".into())].into_iter().collect(),
            picks: Default::default(),
            time: String::new(),
        };
        host.handle(&event(None)).await;
        let button = format!("join.{}", play["run"]);
        host.handle(&event(Some(button.clone()))).await;
        let requests = seen.lock().unwrap();
        let windows = requests
            .iter()
            .filter(|s| s.starts_with("PUT /v1/players/Aria/ui/windows/of.events "))
            .collect::<Vec<_>>();
        assert_eq!(windows.len(), 2);
        assert!(windows[0].contains(&button));
        assert!(windows[1].contains("Unable to confirm your session"));
        assert!(!windows[1].contains("forged"));
        assert_eq!(a.games.list()["playing"]["entrants"], 0);
    }

    #[tokio::test]
    async fn auto_equip_dresses_on_a_press_and_upgrades_after_a_teleport() {
        let (addr, seen) = control_stand_in().await;
        let rig = rig_with(
            "autoequip",
            &format!("[control]\nurl = \"http://{addr}\"\ntoken_file = \"control-token.txt\"\n"),
        );
        std::fs::write(rig.dir.join("control-token.txt"), "filter-control-secret\n").unwrap();
        let a = &rig.admin;
        let host = |enabled: bool, on_teleport: bool| {
            let mut config = openfilter_core::ingame::InGame {
                enabled: true,
                ..Default::default()
            };
            config.auto_equip.enabled = enabled;
            config.auto_equip.on_teleport = on_teleport;
            crate::ingame::Host::load(
                None,
                config,
                a.control.clone().unwrap(),
                a.ranker.clone(),
                a.scheduler.clone(),
                a.games.clone(),
            )
            .unwrap()
        };
        let event = |kind: &str, character: &str| Event::Ui {
            kind: kind.into(),
            character: character.into(),
            account: None,
            entry: (kind == "ui_menu").then(|| "of.autoequip".into()),
            window: None,
            button: None,
            inputs: Default::default(),
            picks: Default::default(),
            time: String::new(),
        };
        let sent = || std::mem::take(&mut *seen.lock().unwrap());

        // Off: neither does anything. On, without teleports: only a press.
        host(false, true).handle(&event("ui_menu", "Aria")).await;
        host(false, true).handle(&event("teleported", "Aria")).await;
        host(true, false).handle(&event("teleported", "Aria")).await;
        assert!(sent().is_empty());

        let on = host(true, true);
        on.handle(&event("ui_menu", "Aria")).await;
        let requests = sent();
        assert_eq!(requests.len(), 2, "{requests:?}");
        assert!(requests[0].starts_with("POST /v1/characters/Aria/autoequip "));
        assert!(requests[0].contains(r#""mode":"all""#) && requests[0].contains(r#""plus":5"#));
        assert!(requests[1].starts_with("POST /v1/message "));
        assert!(requests[1].contains("you have new gear"), "{}", requests[1]);

        // A teleport that changed nothing is not talked about.
        on.handle(&event("teleported", "Aria")).await;
        let requests = sent();
        assert_eq!(requests.len(), 1, "{requests:?}");
        assert!(requests[0].contains(r#""mode":"upgrade""#));

        // Refused: a press says why, a teleport does not.
        on.handle(&event("ui_menu", "Bram")).await;
        on.handle(&event("teleported", "Bram")).await;
        let requests = sent();
        assert_eq!(requests.len(), 3, "{requests:?}");
        assert!(
            requests[1].contains("Make room in your bag"),
            "{}",
            requests[1]
        );

        // A name that is not one segment of a path asks for nothing.
        on.handle(&event("ui_menu", "../Aria")).await;
        on.handle(&event("teleported", "../Aria")).await;
        assert!(sent().is_empty());
    }

    #[tokio::test]
    async fn a_chat_game_is_made_played_won_and_paid_once() {
        let (addr, seen) = control_stand_in().await;
        let rig = rig_with(
            "chatgame",
            &format!("[control]\nurl = \"http://{addr}\"\ntoken_file = \"control-token.txt\"\n"),
        );
        std::fs::write(rig.dir.join("control-token.txt"), "filter-control-secret\n").unwrap();
        let send = |method: Method, path: &'static str, token, body: Option<&'static str>| Call {
            method,
            path,
            from: "127.0.0.1",
            token: Some(token),
            body,
        };
        let game = r#"{"name": "Lucky number", "seconds": 60,
            "prize": {"silk": {"amount": 15, "balance": "gift"}},
            "game": {"kind": "number", "min": 1, "max": 9}}"#;
        let (status, _, _) = call(
            &rig,
            send(Method::POST, "/api/v1/chatgames", READER, Some(game)),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, body) = call(
            &rig,
            send(Method::POST, "/api/v1/chatgames", ADMIN, Some(game)),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["game"]["id"], 1);
        let (status, _, _) = call(
            &rig,
            send(
                Method::POST,
                "/api/v1/chatgames",
                ADMIN,
                Some(r#"{"name": "x", "game": {"kind": "dice"}}"#),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        let (status, _, _) = call(
            &rig,
            send(Method::POST, "/api/v1/chatgames/9/start", ADMIN, None),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let (status, _, body) = call(
            &rig,
            send(Method::POST, "/api/v1/chatgames/1/start", ADMIN, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let answer = body["playing"]["answer"].as_str().unwrap().to_string();
        let (status, _, _) = call(
            &rig,
            send(Method::POST, "/api/v1/chatgames/1/start", ADMIN, None),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "one game at a time");

        let line = |character: &str, text: &str| openfilter_proxy::ChatEntry {
            seq: 0,
            unix: 0,
            session: 1,
            ip: "198.51.100.1".parse().unwrap(),
            account: Some("alice".into()),
            character: Some(character.into()),
            channel: openfilter_core::chat::Channel::All,
            target: String::new(),
            text: text.into(),
            refused: None,
            device: None,
        };
        let wrong = if answer == "1" { "2" } else { "1" };
        rig.admin.games.heard(&line("Aria", wrong)).await;
        rig.admin.games.heard(&line("Aria", &answer)).await;
        rig.admin.games.heard(&line("Aria", &answer)).await;
        let sent = seen.lock().unwrap().clone();
        let grants: Vec<&String> = sent
            .iter()
            .filter(|r| r.starts_with("POST /v1/silk "))
            .collect();
        assert_eq!(grants.len(), 1, "{sent:?}");
        assert!(
            grants[0].contains(r#""request_id":"of-game-"#),
            "{}",
            grants[0]
        );
        assert!(grants[0].contains(r#""amount":15"#), "{}", grants[0]);
        let notices = sent
            .iter()
            .filter(|r| r.starts_with("POST /v1/notice "))
            .count();
        assert!(notices >= 3, "the question, the winner, the end: {sent:?}");

        let events = serde_json::to_value(rig.hub.recent_events(20)).unwrap();
        let won = events
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["type"] == "chat_game" && e["step"] == "won")
            .unwrap();
        assert_eq!(won["character"], "Aria");
        let (_, _, list) = call(&rig, get_as("/api/v1/chatgames", READER)).await;
        assert_eq!(list["playing"]["over"], true, "{list}");
        assert_eq!(list["playing"]["winners"][0]["character"], "Aria");
        let (status, _, _) = call(
            &rig,
            send(Method::POST, "/api/v1/chatgames/stop", ADMIN, None),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "it is over already");
        let (status, _, _) = call(
            &rig,
            send(Method::DELETE, "/api/v1/chatgames/1", ADMIN, None),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_website_token_reads_the_public_facts_and_nothing_else() {
        let rig = rig("site");
        let fields: std::collections::BTreeMap<String, serde_json::Value> =
            serde_json::from_value(json!({"killer": {"character": "Aria", "account": "alice"},
                "monster": {"code": "MOB_X", "name": "Big One"}, "zone": "somewhere",
                "region": 99, "local": {"region": 99, "x": 1.0, "z": 2.0}}))
            .unwrap();
        rig.admin.ranker.handle(&openfilter_proxy::Stamped {
            seq: 1,
            unix: 1_000,
            event: Event::Game {
                kind: "unique_killed".into(),
                code: "kill".into(),
                time: String::new(),
                fields,
            },
        });
        for path in [
            "/api/v1/status",
            "/api/v1/sessions",
            "/api/v1/rankings",
            "/api/v1/gamelog",
            "/api/v1/chatgames",
            "/api/v1/server/players",
        ] {
            let (status, _, _) = call(&rig, get_as(path, SITE)).await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{path}");
        }
        let (status, _, body) = call(&rig, get_as("/api/v1/whoami", SITE)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["role"], "site");

        let (status, _, body) = call(&rig, get_as("/api/v1/site/status", SITE)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["online"], 0);
        assert_eq!(body["maintenance"], false);

        let (status, _, body) = call(&rig, get_as("/api/v1/site/online?hours=48", SITE)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["every"], "hour");
        assert!(body["samples"].is_array());
        assert_eq!(body["peak"], 0);
        let (status, _, _) = call(&rig, get_as("/api/v1/site/online?minutes=5", SITE)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (_, _, body) = call(&rig, get_as("/api/v1/site/rankings", SITE)).await;
        assert_eq!(body["rows"][0]["character"], "Aria");
        assert!(body["rows"][0].get("account").is_none(), "{body}");
        let (status, _, _) = call(&rig, get_as("/api/v1/site/rankings?board=x", SITE)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        let (_, _, body) = call(&rig, get_as("/api/v1/site/uniques", SITE)).await;
        let u = &body["uniques"][0];
        assert_eq!(u["killer"], "Aria");
        assert_eq!(u["zone"], "somewhere");
        assert_eq!(body["history"][0]["killer"], "Aria");
        assert_eq!(body["history"][0]["zone"], "somewhere");
        let text = body.to_string();
        assert!(!text.contains("alice") && !text.contains("local"), "{text}");

        let (status, _, body) = call(&rig, get_as("/api/v1/site/events", SITE)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["planned"], json!([]));
        assert!(body["chat_game"].is_null());

        // A reader may look as a website does; a website may change nothing.
        let (status, _, _) = call(&rig, get_as("/api/v1/site/status", READER)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(
            &rig,
            Call {
                method: Method::DELETE,
                path: "/api/v1/rankings",
                from: "127.0.0.1",
                token: Some(SITE),
                body: None,
            },
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
    }

    #[tokio::test]
    async fn the_game_log_answers_a_search_by_character() {
        let rig = rig("gamelog");
        let now = super::now_unix() as u64;
        let kill = |seq, killer: &str| openfilter_proxy::Stamped {
            seq,
            unix: now - 10 + seq,
            event: Event::Game {
                kind: "pvp_kill".into(),
                code: "free_pvp".into(),
                time: String::new(),
                fields: serde_json::from_value(json!({
                    "killer": {"character": killer, "account": "a"},
                    "victim": {"character": "Cid", "account": "c"}
                }))
                .unwrap(),
            },
        };
        rig.admin.gamelog.handle(&kill(1, "Aria"));
        rig.admin.gamelog.handle(&kill(2, "Bram"));
        let (status, _, body) = call(&rig, get_as("/api/v1/gamelog?character=aria", READER)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["days"], 30);
        assert_eq!(body["events"].as_array().unwrap().len(), 1, "{body}");
        assert_eq!(body["events"][0]["killer"]["character"], "Aria");
        let (_, _, body) = call(
            &rig,
            get_as(
                "/api/v1/gamelog?character=cid&kind=pvp_kill&limit=1",
                READER,
            ),
        )
        .await;
        assert_eq!(body["events"][0]["seq"], 2, "newest first: {body}");
        assert!(body["next"].is_string(), "{body}");
        for bad in [
            "/api/v1/gamelog?who=x",
            "/api/v1/gamelog?limit=0",
            "/api/v1/gamelog?before=yesterday",
        ] {
            let (status, _, _) = call(&rig, get_as(bad, READER)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }
    }

    #[tokio::test]
    async fn rankings_count_the_game_and_start_over_for_an_admin() {
        let rig = rig("rankings");
        let fields: std::collections::BTreeMap<String, serde_json::Value> =
            serde_json::from_value(json!({"killer": {"character": "Aria", "account": "alice"}}))
                .unwrap();
        let stamped = |seq| openfilter_proxy::Stamped {
            seq,
            unix: 1_000 + seq,
            event: Event::Game {
                kind: "unique_killed".into(),
                code: "kill".into(),
                time: String::new(),
                fields: fields.clone(),
            },
        };
        rig.admin.ranker.handle(&stamped(1));
        rig.admin.ranker.handle(&stamped(2));

        let (status, _, body) = call(&rig, get_as("/api/v1/rankings", READER)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["board"], "uniques");
        assert_eq!(body["rows"][0]["character"], "Aria");
        assert_eq!(body["rows"][0]["uniques"], 2);
        assert_eq!(body["rows"][0]["place"], 1);
        let (_, _, body) = call(&rig, get_as("/api/v1/rankings?board=kills", READER)).await;
        assert_eq!(body["rows"], json!([]));
        let (_, _, body) = call(&rig, get_as("/api/v1/rankings?character=aria", READER)).await;
        assert_eq!(body["places"]["uniques"], 1);
        for bad in ["/api/v1/rankings?board=levels", "/api/v1/rankings?sort=x"] {
            let (status, _, _) = call(&rig, get_as(bad, READER)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }
        let (_, _, body) = call(&rig, get_as("/api/v1/uniques", READER)).await;
        assert_eq!(
            body["uniques"],
            json!([]),
            "a kill without a monster tracks none"
        );
        let (status, _, _) = call(&rig, get_as("/api/v1/rankings?character=Nobody", READER)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let reset = |token| Call {
            method: Method::DELETE,
            path: "/api/v1/rankings",
            from: "127.0.0.1",
            token: Some(token),
            body: None,
        };
        let (status, _, _) = call(&rig, reset(READER)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) = call(&rig, reset(ADMIN)).await;
        assert_eq!(status, StatusCode::OK);
        let (_, _, body) = call(&rig, get_as("/api/v1/rankings", READER)).await;
        assert_eq!(body["characters"], 0);
        let events = serde_json::to_value(rig.hub.recent_events(5)).unwrap();
        assert!(
            events
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["type"] == "rankings_reset"
                    && e["by"] == "owner"
                    && e["characters"] == 1),
            "{events}"
        );
    }

    #[tokio::test]
    async fn map_roster_keeps_only_display_fields() {
        let (addr, _seen) = control_stand_in().await;
        let rig = rig_with(
            "map-control",
            &format!("[control]\nurl = \"http://{addr}\"\ntoken_file = \"control-token.txt\"\n"),
        );
        std::fs::write(rig.dir.join("control-token.txt"), "filter-control-secret\n").unwrap();
        let (status, _, body) = call(&rig, get_as("/api/v1/map/players", READER)).await;
        assert_eq!(status, StatusCode::OK);
        let player = &body["players"][0];
        assert_eq!(player["name"], "Aria");
        for field in ["ip", "device", "account", "account_id"] {
            assert!(player.get(field).is_none());
        }
    }

    #[tokio::test]
    async fn requests_for_the_game_server_are_passed_on_under_the_filters_token() {
        let (addr, seen) = control_stand_in().await;
        let rig = rig_with(
            "control",
            &format!("[control]\nurl = \"http://{addr}\"\ntoken_file = \"control-token.txt\"\n"),
        );
        std::fs::write(rig.dir.join("control-token.txt"), "filter-control-secret\n").unwrap();
        let send = |method, path, token, body| Call {
            method,
            path,
            from: "127.0.0.1",
            token: Some(token),
            body,
        };

        let (_, _, status_body) = call(&rig, get_as("/api/v1/status", READER)).await;
        assert_eq!(status_body["control"], true);

        // A read: any token.
        let (status, _, body) = call(&rig, get_as("/api/v1/server/status", READER)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["players_online"], 3);

        // A change: an admin token, and an event.
        let notice = r#"{"text":"restart at noon"}"#;
        let (status, _, _) = call(
            &rig,
            send(Method::POST, "/api/v1/server/notice", READER, Some(notice)),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, body) = call(
            &rig,
            send(Method::POST, "/api/v1/server/notice", ADMIN, Some(notice)),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["reached"], 3);

        // The game's refusal, in the server's words and this API's shape.
        let (status, _, body) = call(
            &rig,
            send(
                Method::POST,
                "/api/v1/server/kick",
                ADMIN,
                Some(r#"{"character":"Bram"}"#),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(body["error"], "no character named Bram is in the world");

        // Not that API's route, or not a JSON object: nothing is sent.
        let before = seen.lock().unwrap().len();
        for (method, path, body) in [
            (Method::GET, "/api/v1/server/secrets", None),
            (Method::POST, "/api/v1/server/status", None),
            (Method::POST, "/api/v1/server/notice", Some("[1]")),
            (Method::POST, "/api/v1/server/notice", Some("not json")),
        ] {
            let (status, _, _) = call(&rig, send(method, path, ADMIN, body)).await;
            assert!(status.is_client_error(), "{path}: {status}");
        }
        assert_eq!(seen.lock().unwrap().len(), before);

        let sent = seen.lock().unwrap().clone();
        assert_eq!(sent.len(), 3);
        assert!(sent[1].starts_with("POST /v1/notice HTTP/1.1\r\n"));
        assert!(sent[1].ends_with(notice));
        // The operator's own token never goes on to the server.
        assert!(sent.iter().all(|request| !request.contains(ADMIN)));

        let events = serde_json::to_value(rig.hub.recent_events(10)).unwrap();
        let control: Vec<&serde_json::Value> = events
            .as_array()
            .unwrap()
            .iter()
            .filter(|e| e["type"] == "server_control")
            .collect();
        assert_eq!(control.len(), 2, "{events}");
        assert_eq!(control[0]["what"], "notice");
        assert_eq!(control[0]["by"], "owner");
        assert_eq!(control[0]["refused"], serde_json::Value::Null);
        assert!(control[0]["detail"]
            .as_str()
            .unwrap()
            .contains("restart at noon"));
        assert_eq!(control[1]["what"], "kick");
        assert_eq!(
            control[1]["refused"],
            "no character named Bram is in the world"
        );
        assert!(!events.to_string().contains("filter-control-secret"));

        // Round 923's reads: a list's query goes on, a name is encoded again,
        // and anything but q, limit and offset is refused here.
        call(
            &rig,
            get_as("/api/v1/server/characters?q=Ar&limit=5", READER),
        )
        .await;
        call(
            &rig,
            get_as("/api/v1/server/characters/%C3%81ria%20B/items", READER),
        )
        .await;
        let before = seen.lock().unwrap().len();
        let (status, _, _) = call(&rig, get_as("/api/v1/server/guilds?sort=gp", READER)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, _) = call(
            &rig,
            send(
                Method::POST,
                "/api/v1/server/notice?q=x",
                ADMIN,
                Some(notice),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let sent = seen.lock().unwrap().clone();
        assert_eq!(sent.len(), before);
        assert!(
            sent[3].starts_with("GET /v1/characters?q=Ar&limit=5 HTTP/1.1\r\n"),
            "{}",
            sent[3]
        );
        assert!(
            sent[4].starts_with("GET /v1/characters/%C3%81ria%20B/items HTTP/1.1\r\n"),
            "{}",
            sent[4]
        );

        // Round 924's take: an admin's, with its request_id and count as the
        // query, and an event that names the path.
        let take = "/api/v1/server/characters/Aria/items/inventory/3?request_id=t-1&count=2";
        let (status, _, _) = call(&rig, send(Method::DELETE, take, READER, None)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        call(&rig, send(Method::DELETE, take, ADMIN, None)).await;
        let last = seen.lock().unwrap().last().cloned().unwrap();
        assert!(
            last.starts_with(
                "DELETE /v1/characters/Aria/items/inventory/3?request_id=t-1&count=2 HTTP/1.1\r\n"
            ),
            "{last}"
        );
        let events = serde_json::to_value(rig.hub.recent_events(3)).unwrap();
        assert!(
            events
                .as_array()
                .unwrap()
                .iter()
                .any(|e| e["what"] == "take"
                    && e["detail"]
                        .as_str()
                        .unwrap()
                        .contains("characters/Aria/items/inventory/3")),
            "{events}"
        );
        // A token the server does not take is the filter's fault, and is not
        // answered as if the operator's token were wrong.
        std::fs::write(
            rig.dir.join("control-token.txt"),
            "another-secret-entirely\n",
        )
        .unwrap();
        let (status, _, body) = call(&rig, get_as("/api/v1/server/status", READER)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert!(body["error"].as_str().unwrap().contains("control token"));
    }

    #[tokio::test]
    async fn without_a_control_section_nothing_is_passed_on() {
        let rig = rig("nocontrol");
        let (_, _, body) = call(&rig, get_as("/api/v1/status", READER)).await;
        assert_eq!(body["control"], false);
        let (status, _, body) = call(&rig, get_as("/api/v1/server/status", READER)).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert!(body["error"].as_str().unwrap().contains("[control]"));
    }

    #[tokio::test]
    async fn mutes_are_placed_listed_and_lifted() {
        let rig = rig("mutes");
        let post = |token, body| Call {
            method: Method::POST,
            path: "/api/v1/mutes",
            from: "127.0.0.1",
            token: Some(token),
            body: Some(body),
        };
        let (status, _, _) = call(&rig, post(READER, r#"{"kind":"account","name":"Pain"}"#)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, body) = call(
            &rig,
            post(
                ADMIN,
                r#"{"kind":"character","name":" Tobi ","reason":"spam\n","duration_secs":600}"#,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["mute"]["kind"], "character");
        assert_eq!(body["mute"]["name"], "Tobi");
        assert_eq!(body["mute"]["reason"], "spam");
        assert_eq!(body["mute"]["by"], "owner");
        for bad in [
            r#"{"kind":"account","name":""}"#,
            r#"{"kind":"guild","name":"x"}"#,
            r#"{"kind":"account","name":"x","duration_secs":0}"#,
            r#"{"kind":"account","name":"x","until":5}"#,
        ] {
            let (status, _, _) = call(&rig, post(ADMIN, bad)).await;
            assert!(status.is_client_error(), "{bad}: {status}");
        }
        let (_, _, body) = call(&rig, get_as("/api/v1/mutes", READER)).await;
        assert_eq!(body["mutes"].as_array().unwrap().len(), 1);
        let (_, _, body) = call(&rig, get_as("/api/v1/status", READER)).await;
        assert_eq!(body["mutes"], 1);

        let lift = |token, path| Call {
            method: Method::DELETE,
            path,
            from: "127.0.0.1",
            token: Some(token),
            body: None,
        };
        // An account's mute is not the character's.
        let (status, _, _) = call(&rig, lift(ADMIN, "/api/v1/mutes?kind=account&name=Tobi")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, _) =
            call(&rig, lift(READER, "/api/v1/mutes?kind=character&name=tobi")).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, _) =
            call(&rig, lift(ADMIN, "/api/v1/mutes?kind=character&name=tobi")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(rig.hub.mutes().is_empty());

        let (status, _, body) = call(&rig, get_as("/api/v1/chat", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["lines"], json!([]));
        assert_eq!(body["logging"]["public"], false);
        let (status, _, _) = call(&rig, lift(ADMIN, "/api/v1/characters/Tobi/sessions")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn what_operators_do_is_kept_in_the_audit_trail() {
        let rig = rig("audit");
        let (_, _, body) = call(&rig, get_as("/api/v1/audit", READER)).await;
        assert_eq!(body["audit"], json!([]));
        let (status, _, _) = call(
            &rig,
            Call {
                method: Method::POST,
                path: "/api/v1/bans",
                from: "127.0.0.1",
                token: Some(ADMIN),
                body: Some(r#"{"target": "203.0.113.7", "reason": "flood"}"#),
            },
        )
        .await;
        assert_eq!(status, StatusCode::CREATED);
        // What the rules do themselves, and what players do, is not an
        // operator's.
        rig.hub.ban(
            "203.0.113.8".parse().unwrap(),
            "wrong passwords",
            "auto",
            Some(60),
        );
        rig.hub.emit(Event::Login {
            session: 1,
            ip: "198.51.100.4".parse().unwrap(),
            username: Some("Pain".into()),
            device: None,
        });
        let (status, _, _) = call(
            &rig,
            Call {
                method: Method::DELETE,
                path: "/api/v1/bans?target=203.0.113.7",
                from: "127.0.0.1",
                token: Some(ADMIN),
                body: None,
            },
        )
        .await;
        assert_eq!(status, StatusCode::OK);

        let (status, _, body) = call(&rig, get_as("/api/v1/audit", READER)).await;
        assert_eq!(status, StatusCode::OK);
        let trail = body["audit"].as_array().unwrap();
        assert_eq!(trail.len(), 2, "{trail:?}");
        assert_eq!(trail[0]["by"], "owner");
        assert_eq!(trail[0]["event"]["type"], "banned");
        assert_eq!(trail[0]["event"]["ban"]["reason"], "flood");
        assert_eq!(trail[1]["event"]["type"], "unbanned");
        assert!(trail[1]["unix"].as_u64().unwrap() > 0);
        let (_, _, body) = call(&rig, get_as("/api/v1/audit?limit=1", READER)).await;
        assert_eq!(body["audit"].as_array().unwrap().len(), 1);
        assert_eq!(body["audit"][0]["event"]["type"], "unbanned");
    }

    #[tokio::test]
    async fn a_test_alert_is_sent_by_an_admin_only() {
        let test = |token| Call {
            method: Method::POST,
            path: "/api/v1/alerts/test",
            from: "127.0.0.1",
            token: Some(token),
            body: None,
        };
        let none = rig("noalerts");
        let (status, _, _) = call(&none, test(ADMIN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // An alert whose address file is missing: the answer says so, by the
        // alert's name.
        let rig = rig_with(
            "alerts",
            "[[alert]]\nname = \"staff\"\nurl_file = \"no-such-hook.txt\"\n",
        );
        let (_, _, body) = call(&rig, get_as("/api/v1/status", READER)).await;
        assert_eq!(body["alerts"], 1);
        let (status, _, _) = call(&rig, test(READER)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, body) = call(&rig, test(ADMIN)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["alerts"][0]["name"], "staff");
        assert_eq!(body["alerts"][0]["ok"], false);
        assert!(body["alerts"][0]["error"]
            .as_str()
            .unwrap()
            .contains("address file"));
    }

    #[tokio::test]
    async fn lists_the_names_of_the_opcodes() {
        let rig = rig("opcodenames");
        let (status, _, body) = call(&rig, get_as("/api/v1/opcodes/names", READER)).await;
        assert_eq!(status, StatusCode::OK);
        let names = body["names"].as_array().unwrap();
        let login = names.iter().find(|n| n["opcode"] == 0x6102).unwrap();
        assert_eq!(login["hex"], "0x6102");
        assert_eq!(login["name"], "gateway login");
    }

    #[tokio::test]
    async fn history_is_listed_a_minute_a_sample() {
        let rig = rig("history");
        let (status, _, body) = call(&rig, get_as("/api/v1/history", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["samples"], json!([]));
        // A number out of range is brought into it, not refused.
        let (status, _, body) = call(&rig, get_as("/api/v1/history?minutes=999999", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body["samples"].is_array());
        let (status, _, _) = call(&rig, get_as("/api/v1/history?minutes=x", READER)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, body) = call(&rig, get_as("/api/v1/history?hours=999999", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["every"], "hour");
        assert!(body["samples"].is_array());
    }

    #[tokio::test]
    async fn the_most_troublesome_addresses_are_listed() {
        let rig = rig("top");
        let (status, _, body) = call(&rig, get_as("/api/v1/top", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["addresses"], json!([]));
        // What is counted is tested where there are connections to count
        // (the proxy's end-to-end tests); here, that a number out of range
        // is brought into it and that a token is needed.
        let (status, _, _) = call(&rig, get_as("/api/v1/top?limit=999999", READER)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(&rig, get_as("/api/v1/top?limit=x", READER)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, _) = call(&rig, get_as("/api/v1/top", "nope")).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn metrics_are_served_as_text_to_a_token_only() {
        let rig = rig("metrics");
        rig.hub
            .ban("203.0.113.9".parse().unwrap(), "x", "owner", None);
        rig.hub.set_maintenance(true, "", "owner", false);
        let text = metrics_text(&rig.admin);
        assert!(text.contains("# TYPE openfilter_connections gauge\nopenfilter_connections 0\n"));
        assert!(text.contains("openfilter_bans 1\n"));
        assert!(text.contains("openfilter_maintenance 1\n"));
        assert!(text.contains("openfilter_rejected_total{reason=\"banned\"} 0\n"));
        assert!(text.contains("# TYPE openfilter_logins_total counter\n"));
        // Every line is a comment or `name[{labels}] value`.
        for line in text.lines() {
            let ok = line.starts_with("# ")
                || line.rsplit_once(' ').is_some_and(|(name, value)| {
                    name.starts_with("openfilter_") && value.parse::<u64>().is_ok()
                });
            assert!(ok, "{line}");
        }

        let (status, headers, _) = call(&rig, get_as("/api/v1/metrics", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(headers[CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain"));
        let (status, _, _) = call(
            &rig,
            Call {
                token: None,
                ..get_as("/api/v1/metrics", READER)
            },
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn settings_are_changed_in_the_file_and_put_in_force() {
        let rig = rig("edit");
        let path = rig.dir.join("openfilter.toml");
        let before = std::fs::read_to_string(&path).unwrap();
        let patch = |token, body| Call {
            method: Method::PATCH,
            path: "/api/v1/config",
            from: "127.0.0.1",
            token: Some(token),
            body: Some(body),
        };
        let (_, _, body) = call(&rig, get_as("/api/v1/config", READER)).await;
        assert!(body["editable"]
            .as_array()
            .unwrap()
            .contains(&json!("accounts.max_sessions")));

        let change =
            r#"{"set": {"accounts.max_sessions": 1, "chat.blocked_words": ["cheap gold"]}}"#;
        let (status, _, _) = call(&rig, patch(READER, change)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        let (status, _, body) = call(&rig, patch(ADMIN, change)).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["reloaded"], true);
        assert_eq!(body["restart_needed_for"], json!([]));
        assert_eq!(body["backup"], "openfilter.toml.bak");
        // In force, in the file, and the file before it is kept.
        assert_eq!(rig.hub.accounts_config().max_sessions, 1);
        let after = std::fs::read_to_string(&path).unwrap();
        assert!(after.contains("max_sessions = 1"), "{after}");
        assert!(after.contains("cheap gold"));
        assert!(after.starts_with(before.lines().next().unwrap()));
        assert_eq!(
            std::fs::read_to_string(rig.dir.join("openfilter.toml.bak")).unwrap(),
            before
        );
        let (_, _, body) = call(&rig, get_as("/api/v1/config", READER)).await;
        assert_eq!(body["config"]["accounts"]["max_sessions"], 1);
        // Who did it is in the audit trail.
        let trail = rig.hub.audit(10);
        assert_eq!(trail[0].event["type"], "config_edited");
        assert_eq!(trail[0].by, "owner");
        assert!(trail[0].event["changes"]
            .as_str()
            .unwrap()
            .contains("accounts.max_sessions = 1"));

        // A value the filter would not accept changes nothing, and neither
        // does a setting that is not for the API to change.
        for (bad, says) in [
            (
                r#"{"set": {"accounts.max_sessions": "many"}}"#,
                "max_sessions",
            ),
            (r#"{"set": {"gate.allow": ["not an address"]}}"#, ""),
            (
                r#"{"set": {"admin.allow": ["0.0.0.0/0"]}}"#,
                "cannot be changed from here",
            ),
            (
                r#"{"unset": ["admin.token"]}"#,
                "cannot be changed from here",
            ),
            // The game server holds these rules now.
            (
                r#"{"set": {"game.blocked_skills": [1201]}}"#,
                "cannot be changed from here",
            ),
        ] {
            let (status, _, body) = call(&rig, patch(ADMIN, bad)).await;
            assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY, "{bad}: {body}");
            assert!(
                body["error"].as_str().unwrap().contains(says),
                "{bad}: {body}"
            );
            assert!(!body["error"].as_str().unwrap().contains(".new"), "{body}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), after);
        }
        assert_eq!(rig.hub.accounts_config().max_sessions, 1);
        assert!(!rig.dir.join(".openfilter.toml.new").exists());
        let (status, _, _) = call(&rig, patch(ADMIN, "{}")).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, _, _) = call(&rig, patch(ADMIN, r#"{"sett": {}}"#)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);

        // Taken out again: the default holds.
        let (status, _, _) = call(
            &rig,
            patch(ADMIN, r#"{"unset": ["accounts.max_sessions"]}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(rig.hub.accounts_config().max_sessions, 0);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_edit_leaves_the_file_as_private_as_it_was() {
        use std::os::unix::fs::PermissionsExt;
        let rig = rig("editmode");
        let path = rig.dir.join("openfilter.toml");
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let (status, _, body) = call(
            &rig,
            Call {
                method: Method::PATCH,
                path: "/api/v1/config",
                from: "127.0.0.1",
                token: Some(ADMIN),
                body: Some(r#"{"set": {"accounts.max_per_ip": 3}}"#),
            },
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(mode(&path), 0o600);
        assert_eq!(mode(&rig.dir.join("openfilter.toml.bak")), 0o600);
    }

    #[tokio::test]
    async fn a_reload_applies_the_account_rules() {
        let rig = rig("reloadaccounts");
        let path = rig.dir.join("openfilter.toml");
        let post = || Call {
            method: Method::POST,
            path: "/api/v1/reload",
            from: "127.0.0.1",
            token: Some(ADMIN),
            body: None,
        };
        std::fs::write(
            &path,
            config_text("[accounts]\nmax_sessions = 1\nmax_per_ip = 2"),
        )
        .unwrap();
        let (status, _, body) = call(&rig, post()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["restart_needed_for"], json!([]));
        assert_eq!(rig.hub.accounts_config().max_sessions, 1);
        assert_eq!(rig.hub.accounts_config().max_per_ip, 2);
        let (_, _, body) = call(&rig, get_as("/api/v1/config", READER)).await;
        assert_eq!(body["config"]["accounts"]["max_sessions"], 1);

        // Rules with a mistake change nothing.
        std::fs::write(
            &path,
            config_text("[[accounts.restricted]]\naccounts = [\"gm\"]\nallow = []"),
        )
        .unwrap();
        let (status, _, _) = call(&rig, post()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(rig.hub.accounts_config().max_sessions, 1);
    }

    #[tokio::test]
    async fn a_body_past_the_limit_is_refused() {
        let rig = rig("body");
        let big = format!(
            r#"{{"target":"203.0.113.9","reason":"{}"}}"#,
            "x".repeat(MAX_BODY)
        );
        let (status, _, _) = call(
            &rig,
            Call {
                method: Method::POST,
                path: "/api/v1/bans",
                from: "127.0.0.1",
                token: Some(ADMIN),
                body: Some(&big),
            },
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert!(rig.hub.bans().is_empty());
    }

    #[tokio::test]
    async fn wrong_tokens_lock_the_address_out_for_a_while() {
        let rig = rig("lockout");
        for _ in 0..10 {
            let (status, _, _) = call(&rig, get_as("/api/v1/status", "of_guess")).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        // Now even the right token is not looked at from that address...
        let (status, _, _) = call(&rig, get_as("/api/v1/status", ADMIN)).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
        // ...while another allowed address is not affected.
        let (status, _, _) = call(
            &rig,
            Call {
                from: "198.51.100.9",
                ..get_as("/api/v1/status", ADMIN)
            },
        )
        .await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn a_request_without_a_token_is_not_counted_as_a_guess() {
        let rig = rig("nogess");
        for _ in 0..50 {
            let (status, _, _) = call(
                &rig,
                Call {
                    method: Method::GET,
                    path: "/api/v1/status",
                    from: "127.0.0.1",
                    token: None,
                    body: None,
                },
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, _, _) = call(&rig, get_as("/api/v1/status", ADMIN)).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn every_answer_carries_the_security_headers() {
        let rig = rig("headers");
        for (path, token) in [
            ("/", None),
            ("/api/v1/status", Some(ADMIN)),
            ("/api/v1/status", None),
        ] {
            let (_, headers, _) = call(
                &rig,
                Call {
                    method: Method::GET,
                    path,
                    from: "127.0.0.1",
                    token,
                    body: None,
                },
            )
            .await;
            assert_eq!(headers["x-frame-options"], "DENY", "{path}");
            assert_eq!(headers["x-content-type-options"], "nosniff");
            assert_eq!(headers["referrer-policy"], "no-referrer");
            assert_eq!(headers[CACHE_CONTROL], "no-store");
            let csp = headers["content-security-policy"].to_str().unwrap();
            assert!(csp.contains("default-src 'none'"));
            assert!(csp.contains("frame-ancestors 'none'"));
            assert!(!csp.contains("unsafe-inline"));
        }
    }

    #[tokio::test]
    async fn the_panel_has_no_inline_script_or_style() {
        // The content security policy refuses them, so the page must not
        // need them.
        assert!(!INDEX_HTML.contains("<script>"));
        assert!(!INDEX_HTML.contains("<style"));
        assert!(!INDEX_HTML.contains(" style="));
        assert!(!INDEX_HTML.contains("onclick"));
        assert!(INDEX_HTML.contains("src=\"app.js\""));
        assert!(INDEX_HTML.contains("href=\"app.css\""));
        assert!(
            !APP_JS.contains("innerHTML"),
            "the panel builds nodes, never markup"
        );
    }

    #[tokio::test]
    async fn the_configuration_is_shown_without_the_token_hashes() {
        let rig = rig("config");
        let (status, _, body) = call(&rig, get_as("/api/v1/config", READER)).await;
        assert_eq!(status, StatusCode::OK);
        let text = body.to_string();
        assert!(!text.contains(&token_hash_hex(ADMIN)));
        assert!(!text.contains(&token_hash_hex(READER)));
        assert_eq!(body["config"]["admin"]["token"][0]["name"], "owner");
        assert_eq!(body["config"]["listener"][0]["name"], "game");
    }

    #[tokio::test]
    async fn a_reload_applies_the_file_or_changes_nothing() {
        let rig = rig("reload");
        let path = rig.dir.join("openfilter.toml");
        let post = || Call {
            method: Method::POST,
            path: "/api/v1/reload",
            from: "127.0.0.1",
            token: Some(ADMIN),
            body: None,
        };

        std::fs::write(
            &path,
            config_text("[gate]\nmax_per_ip = 3\n[session]\nmax_payload = 1000"),
        )
        .unwrap();
        let (status, _, body) = call(&rig, post()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["restart_needed_for"], json!([]));
        assert_eq!(rig.hub.policy().max_payload, 1000);
        assert_eq!(rig.hub.gate_config().max_per_ip, 3);

        // A file with a mistake is refused whole.
        std::fs::write(&path, config_text("[session]\nmax_payload = 99999")).unwrap();
        let (status, _, body) = call(&rig, post()).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(body["error"].as_str().unwrap().contains("max_payload"));
        assert_eq!(rig.hub.policy().max_payload, 1000);

        // A changed listener is reported, not applied.
        let moved = config_text("").replace("127.0.0.1:15778", "127.0.0.1:15999");
        std::fs::write(&path, moved).unwrap();
        let (status, _, body) = call(&rig, post()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["restart_needed_for"], json!(["listener"]));
        assert_eq!(rig.hub.policy().max_payload, openfilter_wire::MAX_PAYLOAD);
        let (_, _, shown) = call(&rig, get_as("/api/v1/config", ADMIN)).await;
        assert_eq!(
            shown["config"]["listener"][0]["upstream"],
            "127.0.0.1:15778"
        );
    }

    #[tokio::test]
    async fn lists_events_and_counters() {
        let rig = rig("events");
        rig.hub
            .ban("203.0.113.9".parse().unwrap(), "a", "owner", None);
        rig.hub.unban(&"203.0.113.9".parse().unwrap(), "owner");
        let (_, _, body) = call(&rig, get_as("/api/v1/events", READER)).await;
        let events = body["events"].as_array().unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["type"], "banned");
        assert_eq!(events[1]["type"], "unbanned");
        let first = events[0]["seq"].as_u64().unwrap();
        let (_, _, body) = call(
            &rig,
            get_as(&format!("/api/v1/events?after={first}&limit=5"), READER),
        )
        .await;
        assert_eq!(body["events"].as_array().unwrap().len(), 1);

        let (_, _, body) = call(&rig, get_as("/api/v1/status", READER)).await;
        assert_eq!(body["version"], VERSION);
        assert_eq!(body["stats"]["connections"], 0);
        assert_eq!(body["listeners"][0]["name"], "game");
        assert_eq!(body["answers"]["theme"], false);
        let (_, _, body) = call(&rig, get_as("/api/v1/opcodes", READER)).await;
        assert_eq!(body["opcodes"], json!([]));
        let (_, _, body) = call(&rig, get_as("/api/v1/sessions", READER)).await;
        assert_eq!(body["sessions"], json!([]));
        let (status, _, _) = call(
            &rig,
            Call {
                method: Method::DELETE,
                path: "/api/v1/sessions/42",
                from: "127.0.0.1",
                token: Some(ADMIN),
                body: None,
            },
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[test]
    fn hashes_compare_and_decode() {
        let a = sha256(b"a");
        assert!(same(&a, &sha256(b"a")));
        assert!(!same(&a, &sha256(b"b")));
        assert_eq!(unhex(&token_hash_hex("a")), Some(a));
        assert_eq!(unhex("abc"), None);
        assert_eq!(unhex(&"zz".repeat(32)), None);
        // SHA-256("abc"), FIPS 180-2's own example.
        assert_eq!(
            token_hash_hex("abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[tokio::test]
    async fn plans_are_made_carried_out_and_taken_back() {
        let rig = rig("schedule");
        let now = super::now_unix();
        let as_ = |method: Method, path: &'static str, token: &'static str| Call {
            method,
            path,
            from: "127.0.0.1",
            token: Some(token),
            body: None,
        };
        let maintenance = format!(
            r#"{{"name": "Patch day", "action": {{"kind": "maintenance"}}, "start_unix": {now}, "duration_secs": 3600}}"#
        );
        let mut plan = as_(Method::POST, "/api/v1/schedule", READER);
        plan.body = Some(&maintenance);
        let (status, _, _) = call(&rig, plan).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a reader may look, not plan");

        // A notice goes through the game server, which this filter has no
        // link to.
        let notice = format!(
            r#"{{"name": "Vote", "action": {{"kind": "notice"}}, "start_unix": {now}, "start_text": "Vote for us"}}"#
        );
        let mut plan = as_(Method::POST, "/api/v1/schedule", ADMIN);
        plan.body = Some(&notice);
        let (status, _, body) = call(&rig, plan).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            body["error"].as_str().unwrap().contains("[control]"),
            "{body}"
        );

        let mut plan = as_(Method::POST, "/api/v1/schedule", ADMIN);
        plan.body = Some(&maintenance);
        let (status, _, body) = call(&rig, plan).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        let id = body["entry"]["id"].as_u64().unwrap();
        assert_eq!(id, 1);

        // Its time has come: maintenance is on, under the plan's name.
        rig.admin.scheduler.tick().await;
        let on = rig.hub.maintenance().expect("maintenance is on");
        assert_eq!(on.by, "schedule: Patch day");
        let (_, _, list) = call(&rig, get_as("/api/v1/schedule", READER)).await;
        assert!(
            list["schedule"][0]["running"]["ends_unix"].is_i64(),
            "{list}"
        );
        assert!(rig.dir.join("schedule.json").exists());

        // Stopped early: maintenance is off again, and it is finished.
        let (status, _, _) = call(&rig, as_(Method::POST, "/api/v1/schedule/1/stop", ADMIN)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(rig.hub.maintenance().is_none());
        let (status, _, _) = call(&rig, as_(Method::POST, "/api/v1/schedule/1/stop", ADMIN)).await;
        assert_eq!(status, StatusCode::CONFLICT);
        let (_, _, list) = call(&rig, get_as("/api/v1/schedule", READER)).await;
        assert!(list["schedule"][0]["next_unix"].is_null(), "{list}");

        let (status, _, _) = call(&rig, as_(Method::DELETE, "/api/v1/schedule/1", ADMIN)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(&rig, as_(Method::DELETE, "/api/v1/schedule/1", ADMIN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // Who planned, stopped and removed it is in the audit trail, and so
        // is what the plan itself did.
        let trail: Vec<(String, String)> = rig
            .hub
            .audit(20)
            .iter()
            .map(|a| (a.by.clone(), a.event["type"].as_str().unwrap().to_string()))
            .collect();
        for (by, kind) in [
            ("owner", "schedule_changed"),
            ("schedule: Patch day", "maintenance"),
        ] {
            assert!(
                trail.iter().any(|(b, k)| b == by && k == kind),
                "{by} {kind}: {trail:?}"
            );
        }
    }

    #[tokio::test]
    async fn players_are_remembered_found_and_linked_by_pc() {
        let now = super::now_unix() as u64;
        let mut players = openfilter_core::records::Records::default();
        players.login("Pain", "198.51.100.4", Some("a0b1c2d3e4f5"), now - 600);
        players.character("Pain", "Nagato", now - 590);
        players.login("Mule_A", "203.0.113.9", Some("a0b1c2d3e4f5"), now - 60);
        players.login("Konan", "192.0.2.8", None, now - 30);
        let rig = rig_remembering("records", &players);
        rig.hub.set_records(Some(180));

        // Found offline, by a PC's tag, by a reader.
        let (status, _, found) = call(&rig, get_as("/api/v1/records?q=A0B1", READER)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(found["total"], 3);
        assert_eq!(found["remember_days"], 180);
        let names: Vec<&str> = found["records"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["account"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Mule_A", "Pain"], "the most recently seen first");
        assert_eq!(found["records"][0]["matched"], "device");
        let (_, _, all) = call(&rig, get_as("/api/v1/records?limit=2", READER)).await;
        assert_eq!(all["records"].as_array().unwrap().len(), 2);
        assert_eq!(all["records"][0]["account"], "Konan");

        // The account's page: what is remembered, and who shares its PC.
        let (_, _, page) = call(&rig, get_as("/api/v1/accounts/pain", READER)).await;
        assert_eq!(page["account"], "Pain", "the name as it logged in");
        assert_eq!(page["online"], false);
        assert_eq!(page["record"]["logins"], 1);
        assert_eq!(page["characters"], json!(["Nagato"]));
        assert_eq!(page["alts"][0]["account"], "Mule_A");
        assert_eq!(page["alts"][0]["devices"], json!(["a0b1c2d3e4f5"]));
        assert_eq!(page["alts"].as_array().unwrap().len(), 1);

        // Kept on disk; turned off, forgotten and the file removed.
        let file = rig.dir.join("players.json");
        std::fs::remove_file(&file).unwrap();
        rig.hub.save_records(true);
        assert!(file.exists());
        rig.hub.set_records(None);
        rig.hub.save_records(true);
        assert!(!file.exists());
        let (_, _, none) = call(&rig, get_as("/api/v1/records", READER)).await;
        assert_eq!(none["total"], 0);
        assert!(none["remember_days"].is_null());
    }

    #[tokio::test]
    async fn automations_are_made_set_off_and_taken_back() {
        let rig = rig("automations");
        let as_ = |method: Method, path: &'static str, token: &'static str| Call {
            method,
            path,
            from: "127.0.0.1",
            token: Some(token),
            body: None,
        };
        let guessers = r#"{"name": "Guessers", "when": {"event": "login_failed",
            "count": {"at_least": 2, "within_secs": 60, "per": "address"}},
            "then": [{"kind": "ban_address", "minutes": 10, "reason": "{count} wrong passwords"},
                     {"kind": "alert", "text": "{ip} kept guessing {username}"}]}"#;
        let mut add = as_(Method::POST, "/api/v1/automations", READER);
        add.body = Some(guessers);
        assert_eq!(call(&rig, add).await.0, StatusCode::FORBIDDEN);

        // A notice goes through the game server, which this filter has no
        // link to.
        let notice = r#"{"name": "Hello", "when": {"event": "character_entered"},
            "then": [{"kind": "notice", "text": "Welcome {character}"}]}"#;
        let mut add = as_(Method::POST, "/api/v1/automations", ADMIN);
        add.body = Some(notice);
        let (status, _, body) = call(&rig, add).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            body["error"].as_str().unwrap().contains("[control]"),
            "{body}"
        );
        // So does silk, behind a game event.
        let reward = r#"{"name": "Bounty", "when": {"event": "game", "match": {"kind": "unique_killed"}},
            "then": [{"kind": "alert", "text": "{character} got it"}, {"kind": "silk", "amount": 50}]}"#;
        let mut add = as_(Method::POST, "/api/v1/automations", ADMIN);
        add.body = Some(reward);
        let (status, _, body) = call(&rig, add).await;
        assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
        assert!(
            body["error"]
                .as_str()
                .unwrap()
                .starts_with("silk goes through"),
            "{body}"
        );

        let mut add = as_(Method::POST, "/api/v1/automations", ADMIN);
        add.body = Some(guessers);
        let (status, _, body) = call(&rig, add).await;
        assert_eq!(status, StatusCode::CREATED, "{body}");
        assert_eq!(body["automation"]["id"], 1);

        // Two wrong passwords from one address: it is banned, under the
        // automation's name, and the alert's text is in the event list.
        let ip: IpAddr = "198.51.100.77".parse().unwrap();
        for session in [41, 42] {
            rig.hub.emit(Event::LoginFailed {
                session,
                ip,
                username: Some("Pain".into()),
            });
        }
        for stamped in rig.hub.recent_events(100) {
            rig.admin.automator.handle(&stamped).await;
        }
        let bans = rig.hub.bans();
        assert_eq!(bans.len(), 1);
        assert_eq!(bans[0].by, "automation: Guessers");
        assert_eq!(bans[0].reason, "2 wrong passwords");
        assert!(bans[0].expires_unix.is_some());
        let events = serde_json::to_value(rig.hub.recent_events(100)).unwrap();
        let fired = events
            .as_array()
            .unwrap()
            .iter()
            .find(|e| e["type"] == "automation")
            .expect("the automation's own event");
        assert_eq!(fired["step"], "fired");
        assert_eq!(fired["ip"], "198.51.100.77");
        assert_eq!(fired["did"], json!(["banned 198.51.100.77"]));
        assert_eq!(fired["text"], "198.51.100.77 kept guessing Pain");
        // Handing it every event again sets nothing off: the ban and the
        // automation's event are its own, and the count started again.
        for stamped in rig.hub.recent_events(100) {
            rig.admin.automator.handle(&stamped).await;
        }
        let fired_now = rig.admin.automator.list()[0].fired;
        assert!(fired_now <= 2, "{fired_now}");

        let (_, _, list) = call(&rig, get_as("/api/v1/automations", READER)).await;
        assert_eq!(list["automations"][0]["fired"].as_u64(), Some(fired_now));
        assert_eq!(list["control"], false);
        assert!(rig.dir.join("automations.json").exists());

        // Paused, then removed.
        let paused = guessers.replacen("\"Guessers\",", "\"Guessers\", \"enabled\": false,", 1);
        let mut put = as_(Method::PUT, "/api/v1/automations/1", ADMIN);
        put.body = Some(&paused);
        let (status, _, body) = call(&rig, put).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["automation"]["rule"]["enabled"], false);
        let mut put = as_(Method::PUT, "/api/v1/automations/9", ADMIN);
        put.body = Some(&paused);
        assert_eq!(call(&rig, put).await.0, StatusCode::NOT_FOUND);
        let (status, _, _) = call(&rig, as_(Method::DELETE, "/api/v1/automations/1", ADMIN)).await;
        assert_eq!(status, StatusCode::OK);
        let (status, _, _) = call(&rig, as_(Method::DELETE, "/api/v1/automations/1", ADMIN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        let trail: Vec<(String, String)> = rig
            .hub
            .audit(50)
            .iter()
            .map(|a| (a.by.clone(), a.event["type"].as_str().unwrap().to_string()))
            .collect();
        for (by, kind) in [
            ("owner", "automation_changed"),
            ("automation: Guessers", "banned"),
        ] {
            assert!(
                trail.iter().any(|(b, k)| b == by && k == kind),
                "{by} {kind}: {trail:?}"
            );
        }
    }
}
