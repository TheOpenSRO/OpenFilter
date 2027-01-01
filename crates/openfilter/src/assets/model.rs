//! Read-only inventory character preview. Only baked, visible mesh parts
//! and their textures leave the library. Missing assets disable the preview.

use super::{
    decode,
    inspect::{base64, Library},
    png, wardrobe,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use truesro_native::core::bms;

mod efp;
mod glow;
mod look;
mod particles;
mod pose;
mod resource;

use look::Look;
use pose::{Rig, Transform};
use resource::Resource;

#[derive(Default)]
struct Scene {
    parts: Vec<Value>,
    holders: std::collections::BTreeMap<(String, bool), Vec<[f32; 16]>>,
    textures: Vec<String>,
    paths: HashMap<String, usize>,
    vertices: usize,
    indices: usize,
    encoded: usize,
}

impl Scene {
    fn texture(&mut self, lib: &Library, path: &str) -> Option<usize> {
        self.volume_texture(lib, "Data", path)
    }

    fn volume_texture(&mut self, lib: &Library, volume: &str, path: &str) -> Option<usize> {
        let key = format!("{volume}/{}", path.to_ascii_lowercase());
        if let Some(&idx) = self.paths.get(&key) {
            return Some(idx);
        }
        let idx = self.textures.len();
        if idx >= 48 {
            return None;
        }
        let data = lib.read(volume, path)?;
        let image = png(decode(&data)?)?;
        if self.encoded + image.len() > 12 << 20 {
            return None;
        }
        self.encoded += image.len();
        self.textures.push(base64(&image));
        self.paths.insert(key, idx);
        Some(idx)
    }

    fn add(
        &mut self,
        lib: &Library,
        resource: &Resource,
        rig: &Rig,
        height: f32,
        hide: &HashSet<u32>,
        effects: Option<&glow::Effects>,
    ) -> Option<()> {
        let layers = resource::layers(lib, resource)?;
        let own;
        let (bones, socket) = if !resource.socket.is_empty() {
            own = Rig::load(lib, resource, 255, false)?;
            (&own, rig.socket(&resource.socket)?)
        } else {
            (rig, Transform::ID)
        };
        for (index, path) in resource.meshes.iter().enumerate() {
            if resource
                .pieces
                .iter()
                .any(|(key, mesh)| *mesh as usize == index && hide.contains(key))
            {
                continue;
            }
            let data = lib.read("Data", path)?;
            if data.len() > 4 << 20 || self.parts.len() >= 96 {
                return None;
            }
            let mut mesh = bms::parse(&data).ok()?;
            self.vertices += mesh.positions.len();
            self.indices += mesh.indices.len();
            if self.vertices > 100_000
                || self.indices > 450_000
                || mesh.indices.is_empty()
                || mesh
                    .indices
                    .iter()
                    .any(|&i| i as usize >= mesh.positions.len())
                || !mesh.uvs.iter().flatten().all(|x| x.is_finite())
            {
                return None;
            }
            let fallback = if layers.len() == resource.meshes.len() {
                index
            } else {
                0
            };
            let layer = layers
                .iter()
                .find(|l| l.name == mesh.material_name)
                .or_else(|| layers.get(fallback))?;
            let texture = self.texture(lib, &layer.texture)?;
            bones.bake(&mut mesh, socket, height)?;
            self.parts.push(json!({
                "positions": mesh.positions.as_flattened(),
                "normals":mesh.normals.as_flattened(),
                "uvs":mesh.uvs.as_flattened(),
                "indices":mesh.indices,
                "texture": texture,
                "alpha":layer.cutoff>0,
                "alpha_test":layer.cutoff,
                "blend":layer.blend,
            }));
        }
        if let Some(effects) = effects {
            for row in &effects.particles {
                if let Some(at) = bones.holder(socket, &row.bone, height, row.scale) {
                    self.holders
                        .entry((row.path.clone(), row.seal))
                        .or_default()
                        .push(at);
                }
            }
        }
        Some(())
    }
}

pub(super) fn build(lib: &Library, character: &Value, items: &Value) -> Option<Value> {
    let id = character["ref_obj_id"].as_u64()?.try_into().ok()?;
    let path = lib.catalog.body(id)?;
    let woman = path.contains("woman");
    let scale = character["scale"]
        .as_u64()
        .unwrap_or(0x22)
        .try_into()
        .ok()?;
    let look = Look::resolve(lib, items, woman, path.contains("europe"))?;
    let body = Resource::load(lib, path, Some(look.group))?;
    let rig = Rig::load(lib, &body, scale, woman)?;
    let mut hide = HashSet::new();
    if look.hide_hair {
        hide.insert(0);
    }
    let mut worn = Vec::new();
    for path in look.paths {
        let piece = Resource::load(lib, &path, None).or_else(|| {
            let plain = path
                .strip_suffix("_r.bsr")
                .or_else(|| path.strip_suffix("_f.bsr"))?;
            Resource::load(lib, &format!("{plain}.bsr"), None)
        })?;
        hide.extend(piece.pieces.iter().map(|p| p.0));
        worn.push((piece, look.effects.get(&path)));
    }
    let mut scene = Scene::default();
    let height = pose::height(scale);
    scene.add(lib, &body, &rig, height, &hide, None)?;
    hide.clear();
    for (piece, effect) in worn {
        let first = scene.parts.len();
        scene.add(lib, &piece, &rig, height, &hide, effect)?;
        if let Some(effect) = effect.and_then(|e| e.glow.as_ref()) {
            effect.apply(lib, &mut scene, first);
        }
    }
    if scene.parts.is_empty() {
        return None;
    }
    let mut result = json!({});
    particles::bake(lib, &mut scene, &mut result);
    result["parts"] = Value::Array(scene.parts);
    result["textures"] = Value::Array(scene.textures.into_iter().map(Value::String).collect());
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn operator_model() {
        let Ok(root) = std::env::var("OPENFILTER_TEST_ASSETS") else {
            return;
        };
        let lib = Library::open(std::path::Path::new(&root)).unwrap();
        // Optional semicolon-separated cases: body ID followed by worn IDs.
        // With only a directory, smoke-test the first available body.
        let samples = std::env::var("OPENFILTER_TEST_LOOKS").unwrap_or_else(|_| {
            (1..=100_000)
                .find(|&id| lib.catalog.body(id).is_some())
                .expect("catalogued body")
                .to_string()
        });
        for case in samples.split(';') {
            let mut row = case.split_whitespace().map(|x| x.parse::<u32>().unwrap());
            let id = row.next().unwrap();
            let character = json!({"ref_obj_id":id,"scale":34});
            let gear: Vec<_> = row
                .map(|id| json!({"ref_id":id,"plus":5,"adv_plus":2}))
                .collect();
            let items = json!({"equipment":gear});

            let value = build(&lib, &character, &items).expect("complete preview");
            let parts = value["parts"].as_array().unwrap();
            let textures = value["textures"].as_array().unwrap();
            let mut bounds = [[f64::MAX; 3], [f64::MIN; 3]];
            for part in parts {
                let points = part["positions"].as_array().unwrap();
                for point in points.as_chunks::<3>().0 {
                    for (i, x) in point.iter().enumerate() {
                        bounds[0][i] = bounds[0][i].min(x.as_f64().unwrap());
                        bounds[1][i] = bounds[1][i].max(x.as_f64().unwrap());
                    }
                }
                assert_eq!(points.len(), part["normals"].as_array().unwrap().len());
                assert_eq!(points.len() * 2, part["uvs"].as_array().unwrap().len() * 3);
                assert!(part["texture"].as_u64().unwrap() < textures.len() as u64);
            }
            assert!(
                bounds[1][1] > 12. && bounds[1][1] < 35.,
                "invalid height in {case}"
            );
        }
    }
}
