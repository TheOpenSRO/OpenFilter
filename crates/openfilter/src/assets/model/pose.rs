//! Bake the inventory's town-stand frame from the player's actual animation.
//! See TrueSRO Skeleton3DBuilder, CharacterAppearance and SkinnedBsrAssembler.

use super::{resource::Resource, Library};
use std::{array::from_fn, collections::HashMap};
use truesro_native::core::{ban, bms, bsk};

type V = [f32; 3];

#[derive(Clone, Copy)]
pub(super) struct Transform {
    rows: [V; 3],
    origin: V,
}

impl Transform {
    pub const ID: Self = Self {
        rows: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        origin: [0.; 3],
    };

    fn new([x, y, z, w]: [f32; 4], origin: V) -> Option<Self> {
        let norm = x * x + y * y + z * z + w * w;
        if !(0.98..=1.021).contains(&norm) || !origin.iter().all(|n| n.abs() < 10000.) {
            return None;
        }
        let s = 2. / norm;
        Some(Self {
            rows: [
                [
                    1. - s * (y * y + z * z),
                    s * (x * y - z * w),
                    s * (x * z + y * w),
                ],
                [
                    s * (x * y + z * w),
                    1. - s * (x * x + z * z),
                    s * (y * z - x * w),
                ],
                [
                    s * (x * z - y * w),
                    s * (y * z + x * w),
                    1. - s * (x * x + y * y),
                ],
            ],
            origin,
        })
    }

    fn read(bytes: &[u8], pair: usize) -> Option<Self> {
        let start = bytes.len().checked_sub(88)? + pair * 28;
        let mut nums = bytes
            .get(start..)?
            .as_chunks::<4>()
            .0
            .iter()
            .copied()
            .map(f32::from_le_bytes);
        Self::new(
            [nums.next()?, nums.next()?, nums.next()?, nums.next()?],
            [nums.next()?, nums.next()?, nums.next()?],
        )
    }

    fn direction(self, [x, y, z]: V) -> V {
        self.rows.map(|[a, b, c]| x * a + y * b + z * c)
    }

    fn point(self, p: V) -> V {
        let q = self.direction(p);
        from_fn(|i| q[i] + self.origin[i])
    }

    fn compose(self, rhs: Self) -> Self {
        Self {
            rows: from_fn(|i| from_fn(|j| (0..3).map(|k| self.rows[i][k] * rhs.rows[k][j]).sum())),
            origin: self.point(rhs.origin),
        }
    }

    // Only rigid transforms are inverted. Volume is applied afterwards.
    fn inverse(self) -> Self {
        let mut inv = Self {
            rows: from_fn(|i| from_fn(|j| self.rows[j][i])),
            origin: [0.; 3],
        };
        inv.origin = inv.direction(self.origin.map(|n| -n));
        inv
    }
}

pub(super) fn height(scale: u8) -> f32 {
    if scale == 255 {
        1.
    } else {
        [0.94, 0.97, 1., 1.03, 1.06]
            .get((scale & 15) as usize)
            .copied()
            .unwrap_or(0.94)
    }
}

fn volume(name: &str, scale: u8, woman: bool) -> f32 {
    if scale == 255 {
        return 1.;
    }
    let level = match scale >> 4 {
        5..=7 => 4,
        8.. => 0,
        n => n,
    };
    let (lo, hi) = match name {
        "Bip01 Pelvis" => (0.90, if woman { 1.08 } else { 1. }),
        "Bip01 Spine" => (if woman { 0.95 } else { 0.88 }, 1.10),
        "Bip01 Spine1" => (0.95, if woman { 1. } else { 1.11 }),
        "Bip01 L UpperArm" | "Bip01 R UpperArm" => {
            if woman {
                (0.95, 1.15)
            } else {
                (0.92, 1.2)
            }
        }
        "Bip01 L Thigh" | "Bip01 R Thigh" => (0.90, 1.15),
        "Bone01" if woman => (0.80, 1.18),
        _ => return 1.,
    };
    let t = (f32::from(level) - 2.) * 0.5;
    1. + t * if t < 0. { 1. - lo } else { hi - 1. }
}

