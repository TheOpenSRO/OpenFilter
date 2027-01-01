//! Bake one bounded loop per equipped effect. The browser receives only
//! the visible geometry, material and instance buffers, never EFP programs.
//! Identical attachments (e.g. a pair of daggers) share a clip.
use super::{base64, bms, efp, json, Library, Scene, Value};
use std::{collections::HashMap, sync::Arc};
use truesro_native::core::{
    efp_out::{DrawNode, LinkNode, Outputs, STRIDE, VIEW_BILLBOARD, VIEW_NONE},
    efp_sim::{ExactGate, Sim, Template, FRAME_SEC, MAX_PARTICLES},
    gdmath::IDENTITY,
};

pub(super) fn bake(lib: &Library, scene: &mut Scene, result: &mut Value) {
    // Finish the wearable meshes first. Optional effects cannot exhaust
    // the texture budget needed for the character itself.
    let mut bank = Bank::default();
    let mut clips = Vec::new();
    for ((path, seal), holders) in std::mem::take(&mut scene.holders).into_iter().take(12) {
        if let Some(mut clip) = bank.clip(lib, scene, &path) {
            clip["holders"] = json!(holders);
            clip["seal"] = Value::Bool(seal);
            clips.push(clip);
        }
    }
    if !clips.is_empty() {
        result["particles"] = Value::Array(clips);
        result["particle_meshes"] = Value::Array(bank.meshes);
    }
}

#[derive(Default)]
struct Bank {
    meshes: Vec<Value>,
    paths: HashMap<String, usize>,
    bytes: usize,
}

impl Bank {
    fn mesh(&mut self, lib: &Library, path: &str) -> Option<usize> {
        if let Some(id) = self.paths.get(path) {
            return Some(*id);
        }
        let id = self.meshes.len();
        if id >= 16 {
            return None;
        }
        let data = lib.read("Particles", path)?;
        if data.len() > 1 << 20 {
            return None;
        }
        let mesh = bms::parse(&data).ok()?;
        if mesh.positions.len() > 4096
            || mesh.uvs.len() != mesh.positions.len()
            || mesh.indices.is_empty()
            || mesh.indices.len() > 16384
            || mesh
                .indices
                .iter()
                .any(|&i| i as usize >= mesh.positions.len())
            || !mesh
                .positions
                .iter()
                .flatten()
                .chain(mesh.uvs.iter().flatten())
                .all(|v| v.abs() < 10000.)
        {
            return None;
        }
        self.meshes.push(json!({"positions":mesh.positions.as_flattened(),"uvs":mesh.uvs.as_flattened(),"indices":mesh.indices}));
        self.paths.insert(path.to_owned(), id);
        Some(id)
    }

    fn clip(&mut self, lib: &Library, scene: &mut Scene, path: &str) -> Option<Value> {
        let data = lib.read("Particles", path)?;
        let (template, draws) = efp::parse(&data)?;
        let mut output = Outputs::default();
        let mut tracks = Vec::new();
        for (i, d) in draws.iter().enumerate() {
            let mesh = match d.mode {
                "RenderPlate" | "RenderLinkPipe" => None,
                "RenderMesh" => {
                    let Some(id) = self.mesh(lib, d.mesh) else {
                        continue;
                    };
                    Some(id)
                }
                _ => continue,
            };
            let Some(texture) = scene.volume_texture(lib, "Particles", d.texture) else {
                continue;
            };
            let tpl = i as u32;
            let link = d.mode == "RenderLinkPipe";
            let index = if link {
                output.links.push(LinkNode {
                    tpl,
                    kind: 1,
                    turn: true,
                });
                output.links.len() - 1
            } else {
                let view = if d.billboard {
                    VIEW_BILLBOARD
                } else {
                    VIEW_NONE
                };
                output.draws.push(DrawNode {
                    tpl,
                    view,
                    turn: false,
                    cap: 0,
                });
                output.draws.len() - 1
            };
            // Equipment uses D3D modulation (4/5/6) of texture and diffuse.
            let factor = |op: u32| match op {
                5 => 2,
                6 => 4,
                _ => 1,
            };
            let material = json!({"texture":texture,"mesh":mesh,"link":link,"billboard":d.billboard,
                "add":d.state[2]==2,"rgb":factor(d.state[5]),"alpha":factor(d.state[8])});
            tracks.push(Track {
                material,
                index,
                link,
                ends: vec![0],
                data: Vec::new(),
            });
        }
        if tracks.is_empty() {
            return None;
        }
        equipment_loop(template, |sim| {
            output.build(sim, &IDENTITY);
            for t in &mut tracks {
                let i = t.index;
                let before = t.data.len();
                if t.link {
                    let strip = &output.strips[i];
                    for j in 0..strip.nv() {
                        let p = strip.verts[j];
                        t.append(&[p.0, p.1, p.2, 1.])?;
                        t.append(&strip.c0[4 * j..4 * j + 4])?;
                        t.append(&strip.c1[4 * j..4 * j + 4])?;
                        t.append(&strip.colors[j])?;
                        t.append(&[strip.uvs[j][0], strip.uvs[j][1], 0., 0.])?;
                    }
                } else {
                    t.append(&output.bufs[i][..output.counts[i] * STRIDE])?;
                }
                self.bytes += t.data.len() - before;
                if self.bytes > 6 << 20 {
                    return None;
                }
                t.ends.push(t.data.len() / (4 * STRIDE));
            }
            Some(())
        })?;
        let tracks: Vec<_> = tracks
            .into_iter()
            .filter(|t| !t.data.is_empty())
            .map(|mut t| {
                t.material["ends"] = json!(t.ends);
                t.material["data"] = Value::String(base64(&t.data));
                t.material
            })
            .collect();
        if tracks.is_empty() {
            return None;
        }
        let mut clip = json!({"frame_ms":FRAME_SEC*1000.});
        clip["tracks"] = Value::Array(tracks);
        Some(clip)
    }
}

