//! Read-only operator map. Only numeric region keys leave the index.
//! See OpenSRO docs/protocol/minimap.md and server/internal/worldmap/local.go.
use std::collections::{BTreeMap, VecDeque};
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use image::{DynamicImage, ImageFormat, RgbaImage};
use opensro_native::core::{ddj, pk2::Archive, pk3::Pk3};

use crate::config::AssetsSection;

type Index = BTreeMap<u16, Tile>;
type Cache = VecDeque<((u8, u16), Bytes)>;

enum Tile {
    Pk2(Arc<Archive>, u64, u64),
    Pk3(Arc<Pk3>, u64),
}

impl Tile {
    fn decode(&self) -> Option<DynamicImage> {
        let data = match self {
            Self::Pk2(a, offset, size) => a.read(*offset, *size).ok()?,
            Self::Pk3(a, id) => a.read(*id).ok()?,
        };
        decode(&data)
    }
}

fn decode(data: &[u8]) -> Option<DynamicImage> {
    let (bytes, format) = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        (data, ImageFormat::Png)
    } else {
        let dds = data.get(20..)?;
        if dds.get(..4)? != b"DDS " {
            return None;
        }
        // The image crate handles DXT-compressed tiles only. Some field
        // regions use uncompressed colour masks (OpenSRO DDJ_FORMAT.md).
        if dds.get(84..88)? == [0; 4] {
            return masked(dds);
        }
        (dds, ImageFormat::Dds)
    };
    let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(1024);
    limits.max_image_height = Some(1024);
    limits.max_alloc = Some(16 << 20);
    reader.limits(limits);
    reader.decode().ok()
}

fn masked(dds: &[u8]) -> Option<DynamicImage> {
    let pixels = dds.get(128..)?;
    let word = |offset: usize| u32::from_le_bytes(dds[offset..offset + 4].try_into().unwrap());
    let (width, height) = (word(16), word(12));
    if word(4) != 124
        || word(76) != 32
        || word(80) & 0x40 == 0
        || !(1..=1024).contains(&width)
        || !(1..=1024).contains(&height)
    {
        return None;
    }
    let masks = ddj::Masks {
        r: word(92).into(),
        g: word(96).into(),
        b: word(100).into(),
        a: word(104).into(),
    };
    let rgba =
        ddj::decode_masked(pixels, width.into(), height.into(), word(88).into(), &masks).ok()?;
    RgbaImage::from_raw(width, height, rgba).map(DynamicImage::ImageRgba8)
}

// Region low byte is east, high byte north. Bit 15 denotes a dungeon
// with separate floors and artwork, outside this continuous field map.
fn region(name: &str, size: u64) -> Option<u16> {
    if !(1..=4 << 20).contains(&size) {
        return None;
    }
    let (stem, ext) = name.rsplit_once('.')?;
    if !matches!(ext, "ddj" | "png") {
        return None;
    }
    let (east, north) = stem.split_once('x')?;
    let north = north.parse::<u8>().ok()?;
    (north < 128).then_some(u16::from_le_bytes([east.parse().ok()?, north]))
}

// An unreadable override must not mask a working lower layer.
fn insert(index: &mut Index, id: u16, tile: Tile) {
    if !index.contains_key(&id) || tile.decode().is_some() {
        index.insert(id, tile);
    }
}

