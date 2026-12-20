//! Floor assignment from OpenSRO docs/protocol/dungeon.md, sections 1 and 2.
//! The file's internal region ID can be stale. Use DungeonInfo.txt for it.

use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Dungeon {
    pub(super) floors: BTreeSet<String>,
    rooms: Vec<Room>,
}

struct Room {
    position: [f64; 3],
    angle: f64,
    min: [f64; 3],
    max: [f64; 3],
    floor: String,
}

impl Room {
    fn distance(&self, point: [f64; 3]) -> Option<f64> {
        let [x, y, z] = std::array::from_fn(|i| point[i] - self.position[i]);
        let (s, c) = self.angle.sin_cos();
        let local = [x * c + z * s, y, -x * s + z * c];
        let mut d = 0.0;
        for (i, v) in local.iter().enumerate() {
            if !(self.min[i]..=self.max[i]).contains(v) {
                return None;
            }
            d += (v - (self.min[i] + self.max[i]) / 2.0).powi(2);
        }
        Some(d)
    }
}

impl Dungeon {
    // Match the client's block_at selection where bounds overlap.
    pub(super) fn at(&self, point: [f64; 3]) -> Option<&str> {
        self.rooms
            .iter()
            .filter_map(|r| Some((r.distance(point)?, r.floor.as_str())))
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, name)| name)
    }
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (bytes, rest) = self.0.split_at_checked(n)?;
        self.0 = rest;
        Some(bytes)
    }
    fn word(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }
    fn n(&mut self, max: usize) -> Option<usize> {
        let n = self.word()? as usize;
        (n <= max).then_some(n)
    }
    fn string(&mut self) -> Option<&'a [u8]> {
        let n = self.n(4096)?;
        self.take(n)
    }
    fn scalar(&mut self) -> Option<f64> {
        let v = f32::from_bits(self.word()?);
        v.is_finite().then_some(v.into())
    }
    fn vector(&mut self) -> Option<[f64; 3]> {
        Some([self.scalar()?, self.scalar()?, self.scalar()?])
    }
}

pub(super) fn parse(data: &[u8]) -> Option<Dungeon> {
    let mut header = Reader(data);
    if header.take(12)? != b"JMXVDOF 0101" {
        return None;
    }
    // Pointers are in logical order. The spatial grid may precede the links.
    let mut sections = [0usize; 8];
    for off in &mut sections {
        *off = header.word()? as usize;
    }
    let section = |i: usize| {
        let start = sections[i];
        let end = sections
            .iter()
            .copied()
            .filter(|&p| p > start)
            .min()
            .unwrap_or(data.len());
        data.get(start..end)
    };
    let mut names = Reader(section(4)?);
    for _ in 0..names.n(10000)? {
        names.string()?;
    }
    let mut floors = Vec::new();
    for _ in 0..names.n(10000)? {
        floors.push(String::from_utf8_lossy(names.string()?).to_ascii_lowercase());
    }
    let mut rooms = Vec::new();
    let mut r = Reader(section(0)?);
    for _ in 0..r.n(10000)? {
        r.string()?;
        r.string()?;
        r.word()?;
        let position = r.vector()?;
        let angle = r.scalar()?;
        r.word()?;
        let min = r.vector()?;
        let max = r.vector()?;
        r.take(20)?; // colour and fog
        for len in [16, 28] {
            if r.take(1)?[0] != 0 {
                r.take(len)?;
            }
        }
        r.string()?;
        r.word()?;
        if let Some(floor) = floors
            .get(r.word()? as usize)
            .filter(|s| !s.is_empty() && s.len() <= 100)
        {
            rooms.push(Room {
                position,
                angle,
                min,
                max,
                floor: floor.clone(),
            });
        }
        for _ in 0..2 {
            let n = r.n(100000)?;
            r.take(4 * n)?;
        }
        let objects = r.n(100000)?;
        r.word()?;
        for _ in 0..objects {
            r.string()?;
            r.string()?;
            r.take(36)?;
            let flags = r.word()?;
            r.take(if flags & 4 != 0 { 12 } else { 8 })?;
        }
        for _ in 0..r.n(100000)? {
            r.string()?;
            r.take(60)?;
        }
    }
    if !r.0.is_empty() || rooms.is_empty() {
        return None;
    }
    Some(Dungeon {
        floors: rooms.iter().map(|r| r.floor.clone()).collect(),
        rooms,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stacked_floors_and_rotation() {
        let room = |y, name: &str| Room {
            position: [1., y, 1.],
            angle: std::f64::consts::FRAC_PI_2,
            min: [-10., -2., -1.],
            max: [10., 2., 1.],
            floor: name.into(),
        };
        let d = Dungeon {
            rooms: vec![room(0., "down"), room(8., "up")],
            ..Default::default()
        };
        assert_eq!(d.at([1., 8., 5.]), Some("up"));
        assert_eq!(d.at([1., 0., 5.]), Some("down"));
        assert_eq!(d.at([5., 0., 1.]), None);
        assert!(parse(b"JMXVDOF 0101").is_none());
    }

    #[test]
    fn block_list_ends_at_next_physical_section() {
        let mut bytes = vec![0u8; 116];
        bytes[..12].copy_from_slice(b"JMXVDOF 0101");
        let start = bytes.len() as u32;
        bytes.extend(1u32.to_le_bytes());
        bytes.extend([0; 32]); // Two empty strings, reserved word, transform and flags.
        for value in [-5f32, -1., -2., 5., 1., 2.] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend([0; 20 + 2 + 12 + 20]); // Fog, optional flags, label, indices and empty lists.
        let grid = bytes.len() as u32;
        bytes.extend([0; 8]);
        let links = bytes.len() as u32;
        bytes.extend([0; 8]);
        let names = bytes.len() as u32;
        for n in [0u32, 1, 4] {
            bytes.extend(n.to_le_bytes());
        }
        bytes.extend(b"TEST");
        for (index, off) in [(0, start), (1, links), (2, grid), (4, names)] {
            bytes[12 + index * 4..16 + index * 4].copy_from_slice(&off.to_le_bytes());
        }
        let d = parse(&bytes).unwrap();
        assert_eq!(d.at([0., 0., 0.]), Some("test"));
        assert_eq!(d.at([0., 3., 0.]), None);
        for n in 0..bytes.len() {
            assert!(parse(&bytes[..n]).is_none());
        }
    }
}