#[derive(Clone, Copy)]
struct Bone {
    rest: Transform,
    pose: Transform,
}

pub(super) struct Rig {
    bones: HashMap<String, Bone>,
    scale: u8,
    woman: bool,
}

impl Rig {
    pub fn load(lib: &Library, resource: &Resource, scale: u8, woman: bool) -> Option<Self> {
        let data = lib.read("Data", &resource.skeleton)?;
        if data.len() > 512 * 1024 {
            return None;
        }
        let s = bsk::parse(&data).ok()?;
        if s.bone_names.len() > 512 {
            return None;
        }
        let mut keys = HashMap::new();
        if let Some(path) = &resource.idle {
            let bytes = lib.read("Data", path)?;
            if bytes.len() > 4 << 20 {
                return None;
            }
            let clip = ban::parse(&bytes).ok()?;
            let mut first = 0_usize;
            for (name, count) in clip.bone_names.into_iter().zip(clip.key_counts) {
                if count <= 0 {
                    continue;
                }
                let rotation = clip
                    .rotations
                    .get(first * 4..first * 4 + 4)?
                    .try_into()
                    .ok()?;
                keys.insert(name, Transform::new(rotation, *clip.positions.get(first)?)?);
                first += count as usize;
            }
        }

        // A few files omit the root transform. A direct child supplies
        // both its local and world bind, and therefore the missing root.
        let records = |i: usize| {
            s.transforms
                .get(s.offsets[i] as usize..s.offsets[i + 1] as usize)
        };
        let rest = Transform::read(&s.root_transform, 0)
            .or_else(|| {
                let i = s
                    .parent_names
                    .iter()
                    .position(|p| p.is_empty() || *p == s.root_name)?;
                let record = records(i)?;
                Some(Transform::read(record, 1)?.compose(Transform::read(record, 0)?.inverse()))
            })
            .unwrap_or(Transform::ID);
        let pose = keys.get(&s.root_name).copied().unwrap_or(rest);
        let mut bones = HashMap::from([(s.root_name.clone(), Bone { rest, pose })]);
        loop {
            let before = bones.len();
            for (i, name) in s.bone_names.iter().enumerate() {
                if bones.contains_key(name) {
                    continue;
                }
                let p = &s.parent_names[i];
                let Some(parent) = bones.get(if p.is_empty() { &s.root_name } else { p }) else {
                    continue;
                };
                let local = Transform::read(records(i)?, 0)?;
                let rest = parent.rest.compose(local);
                let pose = parent
                    .pose
                    .compose(keys.get(name).copied().unwrap_or(local));
                bones.insert(name.clone(), Bone { rest, pose });
            }
            if bones.len() == before {
                break;
            }
        }
        Some(Self {
            bones,
            scale,
            woman,
        })
    }

    // A weapon's own origin sits at the hand. Cancel only the hand's
    // rest rotation (not its translation) before applying its current pose.
    pub fn socket(&self, name: &str) -> Option<Transform> {
        let b = self.bones.get(name)?;
        Some(b.pose.compose(Transform {
            origin: [0.; 3],
            ..b.rest.inverse()
        }))
    }

    // Column-major WebGL transform. The effect follows the same hand socket,
    // item bone, character height and Z reflection as the baked weapon.
    pub fn holder(
        &self,
        socket: Transform,
        bone: &str,
        height: f32,
        scale: f32,
    ) -> Option<[f32; 16]> {
        let t = socket.compose(self.bones.get(bone)?.pose);
        let mut m = [0.; 16];
        for i in 0..3 {
            let h = if i == 2 { -height } else { height };
            for j in 0..3 {
                m[4 * j + i] = t.rows[i][j] * h * scale;
            }
            m[12 + i] = t.origin[i] * h;
        }
        m[15] = 1.;
        m.iter().all(|v| v.abs() < 10000.).then_some(m)
    }

    fn influence(&self, name: &str) -> Transform {
        let Some(b) = self.bones.get(name) else {
            return Transform::ID;
        };
        let mut bind = b.rest.inverse();
        let f = volume(name, self.scale, self.woman);
        for axis in 1..3 {
            bind.rows[axis] = bind.rows[axis].map(|v| v * f);
            bind.origin[axis] *= f;
        }
        b.pose.compose(bind)
    }

