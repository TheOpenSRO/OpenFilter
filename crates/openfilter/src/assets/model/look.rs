//! Select only visible models. OpenSRO's character_look.md,
//! AVATAR_RESEARCH.md and CharacterAppearance define the slot order,
//! overlap groups, default clothes and weapon-specific variants.

use super::{glow, wardrobe::Item, Library, Value};
use std::collections::HashMap;

#[derive(Default, Clone, Copy)]
struct Mask {
    slots: u32,
    overlap: u32,
    group: u32,
    priority: u32,
}

struct Table<'a> {
    items: HashMap<(u32, i32), Mask>,
    extra: HashMap<&'a str, &'a str>,
    defaults: HashMap<u32, &'a str>,
}

fn number(s: &str) -> u32 {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u32::from_str_radix(hex, 16).unwrap_or_default()
    } else {
        s.parse().unwrap_or_default()
    }
}

impl<'a> Table<'a> {
    fn read(text: &'a str, woman: bool) -> Option<Self> {
        let mut t = Self {
            items: HashMap::new(),
            extra: HashMap::new(),
            defaults: HashMap::new(),
        };
        if text.len() > 2 << 20 {
            return None;
        }
        for line in text.lines() {
            let c: Vec<_> = line.split('\t').take(21).map(str::trim).collect();
            if c.len() < 21 || c[0] != "1" {
                continue;
            }
            let word = number(c[5]);
            match c[3] {
                "1" | "2" => {
                    let param = if c[3] == "2" { number(c[6]) as i32 } else { 0 };
                    t.items.entry((word, param)).or_insert(Mask {
                        slots: number(c[13]),
                        overlap: number(c[14]),
                        group: number(c[15]),
                        priority: number(c[16]),
                    });
                }
                "4" => {
                    if let Some(&path) = c[19..].iter().find(|p| p.ends_with(".bsr")) {
                        t.extra.entry(c[9]).or_insert(path);
                    }
                }
                "6" => {
                    t.defaults.insert(word, c[19 + usize::from(woman)]);
                }
                _ => (),
            }
        }
        (!t.items.is_empty() && !t.defaults.is_empty()).then_some(t)
    }
}

fn slot(kind: [u8; 4]) -> Option<usize> {
    match kind {
        [3, 1, 1..=3 | 9..=11, k @ 1..=6] => Some([0, 2, 1, 4, 3, 5][usize::from(k) - 1]),
        [3, 1, 6, _] => Some(6),
        [3, 1, 4, 1 | 2] => Some(7),
        [3, 1, 7, _] => Some(8),
        [3, 1, 13, _] => Some(9),
        _ => None,
    }
}

fn weapon_group(kind: u8, europe: bool) -> &'static str {
    match kind {
        16 if europe => "onehand_sword",
        2 | 3 | 16 => "sword",
        4 | 5 => "spear",
        6 | 12 => "bow",
        7 => "onehand_sword",
        8 => "twohand_sword",
        9 => "dual_axe",
        10 | 15 => "onehand_staff",
        11 => "twohand_staff",
        13 => "dagger",
        14 => "harf",
        _ => "default",
    }
}

#[derive(Default)]
struct Coverage {
    occupied: u32,
    groups: HashMap<u32, u32>,
}

impl Coverage {
    fn accept(&mut self, m: Mask) -> bool {
        let mut conflict = self.occupied;
        for (&group, &overlap) in &self.groups {
            if group != m.group {
                conflict |= overlap;
            }
        }
        if conflict & m.slots != 0
            && (m.group == 0
                || conflict & m.slots & !m.overlap != 0
                || !self.groups.contains_key(&m.group))
        {
            return false;
        }
        self.occupied |= m.slots & !m.overlap;
        self.groups.entry(m.group).or_insert(m.overlap);
        true
    }
}

pub(super) struct Look {
    pub group: &'static str,
    pub paths: Vec<String>,
    pub hide_hair: bool,
    pub effects: HashMap<String, glow::Row>,
}

