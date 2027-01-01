//! Compile the playback section of an equipment EFP for TrueSRO's native
//! simulator. The length-delimited authoring controllers are not needed.
//! See EfpReader._node and EfpSim._compile_node in the client.
use super::resource::Reader;
use truesro_native::core::{efp_sim::*, gdmath::V3};

pub(super) struct Draw<'a> {
    pub mode: &'a str,
    pub billboard: bool,
    pub texture: &'a str,
    pub mesh: &'a str,
    pub state: [u32; 9],
}

pub(super) fn parse(data: &[u8]) -> Option<(Template, Vec<Draw<'_>>)> {
    if data.len() > 512 << 10 {
        return None;
    }
    let mut r = Reader(data.strip_prefix(b"JMXVEFF ")?);
    let extra = match r.take(4)? {
        b"0010" | b"0011" => 0,
        b"0012" => 4,
        b"0013" => 16,
        _ => return None,
    };
    r.take(extra)?;
    let mut template = Template::default();
    let mut draws = Vec::new();
    node(&mut r, &mut template, &mut draws, -1, 0)?;
    Some((template, draws))
}

impl Reader<'_> {
    fn byte(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }
    fn signed(&mut self) -> Option<i64> {
        Some(self.word()? as i32 as i64)
    }
    fn float(&mut self) -> Option<f32> {
        let f = f32::from_bits(self.word()?);
        (f.abs() <= 1e6).then_some(f)
    }
    fn vector(&mut self) -> Option<V3> {
        Some(V3(self.float()?, self.float()?, self.float()?))
    }
    fn variables(&mut self, tp: &mut Tpl) -> Option<()> {
        for _ in 0..self.count(32)? {
            match self.string()? {
                "BlendScaleGraph" => {
                    let a = self.float()? as f64;
                    let b = self.float()? as f64;
                    let mut keys = Vec::new();
                    for _ in 0..self.count(512)? {
                        keys.push((self.float()?, self.vector()?));
                    }
                    keys.sort_by(|a, b| a.0.total_cmp(&b.0));
                    keys.dedup_by(|a, b| a.0 == b.0);
                    let (times, scales) = keys.into_iter().unzip();
                    tp.scale_graph = Some(ScaleGraph {
                        a,
                        b,
                        times,
                        scales,
                    });
                }
                "BlendDiffuseGraph" => {
                    self.take(8)?;
                    self.array(8)?;
                }
                "BSAnimation" => {
                    for _ in 0..self.count(32)? {
                        self.skip_string()?;
                    }
                }
                _ => return None,
            }
        }
        Some(())
    }
}

fn node<'a>(
    r: &mut Reader<'a>,
    template: &mut Template,
    draws: &mut Vec<Draw<'a>>,
    parent: i32,
    depth: u8,
) -> Option<()> {
    let index = template.tpls.len();
    if depth > 12 || index >= 256 {
        return None;
    }
    let header = r.count(512 << 10)?;
    r.take(header)?;
    let frames = r.count(512)?;
    let mut tp = Tpl {
        parent,
        frames: frames as i64,
        schedule: vec![Vec::new(); frames],
        ..Default::default()
    };
    r.variables(&mut tp)?;
    r.commands(&mut tp, false)?;
    r.commands(&mut tp, false)?;
    r.commands(&mut tp, false)?;
    tp.life = match r.command(&mut tp, false)? {
        "NormalTimeLoop" => LIFE_LOOP,
        "NeverExtinct" => LIFE_NEVER,
        _ => LIFE_EXTINCT,
    };
    r.commands(&mut tp, false)?;
    tp.keep_rot = r.byte()? != 0;
    tp.keep_pos = r.byte()? != 0;
    tp.lv_orbit = r.signed()?;
    tp.lv_rot = r.signed()?;
    tp.lv_vel = r.signed()?;
    r.byte()?;
    tp.lv_move = r.signed()?;
    r.byte()?;
    tp.follows_any = tp.lv_orbit != 0 || tp.lv_rot > 0 || tp.lv_vel != 0 || tp.lv_move != 0;
    let billboard = matches!(
        r.command(&mut tp, false)?,
        "ViewBillboard" | "ViewYBillboard"
    );
    let mut state = [0; 9];
    for word in &mut state {
        *word = r.word()?;
    }
    let (mut mesh, mut texture) = ("", "");
    for i in 0..r.count(32)? {
        let path = r.string()?;
        for j in 0..r.count(32)? {
            let tex = r.string()?;
            if i == 0 && j == 0 {
                mesh = path;
                texture = tex;
            }
        }
    }
    let mode = r.command(&mut tp, false)?;
    draws.push(Draw {
        mode,
        billboard,
        texture,
        mesh,
        state,
    });
    r.commands(&mut tp, false)?;
    r.commands(&mut tp, true)?;
    template.tpls.push(tp);
    for _ in 0..r.count(128)? {
        let child = template.tpls.len() as u32;
        template.tpls[index].children.push(child);
        node(r, template, draws, index as i32, depth + 1)?;
    }
    Some(())
}

