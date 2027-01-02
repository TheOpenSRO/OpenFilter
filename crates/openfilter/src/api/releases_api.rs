//! The launcher's releases over the API.
use super::*;
use crate::releases::{design, start_window, Refused, Releases, CHUNK};
use axum::body::{to_bytes, Body};
use axum::extract::Path as UrlPath;
use openfilter_core::event::Event;
use openlauncher_format::{Kind, NewsItem};

/// The most bytes of notices, or of a key with its passphrase.
const MAX_TEXT: usize = 256 * 1024;
/// The most bytes of a design, without its pictures.
const MAX_DESIGN: usize = 1024 * 1024;

fn refused(e: &Refused) -> Response {
    error(StatusCode::UNPROCESSABLE_ENTITY, e)
}

/// The releases, for somebody who may change them.
fn of(admin: &Admin, identity: &Identity) -> Result<Arc<Releases>, Response> {
    admin_only(identity)?;
    admin.releases.clone().ok_or_else(|| {
        error(
            StatusCode::CONFLICT,
            "the configuration has no [releases] table",
        )
    })
}

/// Runs what reads or writes files off the request threads.
async fn off<T: Send + 'static>(
    f: impl FnOnce() -> Result<T, Refused> + Send + 'static,
) -> Result<T, Response> {
    match tokio::task::spawn_blocking(f).await {
        Ok(Ok(out)) => Ok(out),
        Ok(Err(e)) => Err(refused(&e)),
        Err(_) => Err(error(
            StatusCode::INTERNAL_SERVER_ERROR,
            "this went wrong; the log says more",
        )),
    }
}

/// A JSON body of up to [`MAX_TEXT`]. What was sent is not repeated in the
/// answer: it may be a key.
async fn json<T: serde::de::DeserializeOwned>(body: Body) -> Result<T, Response> {
    let bytes = to_bytes(body, MAX_TEXT)
        .await
        .map_err(|_| error(StatusCode::PAYLOAD_TOO_LARGE, "this is too long"))?;
    serde_json::from_slice(&bytes).map_err(|e| {
        let text = format!("line {}, column {}: not as expected", e.line(), e.column());
        error(StatusCode::UNPROCESSABLE_ENTITY, &text)
    })
}

fn note(admin: &Admin, identity: &Identity, what: &'static str, detail: String) {
    admin.hub.emit(Event::ReleasesChanged {
        by: identity.name.clone(),
        what,
        detail: detail.chars().take(300).collect(),
    });
}

fn flat(result: Result<Response, Response>) -> Response {
    result.unwrap_or_else(|refused| refused)
}

fn done() -> Response {
    Json(json!({ "ok": true })).into_response()
}

/// What there is, for anybody who may read.
pub(super) async fn view(State(admin): State<Arc<Admin>>) -> Response {
    let Some(r) = admin.releases.clone() else {
        return Json(json!({ "releases": null })).into_response();
    };
    flat(
        off(move || Ok((r.view(), r.key_view()?)))
            .await
            .map(|(view, key)| Json(json!({ "releases": view, "key": key })).into_response()),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Change {
    name: Option<String>,
    next_patch: Option<bool>,
}

pub(super) async fn settings(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let c: Change = json(body).await?;
        off(move || r.settings(c.name.as_deref(), c.next_patch)).await?;
        Ok(done())
    };
    flat(go.await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    group: String,
    path: String,
    kind: Option<Kind>,
}

pub(super) async fn remove(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let t: Target = json(body).await?;
        let removed = off(move || r.remove(&t.group, &t.path)).await?;
        Ok(Json(json!({ "removed": removed })).into_response())
    };
    flat(go.await)
}

pub(super) async fn start(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let t: Target = json(body).await?;
        off(move || r.set_start(&t.group, &t.path)).await?;
        Ok(done())
    };
    flat(go.await)
}

