//! The subset of BsrReader and BmtReader needed for a still inventory pose.
//! Follow section pointers and counts. In particular an item can have several
//! effects before the body-hide list, so scanning its tail for keys is unsafe.

use super::Library;

#[derive(Default)]
struct Alpha {
    environment: Option<u8>,
    overrides: Vec<(u32, u8, &'static str)>,
}

impl Alpha {
    fn rule(&self, layer: usize, test: bool) -> (u8, &'static str) {
        self.overrides
            .iter()
            .rev()
            .find(|(i, _, _)| *i == u32::MAX || *i as usize == layer)
            .map(|&(_, cutoff, blend)| (cutoff, blend))
            .unwrap_or((self.environment.unwrap_or(if test { 128 } else { 0 }), ""))
    }
}

pub(super) struct Reader<'a>(pub(super) &'a [u8]);

impl<'a> Reader<'a> {
    pub(super) fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(bytes)
    }

    pub(super) fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    pub(super) fn count(&mut self, max: usize) -> Option<usize> {
        let n = self.word()? as usize;
        (n <= max).then_some(n)
    }

    pub(super) fn string(&mut self) -> Option<&'a str> {
        let n = self.count(1024)?;
        Some(
            std::str::from_utf8(self.take(n)?)
                .ok()?
                .trim_end_matches('\0'),
        )
    }

    pub(super) fn skip_string(&mut self) -> Option<()> {
        let n = self.count(4096)?;
        self.take(n)?;
        Some(())
    }

    pub(super) fn array(&mut self, stride: usize) -> Option<()> {
        let n = self.count(10000)?;
        self.take(n * stride)?;
        Some(())
    }

    // BSR has two modifier lists, by clip and by action. Skip the payloads
    // without interpreting, playing or exposing any embedded paths.
    fn modifiers(&mut self) -> Option<Alpha> {
        let mut alpha = Alpha::default();
        for _ in 0..2 {
            for _ in 0..self.count(10000)? {
                let ambient = self.word()? == 2;
                self.take(4)?;
                self.skip_string()?;
                for _ in 0..self.count(1024)? {
                    let kind = self.word()?;
                    self.take(4)?;
                    let scope = self.word()?;
                    self.take(4)?;
                    let layer = self.word()?;
                    self.take(4)?;
                    let flags = self.word()?;
                    self.take(4)?;
                    match kind {
                        0 => {
                            self.take(4)?;
                            let flags = self.word()?;
                            self.take(4)?;
                            self.array(20)?;
                            if flags & 4 != 0 {
                                self.array(8)?;
                            }
                            let state = self.take(36)?;
                            if ambient && ((scope == 1 && layer == u32::MAX) || scope == 2) {
                                let cutoff = if state[0] == 0 || state[25] == 8 {
                                    0
                                } else {
                                    state[24]
                                };
                                // ObjectLoader.blend_mode, source and destination
                                // factors from the material state.
                                let blend = match (state[4] != 0, state[16], state[17]) {
                                    (true, 5, 6) => "mix",
                                    (true, 5, 2) => "add",
                                    (true, 2, 2) => "add_one",
                                    (true, 9, 1) | (true, 1, 3) => "mul",
                                    _ => "",
                                };
                                alpha.overrides.push((layer, cutoff, blend));
                            }
                        }
                        0x10000 => {
                            self.take(84)?;
                        }
                        0x10001 | 0x10002 => {
                            self.take(4)?;
                            self.skip_string()?;
                            self.take(4)?;
                        }
                        0x30000 => {
                            for _ in 0..self.count(10000)? {
                                self.take(4)?;
                                self.skip_string()?;
                                self.skip_string()?;
                                self.take(16)?;
                                if self.word()? >> 24 != 0 {
                                    self.take(12)?;
                                }
                            }
                        }
                        0x40000 => {
                            // Environment mapped weapons use the alpha channel
                            // for reflection intensity unless cutout is requested.
                            if ambient && matches!(scope, 1 | 2) {
                                alpha.environment = Some(u8::from(flags & 2 != 0));
                            }
                            self.take(16)?;
                        }
                        0x40001 => {
                            self.take(40)?;
                            for _ in 0..self.count(10000)? {
                                if self.take(1)? == [1] {
                                    self.skip_string()?;
                                }
                            }
                        }
                        0x50000 => {
                            let n = self.count(1000)?;
                            if n != 0 {
                                self.take(44)?;
                            }
                            for _ in 0..n {
                                self.skip_string()?;
                                for _ in 0..self.count(10000)? {
                                    if self.word()? == 1 {
                                        self.skip_string()?;
                                        self.take(4)?;
                                        self.skip_string()?;
                                    }
                                }
                            }
                        }
                        0x60000..=0x60002 | 0x70000 => (),
                        _ => return None,
                    }
                }
            }
        }
        Some(alpha)
    }
}