    pub fn bake(&self, mesh: &mut bms::Mesh, socket: Transform, height: f32) -> Option<()> {
        let mut palette: Vec<_> = mesh
            .bone_names
            .iter()
            .map(|name| socket.compose(self.influence(name)))
            .collect();
        palette.push(socket); // TrueSRO's object-space sentinel
        let skin = mesh
            .skin
            .as_ref()
            .map(|s| bms::skin_arrays(s, mesh.bone_names.len() as i32));
        for (i, (p, n)) in mesh.positions.iter_mut().zip(&mut mesh.normals).enumerate() {
            if let Some((bones, weights)) = &skin {
                let k = 4 * i;
                let a = *palette.get(*bones.get(k)? as usize)?;
                let b = *palette.get(*bones.get(k + 1)? as usize)?;
                let blend = |u: V, v: V| from_fn(|j| u[j] * weights[k] + v[j] * weights[k + 1]);
                *p = blend(a.point(*p), b.point(*p));
                *n = blend(a.direction(*n), b.direction(*n));
            } else {
                *p = socket.point(*p);
                *n = socket.direction(*n);
            }
            // The game's inventory viewport mirrors Direct3D's forward axis.
            p[2] = -p[2];
            n[2] = -n[2];
            *p = p.map(|x| x * height);
            if !p.iter().chain(n.iter()).all(|x| x.abs() < 10000.) {
                return None;
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blends_two_bones_then_mirrors_the_viewport() {
        let mut mesh = bms::Mesh {
            positions: vec![[0., 1., 2.]],
            normals: vec![[0., 0., 1.]],
            bone_names: vec!["left".into(), "right".into()],
            skin: Some(bms::Skin {
                bone0: vec![0],
                bone1: vec![1],
                weight0: vec![0.25],
                weight1: vec![0.75],
            }),
            ..bms::Mesh::default()
        };
        let bone = |x| Bone {
            rest: Transform::ID,
            pose: Transform {
                origin: [x, 0., 0.],
                ..Transform::ID
            },
        };
        let rig = Rig {
            bones: HashMap::from([("left".into(), bone(-2.)), ("right".into(), bone(2.))]),
            scale: 0x22,
            woman: false,
        };
        rig.bake(&mut mesh, Transform::ID, 1.).unwrap();
        assert_eq!(mesh.positions, [[1., 1., -2.]]);
        assert_eq!(mesh.normals, [[0., 0., -1.]]);
    }

    #[test]
    fn hand_socket_cancels_rotation_but_keeps_position() {
        let rest = Transform::new([0., 0., 1., 0.], [3., 1., -2.]).unwrap();
        let pose = Transform {
            origin: [4., 2., -1.],
            ..rest
        };
        let rig = Rig {
            bones: HashMap::from([("hand".to_owned(), Bone { rest, pose })]),
            scale: 0x22,
            woman: false,
        };
        let vertex = [1., 2., 3.];
        assert_eq!(rig.socket("hand").unwrap().point(vertex), [5., 4., 2.]);
        assert_eq!(rig.influence("hand").point(vertex), [2., 3., 4.]);
        assert_eq!(rig.influence("absent").point(vertex), vertex);
        let at = rig.holder(Transform::ID, "hand", 2., 1.5).unwrap();
        assert_eq!(&at[12..], [8., 4., 2., 1.]);
        assert_eq!([at[0], at[5], at[10]], [-3., -3., -3.]);
        assert!(rig.holder(Transform::ID, "absent", 1., 1.).is_none());
    }

    #[test]
    fn packed_scale_changes_height_and_volume_independently() {
        assert_eq!(height(0x42), 1.);
        assert_eq!(height(0x24), 1.06);
        assert_eq!(volume("Bone01", 0x42, true), 1.18);
        assert_eq!(volume("Bone01", 0x42, false), 1.);
        assert_eq!(volume("Bip01 Spine", 255, false), 1.);
    }
}