pub(super) async fn kind(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let t: Target = json(body).await?;
        let kind = t.kind.unwrap_or_default();
        off(move || r.set_kind(&t.group, &t.path, kind)).await?;
        Ok(done())
    };
    flat(go.await)
}

pub(super) async fn undo(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        off(move || r.undo()).await?;
        Ok(done())
    };
    flat(go.await)
}

/// Takes in what the operator put into the folder on this machine.
pub(super) async fn incoming(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let (files, work) = off(move || r.take_incoming()).await?;
        tokio::task::spawn_blocking(work);
        Ok((StatusCode::ACCEPTED, Json(json!({ "files": files }))).into_response())
    };
    flat(go.await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Begin {
    group: String,
    path: String,
    size: u64,
    kind: Option<Kind>,
}

pub(super) async fn begin(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let b: Begin = json(body).await?;
        let id = off(move || r.begin(&b.group, &b.path, b.size, b.kind)).await?;
        Ok((
            StatusCode::CREATED,
            Json(json!({ "id": id, "part": CHUNK })),
        )
            .into_response())
    };
    flat(go.await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Offset {
    offset: u64,
}

pub(super) async fn part(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    UrlPath(id): UrlPath<String>,
    Query(at): Query<Offset>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let data = to_bytes(body, CHUNK).await.map_err(|_| {
            error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "the part is too long, or broke off",
            )
        })?;
        let have = off(move || r.part(&id, at.offset, &data)).await?;
        Ok(Json(json!({ "have": have })).into_response())
    };
    flat(go.await)
}

/// The file is complete: cut it up. `ended` tells when that is done.
pub(super) async fn finish(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    UrlPath(id): UrlPath<String>,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let work = off(move || r.finish(&id)).await?;
        tokio::task::spawn_blocking(work);
        Ok((StatusCode::ACCEPTED, Json(json!({ "done": false }))).into_response())
    };
    flat(go.await)
}

pub(super) async fn ended(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    UrlPath(id): UrlPath<String>,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let done = r.ended(&id).map_err(|e| refused(&e))?;
        Ok(Json(json!({ "done": done })).into_response())
    };
    flat(go.await)
}