impl<'a> Reader<'a> {
    fn commands(&mut self, tp: &mut Tpl, schedule: bool) -> Option<()> {
        for _ in 0..self.count(48)? {
            self.command(tp, schedule)?;
        }
        Some(())
    }

    fn command(&mut self, tp: &mut Tpl, schedule: bool) -> Option<&'a str> {
        if self.byte()? == 0 {
            return Some("");
        }
        let name = self.string()?;
        let space = self.byte()? as i64;
        let flags = self.byte()?;
        let timing = self.take(12)?;
        let kind = match name {
            "StaticEmit" => {
                tp.has_emit = true;
                tp.e_delay = self.signed()?;
                tp.e_dur = self.signed()?;
                tp.e_int = self.signed()?;
                tp.e_max = self.signed()?;
                tp.e_per = self.float()? as f64;
                return (0.0..=64.0).contains(&tp.e_per).then_some(name);
            }
            "SetPosition" => K_POS,
            "SetSpherePos" => K_SPHERE,
            "SetVelocity" => K_VEL,
            "Force" => K_FORCE,
            "SetConePos" => K_CONEPOS,
            "SetConeVel" => K_CONEVEL,
            "ConeForce" => K_CONEFORCE,
            "Attraction" => K_ATTRACT,
            "SetRotation" | "SetRotationMat" | "SetRotationAxis" => K_ROT,
            "SetRVelocity" | "SetRVelocityMat" | "SetRVelocityAxis" => K_RVEL,
            "SetShapeRot" => K_SHAPE,
            "SetShapeRotVel" => K_SHAPEVEL,
            "SetBANRot" => K_BANROT,
            "SetBANPos" => K_BANPOS,
            "SetGraphScale" => K_SCALE,
            "SetGraphDiffuse" => K_DIFFUSE,
            "SetGraphRandomScale" => K_RANDSCALE,
            "TextureSlide" => K_SLIDE,
            "NormalTimeLoop" | "NeverExtinct" | "NormalTimeExtinct" | "ProgramUpdate"
            | "ViewBillboard" | "ViewNone" | "ViewYBillboard" | "ViewVBillboard" | "RenderNone"
            | "RenderPlate" | "RenderMesh" | "RenderLinkPipe" | "RenderLinkDPipe"
            | "RenderLinkObj" => return Some(name),
            _ => return None,
        };
        let keyed = matches!(kind, K_BANROT | K_BANPOS | K_SCALE | K_DIFFUSE | K_SLIDE);
        let prefix = match kind {
            K_BANROT | K_BANPOS | K_RANDSCALE => 4,
            K_SLIDE | K_CONEPOS | K_CONEVEL | K_CONEFORCE => 12,
            K_SHAPE | K_SHAPEVEL => 16,
            K_ROT | K_RVEL if name.ends_with("Axis") => 16,
            K_ROT | K_RVEL if !name.ends_with("Mat") => 12,
            _ => 0,
        };
        self.take(prefix)?;
        let count = if keyed { self.count(1024)? } else { 1 };
        let mut keys = Vec::with_capacity(count);
        for _ in 0..count {
            let mut cmd = Cmd {
                kind,
                space,
                v: [0.; 9],
                color: 0,
                f: 0.,
            };
            match kind {
                K_SHAPE | K_SHAPEVEL | K_ROT | K_RVEL | K_BANROT => {
                    // The file stores the basis columns in a 4x4 matrix.
                    for col in 0..3 {
                        for row in 0..3 {
                            cmd.v[row * 3 + col] = self.float()?;
                        }
                        self.take(4)?;
                    }
                    self.take(16)?;
                }
                K_DIFFUSE => cmd.color = self.word()? as i64,
                K_ATTRACT => cmd.f = self.float()? as f64,
                K_RANDSCALE => {}
                _ => {
                    let n = if kind == K_SLIDE { 4 } else { 3 };
                    for v in &mut cmd.v[..n] {
                        *v = self.float()?;
                    }
                }
            }
            keys.push(cmd);
        }
        if schedule {
            let mut time = Reader(timing);
            let (start, step, end) = (time.float()?, time.float()?, time.float()?);
            let n = tp.frames as f32;
            let start = if flags & 1 == 0 {
                start.trunc()
            } else {
                (start / 100.).trunc() * n
            };
            let step = if flags & 2 == 0 {
                step
            } else {
                n * step / 100.
            };
            let end = match (flags >> 2) % 5 {
                0 => end.trunc(),
                1 => (end / 100.).trunc() * n,
                2 => start + end.trunc(),
                3 => start + (end / 100.).trunc() * n,
                _ if end >= 1. => start + (end * step).trunc(),
                _ => return Some(name),
            }
            .min(n - 1.);
            let mut frame = start;
            for k in 0..1024 {
                if frame > end || step < 1e-6 {
                    break;
                }
                let Some(&cmd) = keys.get(if keyed { k } else { 0 }) else {
                    break;
                };
                if frame.trunc() >= 0. {
                    let list = tp.schedule.get_mut(frame as usize)?;
                    if list.len() >= 48 {
                        return None;
                    }
                    list.push(cmd);
                }
                frame += step;
            }
        }
        Some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(bytes: &mut Vec<u8>, s: &str) {
        bytes.extend((s.len() as u32).to_le_bytes());
        bytes.extend(s.as_bytes());
    }