impl Look {
    pub fn resolve(lib: &Library, items: &Value, woman: bool, europe: bool) -> Option<Self> {
        let text = lib.text(
            "Media",
            "server_dep/silkroad/textdata/charactervisualchange.txt",
        )?;
        let table = Table::read(&text, woman)?;
        let mut gear: [Option<&Item>; 9] = [None; 9];
        let mut avatars = Vec::new();
        let mut effects = HashMap::new();
        let mut table_glow = None;
        for category in ["equipment", "job_slot", "avatar"] {
            let Some(list) = items[category].as_array() else {
                continue;
            };
            if list.len() > 32 {
                return None;
            }
            for row in list {
                let id = row["model_item_id"]
                    .as_u64()
                    .filter(|&id| id != 0)
                    .or_else(|| row["ref_id"].as_u64())?;
                if id == 0 {
                    continue;
                }
                let item = lib.catalog.item(id.try_into().ok()?)?;
                if let Some(i) = slot(item.kind) {
                    if matches!(i, 6 | 7) {
                        let plus = row["plus"]
                            .as_u64()
                            .unwrap_or(0)
                            .saturating_add(row["adv_plus"].as_u64().unwrap_or(0))
                            as u8;
                        if plus != 0 {
                            let own = row["ref_id"]
                                .as_u64()
                                .and_then(|id| lib.catalog.item(id.try_into().ok()?));
                            if let Some(effect) = table_glow
                                .get_or_insert_with(|| glow::Table::load(lib))
                                .as_ref()
                                .and_then(|g| g.find(item, own, plus))
                            {
                                effects.insert(i, effect);
                            }
                        }
                    }
                    if i == 9 {
                        avatars.push(item);
                    } else {
                        gear[i] = Some(item);
                    }
                }
            }
        }
        let mut out = Self {
            group: weapon_group(gear[6].map_or(0, |i| i.kind[3]), europe),
            paths: Vec::new(),
            hide_hair: false,
            effects: HashMap::new(),
        };
        // Armour sets cover all six distinct armour slots. SetItemFx only
        // switches to the secondary mesh while the entire suit is equipped.
        let full = gear[0]
            .map(|i| i.set_id)
            .filter(|&id| id != 0 && gear[..6].iter().all(|i| i.is_some_and(|x| x.set_id == id)));
        let mut wears = Vec::new();
        for item in gear.iter().flatten().copied().chain(avatars) {
            let [_, _, class, sub] = item.kind;
            let word = 0x2c | (u32::from(class) << 7) | (u32::from(sub) << 11);
            let key = (
                word | u32::from(item.cash),
                if class == 13 { item.param7 } else { 0 },
            );
            let mask = match table.items.get(&key) {
                Some(&m) => m,
                None if class == 13 => continue,
                None => Mask {
                    priority: 250,
                    ..Mask::default()
                },
            };
            wears.push((mask, item, word));
        }
        wears.sort_by_key(|(m, _, _)| m.priority);
        let mut coverage = Coverage::default();
        let mut covered = 0;
        let mut armour = None;
        for (mask, item, word) in wears {
            if !coverage.accept(mask) {
                continue;
            }
            let [_, _, class, sub] = item.kind;
            let i = slot(item.kind)?;
            let path = if i < 6 && full == Some(item.set_id) && !item.fullset.is_empty() {
                &item.fullset
            } else {
                &item.bsr
            };
            if i < 6 && armour.is_none_or(|(s, _)| i < s) {
                armour = Some((i, matches!(class, 2 | 3 | 10 | 11)));
            }
            if i == 9 {
                covered |= mask.slots;
                out.hide_hair |= mask.slots & !mask.overlap & 0x0800 != 0;
                if let Some(&extra) = table
                    .extra
                    .get(item.code.as_str())
                    .filter(|&&extra| extra != path)
                {
                    out.paths.push(extra.to_owned());
                }
            } else if let Some(m) = table.items.get(&(word, 0)) {
                covered |= m.slots;
            }
            // Some helmets have an icon but explicitly specify no worn
            // model. As in CharacterAppearance.item_models, keep the slot
            // and visual priority while leaving the body mesh untouched.
            if item.no_model {
                continue;
            }
            let base = path.strip_suffix(".bsr")?;
            let start = out.paths.len();
            match (class, sub) {
                (6, 9 | 13) => {
                    out.paths.push(format!("{base}_l.bsr"));
                    out.paths.push(format!("{base}_r.bsr"));
                }
                (6, 14) if woman => out.paths.push(format!("{base}_f.bsr")),
                _ => out.paths.push(path.clone()),
            }
            if let Some(effect) = effects.get(&i) {
                for path in &out.paths[start..] {
                    out.effects.insert(path.clone(), effect.clone());
                }
            }
        }
        // DefaultWear prevents an uncovered chest or legs, even on a bare
        // character. Never substitute an unclothed model if assets are absent.
        let heavy = armour.is_some_and(|(_, v)| v);
        let base = 0x2c | (if europe { 0x400 } else { 0 }) | (if heavy { 0x100 } else { 0x80 });
        for (mask, sub) in [(0x02, 3), (0x10, 4)] {
            if covered & mask == 0 {
                out.paths
                    .push(table.defaults.get(&(base | (sub << 11)))?.to_string());
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dress_and_hat_share_their_group_but_hide_armour() {
        let mut seen = Coverage::default();
        let dress = Mask {
            slots: 0x23e,
            overlap: 0x200,
            group: 1,
            priority: 70,
        };
        assert!(seen.accept(dress));
        assert!(seen.accept(Mask {
            slots: 0xa01,
            ..dress
        }));
        assert!(!seen.accept(Mask {
            slots: 2,
            ..Mask::default()
        }));
        assert!(seen.accept(Mask {
            slots: 0x40,
            ..Mask::default()
        }));
        assert!(!seen.accept(Mask {
            slots: 0x200,
            group: 2,
            ..dress
        }));
    }

    #[test]
    fn weapon_subtype_drives_idle_and_ammunition_is_invisible() {
        assert_eq!(slot([3, 1, 4, 3]), None);
        assert_eq!(slot([3, 1, 4, 1]), Some(7));
        assert_eq!(weapon_group(13, true), "dagger");
        assert_eq!(weapon_group(16, false), "sword");
        assert_eq!(weapon_group(16, true), "onehand_sword");
    }
}