pub(super) struct Resource {
    pub meshes: Vec<String>,
    pub material: String,
    pub skeleton: String,
    pub socket: String,
    pub idle: Option<String>,
    pub pieces: Vec<(u32, u32)>,
    alpha: Alpha,
}

impl Resource {
    pub fn load(lib: &Library, path: &str, body_group: Option<&str>) -> Option<Self> {
        let bytes = lib.read("Data", path)?;
        Self::parse(&bytes, body_group)
    }

    fn parse(bytes: &[u8], body_group: Option<&str>) -> Option<Self> {
        if !bytes.starts_with(b"JMXVRES 0109") || bytes.len() > 4 << 20 {
            return None;
        }
        let word = |at| Reader(bytes.get(at..)?).word();
        let section = |at| Some(Reader(bytes.get(word(at)? as usize..)?));
        let mut materials = section(0x0c)?;
        if materials.count(256)? == 0 {
            return None;
        }
        materials.take(4)?;
        let material = materials.string()?.to_owned();
        let mut list = section(0x10)?;
        let mut meshes = Vec::new();
        for _ in 0..list.count(64)? {
            meshes.push(list.string()?.to_owned());
            if word(0x2c)? & 1 != 0 {
                list.take(4)?;
            }
        }
        if meshes.is_empty() {
            return None;
        }
        let mut bones = section(0x14)?;
        let (skeleton, socket) = if bones.count(128)? == 0 {
            (String::new(), String::new())
        } else {
            (bones.string()?.to_owned(), bones.string()?.to_owned())
        };
        let idle = if !skeleton.is_empty() {
            let group = body_group.unwrap_or("default");
            let mut paths = section(0x18)?;
            paths.take(8)?;
            let clips = (0..paths.count(10000)?)
                .map(|_| paths.string())
                .collect::<Option<Vec<_>>>()?;
            let mut groups = section(0x20)?;
            let mut chosen = None;
            let mut default = None;
            for _ in 0..groups.count(1000)? {
                let name = groups.string()?;
                for _ in 0..groups.count(10000)? {
                    let action = groups.word()?;
                    let index = groups.word()? as usize;
                    groups.array(16)?;
                    groups.array(8)?;
                    groups.take(4)?;
                    if action == 0 {
                        if name == group {
                            chosen = clips.get(index);
                        }
                        if name == "default" {
                            default = clips.get(index);
                        }
                    }
                }
            }
            chosen.or(default).map(|s| s.to_string())
        } else {
            None
        };
        if body_group.is_some() && idle.is_none() {
            return None;
        }
        let mut tail = section(0x24)?;
        let alpha = tail.modifiers()?;
        tail.take(8)?;
        let hide = tail.word()? == 1;
        let mut pieces = Vec::new();
        if body_group.is_some() || hide {
            for _ in 0..tail.count(256)? {
                pieces.push((tail.word()?, tail.word()?));
            }
        }
        Some(Self {
            meshes,
            material,
            skeleton,
            socket,
            idle,
            pieces,
            alpha,
        })
    }
}

pub(super) struct Layer {
    pub name: String,
    pub texture: String,
    pub cutoff: u8,
    pub blend: &'static str,
}