pub(super) async fn cancel(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    UrlPath(id): UrlPath<String>,
) -> Response {
    let go = async {
        of(&admin, &identity)?.cancel(&id);
        Ok(done())
    };
    flat(go.await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Publish {
    version: Option<String>,
    passphrase: Option<String>,
}

pub(super) async fn publish(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let p: Publish = json(body).await?;
        let version = off(move || r.publish(p.version.as_deref(), p.passphrase.as_deref())).await?;
        note(&admin, &identity, "published", version.clone());
        Ok(Json(json!({ "version": version })).into_response())
    };
    flat(go.await)
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Algorithm {
    #[default]
    P384,
    P256,
    Ed25519,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Generate {
    #[serde(default)]
    algorithm: Algorithm,
    passphrase: String,
}

impl Generate {
    fn download(self) -> Result<Response, Refused> {
        use pgp::composed::{ArmorOptions, KeyType, SecretKeyParamsBuilder};
        use pgp::crypto::ecc_curve::ECCCurve;
        use pgp::types::KeyDetails;
        if self.passphrase.trim().is_empty() || self.passphrase.len() > 1024 {
            return Err("Choose a passphrase of up to 1024 bytes.".into());
        }
        let kind = match self.algorithm {
            Algorithm::P384 => KeyType::ECDSA(ECCCurve::P384),
            Algorithm::P256 => KeyType::ECDSA(ECCCurve::P256),
            Algorithm::Ed25519 => KeyType::Ed25519Legacy,
        };
        let failed = "Could not generate a signing key.";
        let key = SecretKeyParamsBuilder::default()
            .key_type(kind)
            .can_sign(true)
            .can_certify(true)
            .primary_user_id("OpenFilter release signing".into())
            .passphrase(Some(self.passphrase))
            .build()
            .map_err(|_| failed)?
            .generate(&mut rand::rng())
            .map_err(|_| failed)?;
        let private = key
            .to_armored_string(ArmorOptions::default())
            .map_err(|_| failed)?;
        let fingerprint = key.primary_key.fingerprint().to_string().to_uppercase();
        Ok(Json(json!({"private": private, "fingerprint": fingerprint})).into_response())
    }
}

// This creates a fresh, passphrase-protected download. It has no access to
// key.json. Installing or replacing a key still requires the separate PUT.
pub(super) async fn generate_key(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    static LIMIT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let go = async {
        of(&admin, &identity)?;
        let input: Generate = json(body).await?;
        let permit = LIMIT.try_acquire().map_err(|_| {
            error(
                StatusCode::TOO_MANY_REQUESTS,
                "Another key is being generated. Try again shortly.",
            )
        })?;
        off(move || {
            let _permit = permit;
            input.download()
        })
        .await
    };
    flat(go.await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewKey {
    private: String,
    #[serde(default)]
    passphrase: String,
    #[serde(default)]
    remember: bool,
}

pub(super) async fn set_key(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let k: NewKey = json(body).await?;
        let key = off(move || {
            r.set_key(&k.private, &k.passphrase, k.remember)?;
            r.key_view()
        })
        .await?;
        note(
            &admin,
            &identity,
            "key",
            key.fingerprint.clone().unwrap_or_default(),
        );
        Ok(Json(json!({ "key": key })).into_response())
    };
    flat(go.await)
}

pub(super) async fn forget_key(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        off(move || r.forget_key()).await?;
        note(&admin, &identity, "key_removed", String::new());
        Ok(done())
    };
    flat(go.await)
}

pub(super) async fn notices(State(admin): State<Arc<Admin>>) -> Response {
    let (items, at) = admin
        .releases
        .as_ref()
        .map(|r| r.notices())
        .unwrap_or_default();
    Json(json!({ "notices": items, "published": at })).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Notices {
    notices: Vec<NewsItem>,
    passphrase: Option<String>,
}

pub(super) async fn set_notices(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let n: Notices = json(body).await?;
        let first = n
            .notices
            .first()
            .map(|i| i.title.clone())
            .unwrap_or_default();
        off(move || r.set_notices(n.notices, n.passphrase.as_deref())).await?;
        note(&admin, &identity, "notices", first);
        Ok(done())
    };
    flat(go.await)
}

/// A file as the body of a request.
async fn file(body: Body, most: usize) -> Result<Bytes, Response> {
    to_bytes(body, most).await.map_err(|_| {
        error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "the file is too large, or the connection broke off",
        )
    })
}

/// The folder of `[assets]`, where the operator's client may be.
fn client_folder(admin: &Admin) -> Option<std::path::PathBuf> {
    let running = admin.running.lock().unwrap_or_else(|e| e.into_inner());
    running.assets.as_ref().map(|a| a.dir.clone())
}

pub(super) async fn design(State(admin): State<Arc<Admin>>) -> Response {
    let Some(r) = admin.releases.clone() else {
        return Json(json!({ "design": null })).into_response();
    };
    let folder = client_folder(&admin);
    flat(
        off(move || Ok((r.design(folder.as_deref())?, r.start_window())))
            .await
            .map(|(look, start)| {
                Json(json!({ "look": look, "start_window": start })).into_response()
            }),
    )
}

pub(super) async fn set_design(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let bytes = file(body, MAX_DESIGN).await?;
        off(move || {
            let design =
                openlauncher_format::design::Design::parse(&bytes).map_err(|e| e.to_string())?;
            r.set_design(design)
        })
        .await?;
        Ok(done())
    };
    flat(go.await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TakeLook {
    from: design::From,
    home: Option<String>,
    guide: Option<String>,
    movie: Option<String>,
}

pub(super) async fn take_look(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let t: TakeLook = json(body).await?;
        let folder = client_folder(&admin);
        let mut links = openlauncher_format::classic::Links::default();
        for (link, given) in [
            (&mut links.home, t.home),
            (&mut links.guide, t.guide),
            (&mut links.movie, t.movie),
        ] {
            if let Some(given) = given {
                *link = given;
            }
        }
        off(move || r.take_look(t.from, folder.as_deref(), &links)).await?;
        Ok(done())
    };
    flat(go.await)
}

pub(super) async fn add_asset(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let bytes = file(body, CHUNK).await?;
        let asset = off(move || r.add_asset(&bytes)).await?;
        Ok((StatusCode::CREATED, Json(asset)).into_response())
    };
    flat(go.await)
}

/// A picture or font. The panel's own policy keeps a browser from doing
/// anything else with it.
pub(super) async fn asset(
    State(admin): State<Arc<Admin>>,
    UrlPath(hash): UrlPath<String>,
) -> Response {
    let Some(r) = admin.releases.clone() else {
        return error(StatusCode::NOT_FOUND, "no such file");
    };
    match off(move || r.asset(&hash)).await {
        Ok(bytes) => ([(CONTENT_TYPE, "application/octet-stream")], bytes).into_response(),
        Err(_) => error(StatusCode::NOT_FOUND, "no such file"),
    }
}

/// The icon launchers get.
pub(super) async fn icon(State(admin): State<Arc<Admin>>) -> Response {
    let Some(r) = admin.releases.clone() else {
        return error(StatusCode::NOT_FOUND, "no such file");
    };
    flat(
        off(move || Ok(r.icon()))
            .await
            .map(|bytes| ([(CONTENT_TYPE, "image/png")], bytes).into_response()),
    )
}

pub(super) async fn set_icon(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let bytes = file(body, CHUNK).await?;
        off(move || r.set_icon(&bytes)).await?;
        Ok(done())
    };
    flat(go.await)
}

