//! Discover layers in the operator's archives. Never accept a filename from HTTP.
use super::dungeon;
use super::{decode, DynamicImage};
use super::{Arc, Archive, BTreeMap, Path, Pk3};
use serde_json::{json, Value};
use std::collections::BTreeSet;

pub(super) enum Pack {
    Pk2(Box<Archive>),
    Pk3(Pk3),
}

struct Entry {
    name: String,
    offset: u64,
    size: u64,
    folder: bool,
}

impl Pack {
    pub(super) fn open(path: &Path, zip: bool) -> Option<Self> {
        let path = path.to_str()?;
        if zip {
            Pk3::open(path).ok().map(Self::Pk3)
        } else {
            Archive::open(path).ok().map(Box::new).map(Self::Pk2)
        }
    }

    fn entries(&self, path: &str) -> Vec<Entry> {
        match self {
            Self::Pk2(a) => {
                let Some(dir) = a
                    .find(path)
                    .filter(|e| e.is_dir)
                    .and_then(|e| a.dir_at(e.offset).ok())
                else {
                    return vec![];
                };
                dir.entries
                    .iter()
                    .map(|e| Entry {
                        name: e.name.to_ascii_lowercase(),
                        offset: e.offset,
                        size: e.size,
                        folder: e.is_dir,
                    })
                    .collect()
            }
            Self::Pk3(a) => {
                let Some(dir) = a.find(path).filter(|e| e.is_dir) else {
                    return vec![];
                };
                a.list_dir(dir.id)
                    .into_iter()
                    .map(|e| Entry {
                        name: e.name.to_ascii_lowercase(),
                        offset: e.id,
                        size: e.size,
                        folder: e.is_dir,
                    })
                    .collect()
            }
        }
    }

    pub(super) fn read(&self, offset: u64, size: u64) -> Option<Vec<u8>> {
        match self {
            Self::Pk2(a) => a.read(offset, size).ok(),
            Self::Pk3(a) => a.read(offset).ok(),
        }
    }

    fn file(&self, path: &str) -> Option<Vec<u8>> {
        let (offset, size) = self.locate(path)?;
        if size > 4 << 20 {
            return None;
        }
        self.read(offset, size)
    }

    pub(super) fn locate(&self, path: &str) -> Option<(u64, u64)> {
        Some(match self {
            Self::Pk2(a) => {
                let e = a.find(path).filter(|e| !e.is_dir)?;
                (e.offset, e.size)
            }
            Self::Pk3(a) => {
                let e = a.find(path).filter(|e| !e.is_dir)?;
                (e.id, e.size)
            }
        })
    }

    fn text(&self, path: &str) -> Option<String> {
        let data = self.file(path)?;
        let text = if data.starts_with(&[0xff, 0xfe]) || data.get(1) == Some(&0) {
            String::from_utf16_lossy(
                &data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect::<Vec<_>>(),
            )
        } else {
            String::from_utf8_lossy(&data).into_owned()
        };
        Some(text.trim_start_matches('\u{feff}').to_string())
    }
}

pub(super) struct Tile(Arc<Pack>, u64, u64);
impl Tile {
    pub(super) fn decode(&self) -> Option<DynamicImage> {
        decode(&self.0.read(self.1, self.2)?)
    }
}

type Tiles = BTreeMap<u16, Tile>;

#[derive(Default)]
pub(super) struct Index {
    pub(super) field: Tiles,
    floors: Vec<Floor>,
    dungeons: BTreeMap<u16, dungeon::Dungeon>,
}
struct Floor {
    folder: String,
    prefix: String,
    label: Option<String>,
    tiles: Tiles,
    regions: Vec<u16>,
}

impl Index {
    pub(super) fn tiles(&self, layer: u16) -> Option<&Tiles> {
        if layer == 0 {
            Some(&self.field)
        } else {
            self.floors.get(usize::from(layer - 1)).map(|f| &f.tiles)
        }
    }

    pub(super) fn count(&self) -> usize {
        self.field.len() + self.floors.iter().map(|f| f.tiles.len()).sum::<usize>()
    }

