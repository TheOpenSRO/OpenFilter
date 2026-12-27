//! OpenSRO ItemGlowTables thresholds and EquipGlow.row_params. Texture,
//! colours and timing all come from the operator's Media and Data packs.

use super::{wardrobe::Item, Library, Scene};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(super) struct Table {
    types: HashMap<String, u32>,
    rows: HashMap<u32, Vec<Row>>,
}

#[derive(Clone)]
pub(super) struct Row {
    plus: u8,
    speed: [f32; 2],
    texture: String,
    mul: u8,
    signed: bool,
    c1: [f32; 3],
    c2: [f32; 3],
    period: f32,
    alpha: bool,
}

fn floats<const N: usize>(s: &str) -> Option<[f32; N]> {
    let mut it = s.split(',');
    let mut out = [0.; N];
    for f in &mut out {
        *f = it.next()?.trim().parse::<f32>().ok()?;
        if !f.is_finite() || f.abs() > 1000. {
            return None;
        }
    }
    Some(out)
}

impl Table {
    pub fn load(lib: &Library) -> Option<Self> {
        let types = lib.text("Media", "resinfo/itemoption.txt")?;
        let rows = lib.text("Media", "resinfo/itemtypenumber.txt")?;
        if types.len() > 2 << 20 || rows.len() > 1 << 20 {
            return None;
        }
        Some(Self::read(&types, &rows))
    }

    fn read(types: &str, rows: &str) -> Self {
        let mut out = Table {
            types: HashMap::new(),
            rows: HashMap::new(),
        };
        for (code, kind) in types.lines().filter_map(|line| line.split_once('\t')) {
            if let Ok(id) = kind.trim().parse() {
                out.types.insert(code.trim().to_ascii_uppercase(), id);
            }
        }
        for line in rows.lines() {
            if let Some((kind, row)) = Row::parse(line) {
                out.rows.entry(kind).or_default().push(row);
            }
        }
        out
    }

    fn kind(&self, item: &Item) -> Option<u32> {
        self.types
            .get(&item.code)
            .or_else(|| self.types.get(&item.org))
            .copied()
    }

    pub fn find(&self, item: &Item, own: Option<&Item>, plus: u8) -> Option<Row> {
        let kind = self.kind(item).or_else(|| {
            let base = self.kind(own?)?;
            // Rare switch models may use a plain switch twin's effect.
            Some(
                self.types
                    .get(&item.code.replace("_RARE_SWITCH", "_SWITCH"))
                    .copied()
                    .unwrap_or(base),
            )
        })?;
        self.rows
            .get(&kind)?
            .iter()
            .filter(|row| row.plus <= plus)
            .max_by_key(|row| row.plus)
            .cloned()
    }
}

impl Row {
    fn parse(line: &str) -> Option<(u32, Self)> {
        let c: Vec<_> = line.split('\t').take(10).map(str::trim).collect();
        if c.len() < 10 {
            return None;
        }
        let kind = c[0].parse().ok()?;
        let speed = floats(c[2])?.map(|x| x * 50.);
        Some((
            kind,
            Self {
                plus: c[1].parse().ok()?,
                speed,
                texture: c[3].to_owned(),
                mul: if c[4] == "5" { 2 } else { 1 },
                signed: c[5] == "9",
                c1: floats(c[6])?,
                c2: floats(c[7])?,
                period: c[8].parse::<u32>().ok()?.max(1) as f32 / 1000.,
                alpha: c[9] != "0",
            },
        ))
    }

    pub fn apply(&self, lib: &Library, scene: &mut Scene, start: usize) {
        let Some(tex) = scene.texture(lib, &self.texture) else {
            return;
        };
        for part in &mut scene.parts[start..] {
            part["glow_texture"] = Value::from(tex);
            part["glow_speed"] = json!(self.speed);
            part["glow_c1"] = json!(self.c1);
            part["glow_c2"] = json!(self.c2);
            part["glow_period"] = json!(self.period);
            part["glow_mul"] = json!(self.mul);
            part["glow_signed"] = json!(self.signed);
            part["alpha"] = json!(self.alpha);
            part["alpha_test"] = json!(u8::from(self.alpha));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_speed_is_per_second_and_period_in_seconds() {
        let (_, row) =
            Row::parse("8\t4\t0.02,-0.02\tpattern.ddj\t5\t9\t1,0,0\t0,1,0\t500\t1").unwrap();
        assert_eq!(row.speed, [1., -1.]);
        assert_eq!(row.period, 0.5);
        assert_eq!(row.mul, 2);
        assert!(row.alpha && row.signed);
    }
}
