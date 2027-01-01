//! The launcher's releases over the API.
use super::*;
use crate::releases::{Refused, Releases, CHUNK};
use axum::body::{to_bytes, Body};
use axum::extract::Path as UrlPath;
use openfilter_core::event::Event;
use openlauncher_format::{Kind, NewsItem};

/// The most bytes of notices, or of a key with its passphrase.
const MAX_TEXT: usize = 256 * 1024;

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
