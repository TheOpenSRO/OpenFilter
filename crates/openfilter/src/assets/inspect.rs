//! Private character assets. Match the client's mixed-mode precedence
//! (TrueSRO asset_archives.gd). Paths come from local tables, never the URL.
use super::{catalog::Pack, wardrobe::Catalog};
use base64::Engine;
use std::path::Path;

pub(super) struct Library {
    layers: Vec<(String, Pack)>,
    pub(super) catalog: Catalog,
}

pub(super) fn base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

impl Library {
    pub(super) fn open(dir: &Path) -> Option<Self> {
        let mut files = std::fs::read_dir(dir)
            .ok()?
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter_map(|e| {
                let p = e.path();
                let name = p.file_stem()?.to_str()?.to_ascii_lowercase();
                let ext = p.extension()?.to_str()?.to_ascii_lowercase();
                let rank = match ext.as_str() {
                    "pk2" => 0,
                    "zip" => 1,
                    "pk3" => 2,
                    _ => return None,
                };
                let base = matches!(
                    name.as_str(),
                    "media" | "data" | "map" | "music" | "particles"
                );
                if base && name != "media" && name != "data" && name != "particles" {
                    return None;
                }
                Some((!base, name, rank, p))
            })
            .collect::<Vec<_>>();
        files.sort();
        let layers = files
            .into_iter()
            .rev()
            .filter_map(|(overlay, name, rank, path)| {
                Some((
                    if overlay { String::new() } else { name },
                    Pack::open(&path, rank > 0)?,
                ))
            })
            .collect::<Vec<_>>();
        if !layers.iter().any(|(v, _)| v == "media") {
            return None;
        }
        let mut lib = Self {
            layers,
            catalog: Catalog::default(),
        };
        lib.catalog = Catalog::load(&lib)?;
        Some(lib)
    }

    pub(super) fn has(&self, volume: &str, path: &str) -> bool {
        self.locate(volume, path).is_some()
    }

    pub(super) fn read(&self, volume: &str, path: &str) -> Option<Vec<u8>> {
        let (pack, (offset, size)) = self.locate(volume, path)?;
        pack.read(offset, size)
    }

    fn locate(&self, volume: &str, path: &str) -> Option<(&Pack, (u64, u64))> {
        let path = path.replace('\\', "/");
        if path.len() > 512
            || path.contains([':', '\0'])
            || path.split('/').any(|p| p == ".." || p == ".")
        {
            return None;
        }
        let path = path.trim_start_matches('/');
        self.layers
            .iter()
            .filter(|(v, _)| v.is_empty() || v.eq_ignore_ascii_case(volume))
            .find_map(|(_, pack)| Some((pack, pack.locate(path)?)))
            .filter(|(_, (_, size))| *size <= 64 << 20)
    }

    pub(super) fn text(&self, volume: &str, path: &str) -> Option<String> {
        let bytes = self.read(volume, path)?;
        if bytes.starts_with(&[0xff, 0xfe]) || bytes.get(1) == Some(&0) {
            let raw = bytes.strip_prefix(&[0xff, 0xfe]).unwrap_or(&bytes);
            Some(
                char::decode_utf16(
                    raw.as_chunks::<2>()
                        .0
                        .iter()
                        .copied()
                        .map(u16::from_le_bytes),
                )
                .map(|v| v.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
            )
        } else {
            Some(
                String::from_utf8_lossy(&bytes)
                    .trim_start_matches('\u{feff}')
                    .to_owned(),
            )
        }
    }
}

use super::{decode, model, png, Assets};
use axum::body::Bytes;
use serde_json::{json, Value};

impl Assets {
    pub(crate) fn can_inspect(&self) -> bool {
        self.library.get().is_some()
    }

    pub(crate) fn lookup(&self, items: &[u32], skills: &[u32]) -> Option<Bytes> {
        let lib = self.library.get()?;
        let info = |kind, ids: &[u32]| -> Value {
            Value::Object(
                ids.iter()
                    .filter_map(|&id| Some((id.to_string(), lib.catalog.info(kind, id)?)))
                    .collect(),
            )
        };
        let result = json!({"items":info("item",items),"skills":info("skill",skills)});
        serde_json::to_vec(&result).ok().map(Bytes::from)
    }

    pub(crate) fn icon(&self, kind: &str, id: u32) -> Option<Bytes> {
        let lib = self.library.get()?;
        match kind {
            "item" | "skill" => lib.catalog.icon(lib, kind, id),
            "slot" => {
                // Client hud_panels.gd, equipment and avatar backgrounds.
                let name = [
                    "helm",
                    "mail",
                    "shoulderguard",
                    "gauntlet",
                    "pants",
                    "boots",
                    "weapon",
                    "shield",
                    "specialdress",
                    "earring",
                    "necklace",
                    "l_ring",
                    "r_ring",
                    "helm",
                    "cloth",
                    "pandernt",
                    "plag",
                    "extraneous01",
                ];
                let name = name.get(id as usize)?;
                let path = format!("interface/equipment/equip_slot_{name}.ddj");
                png(decode(&lib.read("Media", &path)?)?)
            }
            _ => None,
        }
    }

    pub(crate) fn model(&self, character: &Value, items: &Value) -> Option<Bytes> {
        let lib = self.library.get()?;
        let model = model::build(lib, character, items)?;
        serde_json::to_vec(&model).ok().map(Bytes::from)
    }
}
