//! Read-only operator map and character inspection. No archive paths in requests.
//! See TrueSRO docs/protocol/minimap.md and server/internal/worldmap/local.go.
use std::collections::{BTreeMap, VecDeque};
use std::io::Cursor;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use image::{DynamicImage, ImageFormat, RgbaImage};
use truesro_native::core::{ddj, pk2::Archive, pk3::Pk3};

use crate::config::AssetsSection;

mod catalog;
mod dungeon;
mod inspect;
mod model;
mod wardrobe;
use catalog::{scan, Index, Tile};

type Cache = VecDeque<((u8, u32), Bytes)>;

fn decode(data: &[u8]) -> Option<DynamicImage> {
    let (bytes, format) = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        (data, ImageFormat::Png)
    } else {
        let dds = data.get(20..)?;
        if dds.get(..4)? != b"DDS " {
            return None;
        }
        // The image crate handles DXT-compressed tiles only. Some field
        // regions use uncompressed colour masks (TrueSRO DDJ_FORMAT.md).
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

fn png(img: DynamicImage) -> Option<Bytes> {
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner().into())
}

/// One generation of local assets. Reload replaces it, including the cache.
pub(crate) struct Assets {
    generation: String,
    index: OnceLock<Index>,
    library: OnceLock<inspect::Library>,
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
            library: OnceLock::new(),
            cache: Mutex::default(),
        });
        if let Some(s) = section.filter(|s| !s.dir.as_os_str().is_empty()) {
            let dir = config.parent().unwrap_or(Path::new(".")).join(&s.dir);
            let dest = assets.clone();
            tokio::task::spawn_blocking(move || {
                let index = scan(&dir);
                tracing::info!(regions = index.count(), "indexed operator map");
                let _ = dest.index.set(index);
                if let Some(lib) = inspect::Library::open(&dir) {
                    let _ = dest.library.set(lib);
                    tracing::info!("indexed character inspection assets");
                }
            });
        } else {
            let _ = assets.index.set(Index::default());
        }
        assets
    }

    pub(crate) fn status(&self) -> serde_json::Value {
        serde_json::json!({"generation": self.generation, "inspection":self.can_inspect(), "regions":self.index.get().map(Index::count)})
    }

    pub(crate) fn regions(&self) -> Vec<u16> {
        self.index
            .get()
            .map(|i| i.field.keys().copied().collect())
            .unwrap_or_default()
    }

    pub(crate) fn layer(&self, local: &serde_json::Value) -> Option<u16> {
        self.index.get()?.layer(local)
    }

    pub(crate) fn layers(&self) -> Vec<serde_json::Value> {
        self.index.get().map(Index::layers).unwrap_or_default()
    }

    // At low zoom a single 256px image covers eight by eight regions.
    // This keeps a full-world view from issuing thousands of requests.
    pub(crate) fn render(&self, span: u8, key: u32) -> Option<Bytes> {
        let layer = (key >> 16) as u16;
        let id = key as u16;
        let index = self.index.get()?.tiles(layer)?;
        let [east, north] = id.to_le_bytes();
        if (layer == 0 && north >= 128)
            || !matches!(span, 1 | 8)
            || east % span != 0
            || north % span != 0
        {
            return None;
        }
        if let Some((_, hit)) = self
            .cache
            .lock()
            .ok()?
            .iter()
            .find(|(k, _)| *k == (span, key))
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
        cache.push_front(((span, key), bytes.clone()));
        cache.truncate(128);
        Some(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truesro_native::core::{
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
        let region = |name: &str, size| catalog::region(name, size, false);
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
            scan(&dir).field[&id]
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
            library: OnceLock::new(),
            cache: Mutex::default(),
        };
        assert_eq!(assets.regions(), [id, id + 256]);
        assert!(assets.render(8, id.into()).is_none());
        assert!(assets.render(0, 0).is_none());
        let overview = decode(&assets.render(8, 0).unwrap()).unwrap().to_rgba8();
        assert_eq!(overview.get_pixel(65, 129).0, [0, 0, 255, 255]);
        assert_eq!(overview.get_pixel(65, 97).0, [255, 0, 0, 255]);
        assert_eq!(overview.get_pixel(0, 0).0, [0, 0, 0, 0]);
        drop(assets);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn floors_do_not_share_artwork_or_markers_at_identical_coordinates() {
        let dir = std::env::temp_dir().join(format!("of-floor-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png_at = |pixel| png(RgbaImage::from_pixel(4, 4, image::Rgba(pixel)).into()).unwrap();
        let top = png_at([12, 24, 36, 255]);
        let bottom = png_at([48, 60, 72, 255]);
        let mut table = String::new();
        for (id, key, region) in [
            (1, "A_FLOOR01", 32769),
            (2, "A_FLOOR02", 32769),
            (3, "B_ROOM", 32770),
        ] {
            let mut row = vec![String::new(); 18];
            row[0] = id.to_string();
            row[5] = region.to_string();
            row[17] = key.into();
            table.push_str(&(row.join("\t") + "\n"));
        }
        let pack = build(
            &[
                Item::new("media/minimap_d/test/a_floor01_128x128.png", &top, true),
                Item::new("media/minimap_d/test/a_floor02_128x128.png", &bottom, true),
                Item::new("media/minimap_d/test/b_room_128x128.png", &bottom, true),
                Item::new(
                    "media/server_dep/silkroad/textdata/dungeonmap.txt",
                    table.as_bytes(),
                    true,
                ),
            ],
            false,
        );
        std::fs::write(dir.join("layers.pk3"), pack).unwrap();
        let assets = Assets {
            index: OnceLock::from(scan(&dir)),
            generation: "test".into(),
            library: OnceLock::new(),
            cache: Mutex::default(),
        };
        assert!(assets.regions().is_empty());
        assert_eq!(assets.layers().len(), 3);
        assert_eq!(assets.status()["regions"], 3);
        assert_eq!(assets.layers()[0]["needs_geometry"], true);
        assert_eq!(
            assets.layer(&serde_json::json!({"region":32769,"x":0,"y":0,"z":0})),
            None
        );
        assert_eq!(assets.layer(&serde_json::json!({"region":32770})), Some(3));
        for (id, color) in [(1, 12), (2, 48), (1, 12)] {
            let bytes = assets.render(1, id * 65536 + 32896).unwrap();
            assert_eq!(
                decode(&bytes).unwrap().to_rgba8().get_pixel(0, 0).0[0],
                color
            );
        }
        assert!(assets.render(1, 32896).is_none());
        assert!(assets.render(8, 4 * 65536 + 32896).is_none());
        assert!(assets.render(8, 2 * 65536 + 32896).is_some());
        drop(assets);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