fn scan(dir: &Path) -> Index {
    let mut files = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| Some((e.file_name().to_str()?.to_ascii_lowercase(), e.path())))
        .filter(|(n, _)| n.ends_with(".pk2") || n.ends_with(".pk3"))
        .collect::<Vec<_>>();
    files.sort_by_key(|(n, p)| (n.ends_with(".pk3"), n.clone(), p.clone()));
    let mut index = Index::new();
    for (name, path) in files {
        let Some(path) = path.to_str() else { continue };
        if name.ends_with(".pk2") {
            let Ok(a) = Archive::open(path) else { continue };
            let a = Arc::new(a);
            let Some(root) = a.find("minimap").filter(|e| e.is_dir) else {
                continue;
            };
            let Ok(dir) = a.dir_at(root.offset) else {
                continue;
            };
            for e in dir.entries.iter().filter(|e| !e.is_dir) {
                if let Some(id) = region(&e.name.to_ascii_lowercase(), e.size) {
                    insert(&mut index, id, Tile::Pk2(a.clone(), e.offset, e.size));
                }
            }
        } else {
            let Ok(a) = Pk3::open(path) else { continue };
            let a = Arc::new(a);
            for prefix in ["minimap", "media/minimap", "media.pk2/minimap"] {
                let Some(root) = a.find(prefix).filter(|e| e.is_dir) else {
                    continue;
                };
                for e in a.list_dir(root.id).into_iter().filter(|e| !e.is_dir) {
                    if let Some(id) = region(&e.name.to_ascii_lowercase(), e.size) {
                        insert(&mut index, id, Tile::Pk3(a.clone(), e.id));
                    }
                }
            }
        }
    }
    // A directory of corrupt or unsupported textures cannot enable the page.
    if !index.values().any(|tile| tile.decode().is_some()) {
        index.clear();
    }
    index
}

fn png(img: DynamicImage) -> Option<Bytes> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner().into())
}

/// One generation of local assets. Reload replaces it, including the cache.
pub(crate) struct Assets {
    generation: String,
    index: OnceLock<Index>,
    cache: Mutex<Cache>,
}

impl Assets {
    pub(crate) fn load(config: &Path, section: Option<&AssetsSection>) -> Arc<Self> {
        let assets = Arc::new(Self {
            generation: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
                .to_string(),
            index: OnceLock::new(),
            cache: Mutex::default(),
        });
        if let Some(s) = section.filter(|s| !s.dir.as_os_str().is_empty()) {
            let dir = config.parent().unwrap_or(Path::new(".")).join(&s.dir);
            let dest = assets.clone();
            tokio::task::spawn_blocking(move || {
                let index = scan(&dir);
                tracing::info!(regions = index.len(), "indexed operator map");
                let _ = dest.index.set(index);
            });
        } else {
            let _ = assets.index.set(Index::new());
        }
        assets
    }

    pub(crate) fn status(&self) -> serde_json::Value {
        serde_json::json!({"generation": self.generation, "regions":self.index.get().map(Index::len)})
    }

    pub(crate) fn regions(&self) -> Vec<u16> {
        self.index
            .get()
            .map(|i| i.keys().copied().collect())
            .unwrap_or_default()
    }