pub(super) fn layers(lib: &Library, resource: &Resource) -> Option<Vec<Layer>> {
    let path = &resource.material;
    let bytes = lib.read("Data", path)?;
    let mut r = Reader(bytes.strip_prefix(b"JMXVBMT 0102")?);
    let path = path.replace('\\', "/");
    let mut out = Vec::new();
    for _ in 0..r.count(256)? {
        let name = r.string()?.to_owned();
        r.take(68)?;
        let alpha = r.word()? & 0x200 != 0;
        let mut texture = r.string()?.replace('\\', "/");
        r.take(7)?;
        if !texture.contains('/') {
            texture = format!("{}/{}", path.rsplit_once('/')?.0, texture);
        }
        let (cutoff, blend) = resource.alpha.rule(out.len(), alpha);
        out.push(Layer {
            name,
            texture,
            cutoff,
            blend,
        });
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_material_is_additive_only_on_its_own_layer() {
        let words = [1u32, 2, 0, 0, 1, 0, 0, 2, 0, 6, 0, 0, 0, 0, 0, 0, 0];
        let mut bytes: Vec<_> = words.into_iter().flat_map(u32::to_le_bytes).collect();
        let mut state = [0; 36];
        state[4] = 1;
        state[16] = 5;
        state[17] = 2;
        bytes.extend(state);
        bytes.extend(0u32.to_le_bytes());
        let alpha = Reader(&bytes).modifiers().unwrap();
        assert_eq!(alpha.rule(5, true), (128, ""));
        assert_eq!(alpha.rule(6, true), (0, "add"));
    }

    #[test]
    fn environment_map_replaces_material_cutoff() {
        // One ambient environment modifier and no action modifiers.
        let mut words = vec![
            1u32,
            2,
            0,
            0,
            1,
            0x40000,
            0,
            1,
            0,
            u32::MAX,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            0,
        ];
        for (flags, cutoff) in [(0, 0), (2, 1)] {
            words[11] = flags;
            let bytes: Vec<_> = words.iter().copied().flat_map(u32::to_le_bytes).collect();
            let alpha = Reader(&bytes).modifiers().unwrap();
            assert_eq!(alpha.rule(0, true), (cutoff, ""));
        }
        assert_eq!(Alpha::default().rule(0, true), (128, ""));
    }

    #[test]
    fn item_mesh_socket_and_hide_list_follow_section_offsets() {
        let mut bytes = vec![0; 68];
        bytes[..12].copy_from_slice(b"JMXVRES 0109");
        fn section(b: &mut Vec<u8>, offset: usize, fields: &[u32]) {
            let at = b.len() as u32;
            b[offset..offset + 4].copy_from_slice(&at.to_le_bytes());
            b.extend(fields.iter().copied().flat_map(u32::to_le_bytes));
        }
        section(&mut bytes, 12, &[1, 0, 6]);
        bytes.extend(b"ab.bmt");
        section(&mut bytes, 16, &[1, 6]);
        bytes.extend(b"ab.bms");
        section(&mut bytes, 20, &[0]);
        section(&mut bytes, 36, &[0, 0, 1, 3, 1, 2, 7, 0, 9, 0]);
        let item = Resource::parse(&bytes, None).unwrap();
        assert_eq!(item.material, "ab.bmt");
        assert_eq!(item.meshes, ["ab.bms"]);
        assert_eq!(item.pieces, [(7, 0), (9, 0)]);
        assert!(item.socket.is_empty());
    }

    #[test]
    fn truncated_or_oversized_sections_are_rejected() {
        let mut b = [0; 128];
        b[..12].copy_from_slice(b"JMXVRES 0109");
        b[12..16].copy_from_slice(&64_u32.to_le_bytes());
        b[64..68].copy_from_slice(&1_u32.to_le_bytes());
        b[72..76].copy_from_slice(&u32::MAX.to_le_bytes());
        for end in 0..=b.len() {
            assert!(Resource::parse(&b[..end], Some("default")).is_none());
        }
    }
}