pub(super) async fn set_start_window(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let w: start_window::StartWindow = json(body).await?;
        off(move || r.set_start_window(w)).await?;
        Ok(done())
    };
    flat(go.await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetLauncher {
    addresses: Option<Vec<String>>,
    authorities: Option<String>,
    certificate: Option<String>,
    #[serde(default)]
    key: String,
}

pub(super) async fn set_launcher(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let l: SetLauncher = json(body).await?;
        off(move || {
            r.set_launcher(
                l.addresses,
                l.authorities,
                l.certificate.map(|c| (c, l.key)),
            )
        })
        .await?;
        Ok(done())
    };
    flat(go.await)
}

pub(super) async fn fetch_programs(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let version = off(move || r.fetch_programs()).await?;
        note(&admin, &identity, "program", format!("v{version}"));
        Ok(Json(json!({ "version": version })).into_response())
    };
    flat(go.await)
}

pub(super) async fn set_program(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    UrlPath(system): UrlPath<String>,
    body: Body,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let bytes = file(body, design::MAX_PROGRAM).await?;
        let what = system.clone();
        off(move || r.add_program(&system, &bytes)).await?;
        note(&admin, &identity, "program", what);
        Ok(done())
    };
    flat(go.await)
}

pub(super) async fn build(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let built = off(move || r.build()).await?;
        note(&admin, &identity, "built", built.join(", "));
        Ok(Json(json!({ "built": built })).into_response())
    };
    flat(go.await)
}

/// A launcher that was built. Operators only: it may carry the certificate
/// launchers show.
pub(super) async fn built(
    State(admin): State<Arc<Admin>>,
    Extension(identity): Extension<Identity>,
    UrlPath(system): UrlPath<String>,
) -> Response {
    let go = async {
        let r = of(&admin, &identity)?;
        let (_, data) = off(move || r.built(&system)).await?;
        Ok(([(CONTENT_TYPE, "application/octet-stream")], data).into_response())
    };
    flat(go.await)
}