    // At low zoom a single 256px image covers eight by eight regions.
    // This keeps a full-world view from issuing thousands of requests.
    pub(crate) fn render(&self, span: u8, id: u16) -> Option<Bytes> {
        let index = self.index.get()?;
        let [east, north] = id.to_le_bytes();
        if north >= 128 || !matches!(span, 1 | 8) || east % span != 0 || north % span != 0 {
            return None;
        }
        if let Some((_, hit)) = self
            .cache
            .lock()
            .ok()?
            .iter()
            .find(|(k, _)| *k == (span, id))
        {
            return Some(hit.clone());
        }
        let bytes = if span == 1 {
            png(index.get(&id)?.decode()?.thumbnail(256, 256))?
        } else {
            let mut img = RgbaImage::new(256, 256);
            let mut any = false;
            for y in 0..span {
                for x in 0..span {
                    let key = u16::from_le_bytes([east + x, north + y]);
                    if let Some(tile) = index.get(&key).and_then(Tile::decode) {
                        image::imageops::replace(
                            &mut img,
                            &tile.thumbnail_exact(32, 32),
                            i64::from(x) * 32,
                            i64::from(7 - y) * 32,
                        );
                        any = true;
                    }
                }
            }
            if !any {
                return None;
            }
            png(img.into())?
        };
        let mut cache = self.cache.lock().ok()?;
        cache.push_front(((span, id), bytes.clone()));
        cache.truncate(128);
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opensro_native::core::{
        pk2,
        pk3::synth::{build, Item},
    };

    #[test]
    fn uncompressed_field_tiles_with_and_without_alpha() {
        let mut data = vec![0u8; 20 + 128 + 4];
        data[20..24].copy_from_slice(b"DDS ");
        for (offset, value) in [
            (4, 124u32),
            (12, 1),
            (16, 1),
            (76, 32),
            (80, 0x41),
            (88, 32),
            (92, 0xff0000),
            (96, 0xff00),
            (100, 0xff),
            (104, 0xff000000),
            (128, 0x80010203),
        ] {
            data[20 + offset..24 + offset].copy_from_slice(&value.to_le_bytes());
        }
        assert_eq!(decode(&data).unwrap().to_rgba8().as_raw(), &[1, 2, 3, 128]);
        data[100] = 0x40;
        data[127] = 0;
        assert_eq!(decode(&data).unwrap().to_rgba8().as_raw(), &[1, 2, 3, 255]);
        assert!(decode(&data[..150]).is_none());
        data[39] = 1;
        assert!(decode(&data).is_none());
    }

    #[test]
    fn field_region_uses_east_then_north_and_bounds_sizes() {
        assert_eq!(region("18x42.ddj", 128), Some(42 * 256 + 18));
        for name in ["1x128.ddj", "256x0.ddj", "1x2.txt", "nested/1x2.ddj"] {
            assert_eq!(region(name, 128), None);
        }
        assert!(region("1x2.png", 5 << 20).is_none());
        assert!(decode(&[0; 64]).is_none());
    }

    #[test]
    fn archive_layers_and_overview_orientation() {
        let dir = std::env::temp_dir().join(format!("of-map-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let test_png = |pixel| png(RgbaImage::from_pixel(4, 4, image::Rgba(pixel)).into()).unwrap();
        let red = test_png([255, 0, 0, 255]);
        let blue = test_png([0, 0, 255, 255]);
        let mut data = pk2::synth::header(false);
        let mut block = [0; pk2::BLOCK_SIZE];
        let folder = (data.len() + block.len()) as u32;
        block[..pk2::ENTRY_SIZE].copy_from_slice(&pk2::synth::entry(
            pk2::ENTRY_TYPE_FOLDER,
            "MiniMap",
            folder,
            0,
            0,
        ));
        data.extend_from_slice(&block);
        block[..pk2::ENTRY_SIZE].copy_from_slice(&pk2::synth::entry(
            pk2::ENTRY_TYPE_FILE,
            "2x3.png",
            folder + pk2::BLOCK_SIZE as u32,
            red.len() as u32,
            0,
        ));
        data.extend_from_slice(&block);
        data.extend_from_slice(&red);
        std::fs::write(dir.join("test.PK2"), data).unwrap();
        let id = 3 * 256 + 2;
        assert_eq!(
            scan(&dir)[&id]
                .decode()
                .unwrap()
                .to_rgba8()
                .get_pixel(0, 0)
                .0,
            [255, 0, 0, 255]
        );
        let overlay = build(
            &[
                Item::new("Media/MINIMAP/2x3.png", &blue, true),
                Item::new("minimap/2x4.png", &red, false),
            ],
            false,
        );
        std::fs::write(dir.join("local.pk3"), overlay).unwrap();
        let assets = Assets {
            index: OnceLock::from(scan(&dir)),
            generation: "test".into(),
            cache: Mutex::default(),
        };
        assert_eq!(assets.regions(), [id, id + 256]);
        assert!(assets.render(8, id).is_none());
        assert!(assets.render(0, 0).is_none());
        let overview = decode(&assets.render(8, 0).unwrap()).unwrap().to_rgba8();
        assert_eq!(overview.get_pixel(65, 129).0, [0, 0, 255, 255]);
        assert_eq!(overview.get_pixel(65, 97).0, [255, 0, 0, 255]);
        assert_eq!(overview.get_pixel(0, 0).0, [0, 0, 0, 0]);
        drop(assets);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