    pub(super) fn layer(&self, local: &Value) -> Option<u16> {
        let region = u16::try_from(local["region"].as_u64()?).ok()?;
        if region < 0x8000 {
            return Some(0);
        }
        let mut candidates = self
            .floors
            .iter()
            .enumerate()
            .filter(|(_, f)| f.regions.contains(&region));
        let (first, _) = candidates.next()?;
        let d = self.dungeons.get(&region);
        if candidates.next().is_none() && d.is_none_or(|d| d.floors.len() <= 1) {
            return Some((first + 1) as u16);
        }
        let key = d?.at([
            local["x"].as_f64()?,
            local["y"].as_f64()?,
            local["z"].as_f64()?,
        ])?;
        let mut matches = self
            .floors
            .iter()
            .enumerate()
            .filter(|(_, f)| f.prefix == key && f.regions.contains(&region));
        let (i, _) = matches.next()?;
        matches.next().is_none().then_some((i + 1) as u16)
    }

    pub(super) fn layers(&self) -> Vec<Value> {
        self.floors
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let needs_geometry = f.regions.iter().any(|r| {
                    !self.dungeons.contains_key(r)
                        && self
                            .floors
                            .iter()
                            .any(|other| other.prefix != f.prefix && other.regions.contains(r))
                });
                json!({
                    "needs_geometry":needs_geometry,"label":f.label,
                    "id":i+1, "folder":f.folder, "floor":f.prefix, "regions":f.regions,
                    "tiles":f.tiles.keys().collect::<Vec<_>>()
                })
            })
            .collect()
    }
}

fn label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b' '))
}

pub(super) fn region(name: &str, size: u64, dungeon: bool) -> Option<u16> {
    if !(1..=4 << 20).contains(&size) {
        return None;
    }
    let (stem, ext) = name.rsplit_once('.')?;
    if !matches!(ext, "ddj" | "png") {
        return None;
    }
    let (east, north) = stem.split_once('x')?;
    let north = north.parse::<u8>().ok()?;
    (dungeon || north < 128).then_some(u16::from_le_bytes([east.parse().ok()?, north]))
}

fn add(tiles: &mut Tiles, pack: &Arc<Pack>, e: &Entry, name: &str, dungeon: bool) {
    let Some(id) = region(name, e.size, dungeon) else {
        return;
    };
    let tile = Tile(pack.clone(), e.offset, e.size);
    // An unreadable override must not mask a working lower layer.
    if !tiles.contains_key(&id) || tile.decode().is_some() {
        tiles.insert(id, tile);
    }
}

// TrueSRO worldmap_info_reader.gd, Dungeonmap section. A single image set
// can serve more than one region, and a region can have several floors.
fn mappings(text: &str) -> BTreeMap<String, BTreeSet<u16>> {
    let mut out = BTreeMap::<String, BTreeSet<u16>>::new();
    for row in text.lines() {
        let cols: Vec<_> = row.split('\t').take(18).collect();
        if cols.len() != 18 || cols[0].parse::<u32>().is_err() {
            continue;
        }
        let Ok(id) = cols[5].trim().parse::<u16>() else {
            continue;
        };
        if id >= 0x8000 && label(cols[17].trim()) {
            out.entry(cols[17].trim().to_ascii_lowercase())
                .or_default()
                .insert(id);
        }
    }
    out
}

// Read short floor captions, ignoring long zone descriptions in the same table.
fn read_labels(text: &str, labels: &mut BTreeMap<String, String>) {
    for row in text.lines() {
        let mut cols = row.split('\t');
        let Some(key) = cols.nth(2).filter(|v| label(v)) else {
            continue;
        };
        let Some(name) = cols
            .nth(6)
            .map(str::trim)
            .filter(|v| !v.is_empty() && *v != "0" && v.len() <= 24)
        else {
            continue;
        };
        labels.insert(key.to_ascii_lowercase(), name.to_owned());
    }
}