// EquipFx keeps a root alive across cycles. Child emitters restart on
// its age rollover while particles from earlier cycles are still visible.
// Let those generations overlap before recording the repeating frames.
fn equipment_loop(template: Template, mut save: impl FnMut(&Sim) -> Option<()>) -> Option<()> {
    let period = template.tpls.first()?.frames;
    if !(1..=160).contains(&period) {
        return None;
    }
    // A single-instance child can occupy multiple root periods. Sun's
    // shine lasts 60 frames on a 30-frame root. Cutting it at 30 would
    // cause a sudden jump in brightness on every wrap.
    let cycles = template
        .tpls
        .iter()
        .filter(|node| node.parent == 0 && node.e_max == 1)
        .map(|node| (node.frames + period - 1) / period)
        .max()
        .unwrap_or(1)
        .max(1);
    let frames = period * cycles;
    if frames > 160 {
        return None;
    }
    let mut sim = Sim::new(Arc::new(template), 1);
    sim.keep = true;
    let mut gate = ExactGate {
        below: MAX_PARTICLES,
    };
    // Overlapping trails in the tested packs take up to three
    // root periods to fill in. Keep this bounded for custom archives.
    let warmup = 3 * period;
    for tick in 0..warmup + frames {
        sim.begin();
        sim.step(&mut gate);
        if sim.finished() {
            return None;
        }
        if tick >= warmup {
            save(&sim)?;
        }
    }
    Some(())
}

// Each record has five vec4s, as in TrueSRO's MultiMesh buffers. For
// ribbons the first three hold the point, neighbours and signed width.
struct Track {
    material: Value,
    index: usize,
    link: bool,
    ends: Vec<usize>,
    data: Vec<u8>,
}

impl Track {
    fn append(&mut self, values: &[f32]) -> Option<()> {
        for v in values {
            if !v.is_finite() {
                return None;
            }
            self.data.extend_from_slice(&v.to_le_bytes());
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use truesro_native::core::efp_sim::Tpl;

    #[test]
    fn long_shine_keeps_both_halves_of_its_cycle() {
        let root = Tpl {
            parent: -1,
            children: vec![1],
            frames: 2,
            has_emit: true,
            e_dur: 1,
            e_int: 1,
            e_max: 1,
            e_per: 1.,
            ..Tpl::default()
        };
        let shine = Tpl {
            parent: 0,
            children: vec![],
            frames: 4,
            ..root.clone()
        };
        let template = Template {
            tpls: vec![root, shine],
            ..Template::default()
        };
        let mut samples = Vec::new();
        equipment_loop(template, |sim| {
            samples.push(sim.particles().find(|p| p.tpl == 1)?.age);
            Some(())
        })
        .unwrap();
        assert_eq!(samples, [3, 3, 1, 2]);
    }

    #[test]
    fn overlapping_sparks_are_present_even_on_the_first_and_last_frames() {
        // A spark every two frames, each living for four. A one-shot
        // would start with a lone spark, then stop emitting altogether.
        let root = Tpl {
            parent: -1,
            children: vec![1],
            frames: 2,
            has_emit: true,
            e_dur: 1,
            e_int: 1,
            e_max: 1,
            e_per: 1.,
            ..Tpl::default()
        };
        let spark = Tpl {
            parent: 0,
            frames: 4,
            has_emit: true,
            e_dur: 1,
            e_int: 1,
            e_max: 4,
            e_per: 1.,
            ..Tpl::default()
        };
        let mut samples = Vec::new();
        let template = Template {
            tpls: vec![root, spark],
            ..Template::default()
        };
        equipment_loop(template, |sim| {
            let mut ages: Vec<_> = sim
                .particles()
                .filter(|p| p.tpl == 1)
                .map(|p| p.age)
                .collect();
            ages.sort_unstable();
            samples.push(ages);
            Some(())
        })
        .unwrap();
        assert_eq!(samples, [vec![1, 3], vec![2, 3]]);
    }
}
