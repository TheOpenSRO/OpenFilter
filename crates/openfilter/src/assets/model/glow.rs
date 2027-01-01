//! TrueSRO ItemGlowTables thresholds and EquipGlow.row_params. Texture,
//! colours and timing all come from the operator's Media and Data packs.

use super::{wardrobe::Item, Library, Scene};
use serde_json::{json, Value};
use std::collections::HashMap;

pub(super) struct Table {
    types: HashMap<String, u32>,
    rows: HashMap<u32, Vec<Row>>,
    particles: HashMap<String, Vec<Particle>>,
}

#[derive(Clone)]
pub(super) struct Effects {
    pub glow: Option<Row>,
    pub particles: Vec<Particle>,
}

#[derive(Clone)]
pub(super) struct Particle {
    pub path: String,
    pub seal: bool,
    pub bone: String,
    pub scale: f32,
    min: u8,
    max: u8,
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
    pub fn load(lib: &Library) -> Self {
        let text = |name: &str| {
            lib.text("Media", &format!("resinfo/{name}.txt"))
                .filter(|s| s.len() <= 2 << 20)
                .unwrap_or_default()
        };
        let mut table = Self::read(&text("itemoption"), &text("itemtypenumber"));
        table.add_particles(&text("itemrare"), true);
        table.add_particles(&text("itemoptionefp"), false);
        table
    }

    fn add_particles(&mut self, text: &str, seal: bool) {
        for line in text.lines().filter(|s| s.len() <= 1024) {
            let mut c = line.split('\t').map(str::trim);
            let (Some(code), Some(path), Some(percent), Some(bone)) =
                (c.next(), c.next(), c.next(), c.next())
            else {
                continue;
            };
            let Ok(percent) = percent.parse::<f32>() else {
                continue;
            };
            if !(percent > 0. && percent <= 1000.)
                || code.is_empty()
                || bone.is_empty()
                || !path.to_ascii_lowercase().ends_with(".efp")
            {
                continue;
            }
            c.next(); // EquipFx attaches at the named bone, without the optional offset.
            let min = c.next().and_then(|s| s.parse().ok()).unwrap_or(0);
            let max = c.next().and_then(|s| s.parse().ok()).unwrap_or(255);
            self.particles
                .entry(code.to_ascii_uppercase())
                .or_default()
                .push(Particle {
                    path: path.to_lowercase(),
                    seal,
                    bone: bone.to_owned(),
                    scale: percent / 100.,
                    min,
                    max,
                });
        }
    }

    fn read(types: &str, rows: &str) -> Self {
        let mut out = Table {
            types: HashMap::new(),
            rows: HashMap::new(),
            particles: HashMap::new(),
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

    fn particle_rows(&self, code: &str, org: &str) -> Option<&Vec<Particle>> {
        self.particles.get(code).or_else(|| self.particles.get(org))
    }

    pub fn effects(&self, item: &Item, own: Option<&Item>, plus: u8) -> Effects {
        let rows = self.particle_rows(&item.code, &item.org).or_else(|| {
            let own = own?;
            let base = self.particle_rows(&own.code, &own.org)?;
            Some(
                self.particles
                    .get(&item.code.replace("_RARE_SWITCH", "_SWITCH"))
                    .unwrap_or(base),
            )
        });
        Effects {
            glow: if plus == 0 {
                None
            } else {
                self.find(item, own, plus)
            },
            particles: Self::eligible(rows, plus),
        }
    }
    fn eligible(rows: Option<&Vec<Particle>>, plus: u8) -> Vec<Particle> {
        rows.into_iter()
            .flatten()
            .filter(|p| p.min <= plus && plus <= p.max)
            .take(12)
            .cloned()
            .collect()
    }

    fn find(&self, item: &Item, own: Option<&Item>, plus: u8) -> Option<Row> {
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
    fn seal_layers_survive_at_zero_and_stack_with_enhancements() {
        let mut table = Table::read("", "");
        table.add_particles(
            "blade\ta.efp\t125\ttip\tnone\nBLADE\tb.efp\t90\tbase\tnone",
            true,
        );
        table.add_particles(
            "BLADE\tc.efp\t100\ttip\tnone\t8\t10\nBLADE\tbad.efp\tNaN\tbase",
            false,
        );
        let rows = table.particle_rows("VARIANT", "BLADE");
        let base = Table::eligible(rows, 0);
        assert_eq!(base.len(), 2);
        assert!(base.iter().all(|p| p.seal));
        assert!(!Table::eligible(rows, 8)[2].seal);
        assert_eq!(base[0].scale, 1.25);
        assert_eq!(base[1].bone, "base");
        assert_eq!(Table::eligible(rows, 7).len(), 2);
        assert_eq!(Table::eligible(rows, 8)[2].path, "c.efp");
        assert_eq!(Table::eligible(rows, 10).len(), 3);
        assert_eq!(Table::eligible(rows, 11).len(), 2);
        assert!(table.particle_rows("PLAIN", "").is_none());
    }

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