    fn command(bytes: &mut Vec<u8>, name: &str) {
        bytes.push(1);
        text(bytes, name);
        bytes.extend([0, 0]);
        for f in [0f32, 1., 1.] {
            bytes.extend(f.to_le_bytes());
        }
    }

    #[test]
    fn compiles_a_bounded_two_frame_sprite() {
        let mut data = b"JMXVEFF 0011".to_vec();
        let word = |n: u32| n.to_le_bytes();
        data.extend(word(0)); // authoring header
        data.extend(word(2));
        data.extend([0; 8]); // variables, first command list
        data.extend(word(1));
        command(&mut data, "StaticEmit");
        for n in [0, 1, 1, 1, 1f32.to_bits()] {
            data.extend(word(n));
        }
        data.extend(word(0));
        command(&mut data, "NormalTimeExtinct");
        data.extend([0; 24]); // update and follow flags
        command(&mut data, "ViewBillboard");
        data.extend([0; 36]);
        data.extend(word(1));
        text(&mut data, "");
        data.extend(word(1));
        text(&mut data, "test.ddj");
        command(&mut data, "RenderPlate");
        data.extend(word(0));
        data.extend(word(1));
        command(&mut data, "SetGraphDiffuse");
        data.extend(word(2));
        data.extend(word(0xffabcdef));
        data.extend(word(0xff102030));
        data.extend(word(0));
        let (template, draws) = parse(&data).unwrap();
        assert_eq!(draws[0].texture, "test.ddj");
        assert!(draws[0].billboard);
        assert_eq!(draws[0].mode, "RenderPlate");
        let mut sim = Sim::new(std::sync::Arc::new(template), 1);
        for color in [0xffabcdef, 0xff102030] {
            sim.begin();
            sim.advance(
                FRAME_SEC,
                &mut ExactGate {
                    below: MAX_PARTICLES,
                },
            );
            assert_eq!(sim.particles().next().unwrap().color, color);
        }
        for len in 0..data.len() {
            assert!(parse(&data[..len]).is_none());
        }
        data[16..20].copy_from_slice(&word(u32::MAX));
        assert!(parse(&data).is_none());
    }
}
