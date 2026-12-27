//! Operator-only presentation of the local archives. Inputs identify records,
//! never files. Keep disk reads, parsing and serialization off the proxy runtime.
use super::*;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Lookup {
    items: Vec<u32>,
    skills: Vec<u32>,
}

fn unavailable() -> Response {
    error(StatusCode::NOT_FOUND, "Preview unavailable")
}

async fn render(
    admin: &Admin,
    source: Arc<Assets>,
    content_type: &'static str,
    f: impl FnOnce(&Assets) -> Option<Bytes> + Send + 'static,
) -> Response {
    let Ok(permit) = admin.render_slots.clone().acquire_owned().await else {
        return unavailable();
    };
    match tokio::task::spawn_blocking(move || {
        let _permit = permit;
        f(&source)
    })
    .await
    {
        Ok(Some(bytes)) => ([(CONTENT_TYPE, content_type)], bytes).into_response(),
        _ => unavailable(),
    }
}

pub(super) async fn lookup(State(admin): State<Arc<Admin>>, Json(ids): Json<Lookup>) -> Response {
    if ids.items.len() + ids.skills.len() > 256 {
        return error(StatusCode::BAD_REQUEST, "Too many records");
    }
    render(&admin, assets(&admin), "application/json", move |a| {
        a.lookup(&ids.items, &ids.skills)
    })
    .await
}

pub(super) async fn icon(
    State(admin): State<Arc<Admin>>,
    Path((kind, id)): Path<(String, u32)>,
) -> Response {
    render(&admin, assets(&admin), "image/png", move |a| {
        a.icon(&kind, id)
    })
    .await
}

// Read both snapshots with the configured control grants. Never accept gear
// from the browser or combine two characters across a rename.
pub(super) async fn model(State(admin): State<Arc<Admin>>, Path(name): Path<String>) -> Response {
    let path = format!("characters/{name}");
    if name.contains(['/', '\\'])
        || matches!(name.as_str(), "." | "..")
        || control::route("GET", &path).is_none()
    {
        return error(StatusCode::BAD_REQUEST, "Invalid character name");
    }
    let source = assets(&admin);
    let Some(client) = admin.control.as_ref().filter(|_| source.can_inspect()) else {
        return unavailable();
    };
    let read = |route: String| async move {
        let response = client
            .call("GET", &control::wire_path(&route), None)
            .await
            .ok()?;
        if response.status != 200 {
            return None;
        }
        serde_json::from_slice::<Value>(&response.body).ok()
    };
    let Some(ch) = read(path.clone()).await.filter(|ch| {
        ch["ref_obj_id"].as_u64().is_some_and(|v| v > 0)
            && ch["scale"].is_u64()
            && ch["id"].is_u64()
    }) else {
        return unavailable();
    };
    let Some(items) = read(format!("{path}/items"))
        .await
        .filter(|it| it["id"] == ch["id"] && it["name"] == ch["name"])
    else {
        return unavailable();
    };
    render(&admin, source, "application/json", move |a| {
        a.model(&ch, &items)
    })
    .await
}