pub(super) fn scan(dir: &Path) -> Index {
    let mut files = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.file_name().to_str()?.to_ascii_lowercase(), e.path())))
        .filter(|(n, _)| n.ends_with(".pk2") || n.ends_with(".pk3"))
        .collect::<Vec<_>>();
    files.sort_by_key(|(n, p)| (n.ends_with(".pk3"), n.clone(), p.clone()));
    let mut index = Index::default();
    let mut layers = BTreeMap::<(String, String), Tiles>::new();
    let mut regions = BTreeMap::new();
    let mut packs = Vec::new();
    let mut labels = BTreeMap::new();
    for (name, path) in files {
        let zip = name.ends_with(".pk3");
        let Some(a) = Pack::open(&path, zip).map(Arc::new) else {
            continue;
        };
        packs.push(a.clone());
        let roots: &[&str] = if zip {
            &["", "media/", "media.pk2/"]
        } else {
            &[""]
        };
        for root in roots {
            let text_dir = format!("{root}server_dep/silkroad/textdata/");
            if let Some(names) = a.text(&format!("{text_dir}textzonename.txt")) {
                read_labels(&names, &mut labels);
                for file in names.lines().take(128).map(str::trim) {
                    let lower = file.to_ascii_lowercase();
                    if lower.starts_with("textzonename_")
                        && lower.ends_with(".txt")
                        && lower
                            .bytes()
                            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.'))
                    {
                        if let Some(text) = a.text(&format!("{text_dir}{file}")) {
                            read_labels(&text, &mut labels);
                        }
                    }
                }
            }
            for table in ["worldmap_mapinfo", "dungeonmap"] {
                if let Some(text) =
                    a.text(&format!("{root}server_dep/silkroad/textdata/{table}.txt"))
                {
                    regions.extend(mappings(&text));
                }
            }
            for e in a
                .entries(&format!("{root}minimap"))
                .iter()
                .filter(|e| !e.folder)
            {
                add(&mut index.field, &a, e, &e.name, false);
            }
            let base = format!("{root}minimap_d");
            for folder in a
                .entries(&base)
                .into_iter()
                .filter(|e| e.folder && label(&e.name))
            {
                for e in a
                    .entries(&format!("{base}/{}", folder.name))
                    .iter()
                    .filter(|e| !e.folder)
                {
                    let Some((floor, coords)) = e.name.rsplit_once('_') else {
                        continue;
                    };
                    if !label(floor) || region(coords, e.size, true).is_none() {
                        continue;
                    }
                    let tiles = layers
                        .entry((folder.name.clone(), floor.to_string()))
                        .or_default();
                    add(tiles, &a, e, coords, true);
                }
            }
        }
    }
    let data = |path: &str| {
        packs.iter().rev().find_map(|a| {
            ["data.pk2/", "data/", ""]
                .iter()
                .find_map(|root| a.file(&format!("{root}{path}")))
        })
    };
    if let Some(info) = packs.iter().rev().find_map(|a| {
        ["data.pk2/", "data/", ""]
            .iter()
            .find_map(|root| a.text(&format!("{root}dungeon/dungeoninfo.txt")))
    }) {
        for line in info.lines().take(1024) {
            let mut parts = line.split('\t').map(str::trim);
            if parts.next() != Some("1") {
                continue;
            }
            let Some(id) = parts
                .next()
                .and_then(|v| v.parse::<u16>().ok())
                .filter(|id| *id < 32768)
            else {
                continue;
            };
            let Some(path) = parts
                .next()
                .map(|s| s.trim_matches('"'))
                .filter(|s| s.to_ascii_lowercase().ends_with(".dof"))
            else {
                continue;
            };
            if let Some(d) = data(path).and_then(|v| dungeon::parse(&v)) {
                let region = id | 0x8000;
                for floor in &d.floors {
                    regions.entry(floor.clone()).or_default().insert(region);
                }
                index.dungeons.insert(region, d);
            }
        }
    }
    let usable = |tiles: &Tiles| tiles.values().any(|tile| tile.decode().is_some());
    if !usable(&index.field) {
        index.field.clear();
    }
    for ((folder, prefix), tiles) in layers
        .into_iter()
        .filter(|(_, tiles)| usable(tiles))
        .take(u16::MAX as usize)
    {
        let ids = regions
            .get(&prefix)
            .into_iter()
            .flatten()
            .copied()
            .collect();
        index.floors.push(Floor {
            label: labels.remove(&prefix),
            folder,
            prefix,
            tiles,
            regions: ids,
        });
    }
    index
}
