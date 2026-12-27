//! Resolve inspection metadata from the same Media tables as the game.
//! Keep paths private and independent of player data. Only the caller's
//! authenticated icon and model handlers should turn them into files.
//! See OpenSRO docs/protocol/item_tooltip.md and magic_options.md for
//! the reference columns, variance groups and packed option ranges.
use super::{decode, inspect::Library, png};
use axum::body::Bytes;
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::HashMap;

#[derive(Default)]
pub(super) struct Catalog {
    items: HashMap<u32, Item>,
    skills: HashMap<u32, Skill>,
    bodies: HashMap<u32, String>,
    types: HashMap<[u8; 4], String>,
    sets: HashMap<u32, String>,
    strings: HashMap<String, String>,
    magic_ranges: HashMap<u32, HashMap<String, [u16; 2]>>,
    irreparable_bonus: HashMap<u32, u32>,
}

struct Skill {
    code: String,
    name: String,
    description: String,
    icon: String,
}

pub(super) struct Item {
    pub(super) code: String,
    pub(super) org: String,
    pub(super) kind: [u8; 4],
    pub(super) bsr: String,
    pub(super) no_model: bool,
    pub(super) fullset: String,
    pub(super) set_id: u32,
    pub(super) item_class: u32,
    country: u8,
    gender: u8,
    pub(super) param7: i32,
    pub(super) cash: bool,
    name: String,
    plain_name: String,
    description: String,
    icon: String,
    level: u32,
    rarity: u8,
    req_str: u32,
    req_int: u32,
    max_options: Option<u32>,
    masteries: Vec<(&'static str, u32)>,
    attachable: bool,
    stats: Vec<Stat>,
}

fn table(lib: &Library, name: &str) -> Option<String> {
    lib.text("Media", &format!("server_dep/silkroad/textdata/{name}"))
}

// The index is authoritative. Orphaned parts can have outdated rows with
// the same IDs. Older packs without an index use the client's legacy lists.
fn parts(lib: &Library, name: &str, legacy: &[u32]) -> Vec<String> {
    if let Some(index) = table(lib, &format!("{name}.txt")) {
        // Bound even a malformed pack index. Private packs can split
        // tables into hundreds of small chunks plus named extensions.
        return index
            .lines()
            .map(str::trim)
            .filter(|s| {
                s.len() <= 128
                    && !s.contains(['/', '\\', ':', '\0'])
                    && s.to_ascii_lowercase().ends_with(".txt")
            })
            .take(4096)
            .map(str::to_owned)
            .collect();
    }
    if name == "textdataname" {
        return vec![
            "textdata_object.txt".into(),
            "textdata_equip&skill.txt".into(),
        ];
    }
    legacy.iter().map(|n| format!("{name}_{n}.txt")).collect()
}

fn rows(lib: &Library, file: &str, mut visit: impl FnMut(&[&str])) {
    let Some(text) = table(lib, file) else { return };
    let item_table = file.to_ascii_lowercase().starts_with("itemdata");
    let mut cols = Vec::with_capacity(160);
    for line in text.lines().filter(|s| s.len() <= 32768) {
        cols.clear();
        cols.extend(line.split('\t').take(160).map(str::trim));
        if cols.first() == Some(&"1") || (item_table && cols.first() == Some(&"0")) {
            visit(&cols);
        }
    }
}

fn field<'a>(cols: &[&'a str], n: usize) -> &'a str {
    cols.get(n).copied().unwrap_or_default()
}

fn number<T: std::str::FromStr + Default>(cols: &[&str], n: usize) -> T {
    field(cols, n).parse().unwrap_or_default()
}

fn path(token: &str, model: bool) -> String {
    let value = token.trim().replace('\\', "/").to_ascii_lowercase();
    let (prefix, valid) = if model {
        ("res/", value.ends_with(".bsr"))
    } else {
        ("icon/", value.ends_with(".ddj") || value.ends_with(".png"))
    };
    if !valid
        || value.len() > 480
        || value.contains([':', '\0'])
        || value.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return String::new();
    }
    if value.starts_with(prefix) {
        value
    } else {
        format!("{prefix}{value}")
    }
}

// SML2 is a game markup language. Return only text, preserving the game's
// line breaks. It must never be interpreted as HTML by a consuming site.
fn description(value: &str) -> String {
    let mut body = String::new();
    let mut tail = value;
    while let Some((head, tag)) = tail.split_once('<') {
        body.push_str(head);
        let Some((tag, rest)) = tag.split_once('>') else {
            body.push('<');
            tail = tag;
            break;
        };
        if tag.trim_end_matches(['/', ' ']).eq_ignore_ascii_case("br") {
            body.push('\n');
        }
        tail = rest;
    }
    body.push_str(tail);
    body.trim().to_owned()
}

impl Catalog {
    pub(super) fn load(lib: &Library) -> Option<Self> {
        let mut out = Self::default();
        for file in parts(lib, "itemdata", &[5000, 10000, 15000, 20000, 25000, 30000]) {
            rows(lib, &file, |c| {
                if let Some((id, item)) = Item::parse(c) {
                    out.items.insert(id, item);
                }
            });
        }
        if out.items.is_empty() {
            return None;
        }
        for file in parts(
            lib,
            "characterdata",
            &[5000, 10000, 15000, 20000, 25000, 30000],
        ) {
            rows(lib, &file, |c| {
                if c.len() > 52 && c[9] == "1" && c[10] == "1" {
                    let model = path(c[52].split(',').next().unwrap_or_default(), true);
                    if let Ok(id) = c[1].parse() {
                        if !model.is_empty() {
                            out.bodies.insert(id, model);
                        }
                    }
                }
            });
        }
        for file in parts(
            lib,
            "skilldata",
            &[
                1000, 5000, 9000, 10000, 12000, 15000, 22000, 25000, 30000, 35000,
            ],
        ) {
            rows(lib, &file, |c| {
                if c.len() <= 62 {
                    return;
                }
                if let Ok(id) = c[1].parse() {
                    out.skills.insert(
                        id,
                        Skill {
                            code: c[3].into(),
                            name: c[62].into(),
                            description: field(c, 64).into(),
                            icon: path(c[61], false),
                        },
                    );
                }
            });
        }

        let mut groups = HashMap::new();
        rows(lib, "fmncategorytreedata.txt", |c| {
            if c.len() > 4 && c[4] != "0" {
                groups.insert(c[4].to_owned(), c[2].to_owned());
            }
        });
        rows(lib, "fmntidgroupmapdata.txt", |c| {
            if let Some(key) = groups.get(field(c, 1)) {
                out.types
                    .insert(std::array::from_fn(|i| number(c, 2 + i)), key.clone());
            }
        });
        rows(lib, "refsetitemgroup.txt", |c| {
            if c.len() > 4 {
                out.sets.insert(number(c, 1), c[4].to_owned());
            }
        });
        rows(lib, "magicoption.txt", |c| {
            if c.len() < 11 || !c[2].starts_with("MATTR_") {
                return;
            }
            let words: [u32; 3] = std::array::from_fn(|i| number(c, 8 + i));
            let degree = number(c, 4);
            out.magic_ranges
                .entry(degree)
                .or_default()
                .insert(c[2].into(), magic_range(words));
            if c[2] == "MATTR_NOT_REPARABLE" {
                out.irreparable_bonus.insert(degree, words[1]);
            }
        });
        let mut names = parts(lib, "textdataname", &[]);
        names.push("textuisystem.txt".to_owned());
        for file in names {
            rows(lib, &file, |c| {
                if c.len() < 4 || c[1].is_empty() || out.strings.contains_key(c[1]) {
                    return;
                }
                // UiTextTable: English first, then later Latin columns,
                // then earlier ones. Preserve a non-Latin translation if
                // that's all the operator's archive provides.
                let value = c
                    .iter()
                    .skip(8)
                    .chain(c.iter().skip(3))
                    .copied()
                    .find(|s| s.bytes().any(|b| b.is_ascii_alphabetic()))
                    .unwrap_or_else(|| field(c, 8));
                if !matches!(value, "" | "0" | "xxx") {
                    out.strings.insert(c[1].into(), value.into());
                }
            });
        }
        // A partial archive can have the table entry but lack the icon.
        // Resolve each distinct path once without decoding or retaining images.
        let mut files = HashMap::new();
        let items = out.items.values_mut().map(|i| &mut i.icon);
        let skills = out.skills.values_mut().map(|s| &mut s.icon);
        for icon in items.chain(skills).filter(|s| !s.is_empty()) {
            if !*files
                .entry(icon.clone())
                .or_insert_with(|| lib.has("Media", icon))
            {
                icon.clear();
            }
        }
        Some(out)
    }

    pub(super) fn item(&self, id: u32) -> Option<&Item> {
        self.items.get(&id)
    }

    pub(super) fn body(&self, id: u32) -> Option<&str> {
        self.bodies.get(&id).map(String::as_str)
    }

    pub(super) fn icon(&self, lib: &Library, kind: &str, id: u32) -> Option<Bytes> {
        let icon = match kind {
            "item" => &self.item(id)?.icon,
            "skill" => &self.skills.get(&id)?.icon,
            _ => return None,
        };
        if icon.is_empty() {
            return None;
        }
        png(decode(&lib.read("Media", icon)?)?)
    }

    fn text<'a>(&'a self, key: &str, fallback: &'a str) -> &'a str {
        self.strings.get(key).map_or(fallback, String::as_str)
    }

    pub(super) fn info(&self, kind: &str, id: u32) -> Option<Value> {
        match kind {
            "item" => Some(self.item(id)?.info(self)),
            "skill" => {
                let skill = self.skills.get(&id)?;
                Some(
                    json!({"name":self.text(&skill.name, &skill.code), "code":skill.code,
                    "icon":!skill.icon.is_empty(), "description":description(self.text(&skill.description, ""))}),
                )
            }
            _ => None,
        }
    }
}

// MagicOptionTable stores up to three pairs of allowed values. A zero
// half-word terminates the list, including in the middle of a word.
fn magic_range(words: [u32; 3]) -> [u16; 2] {
    let min = (words[0] >> 16) as u16;
    let max = words
        .into_iter()
        .flat_map(|word| [(word >> 16) as u16, word as u16])
        .take_while(|v| *v != 0)
        .last()
        .unwrap_or_default();
    [min, max]
}

fn mastery(code: u32) -> Option<&'static str> {
    Some(match code {
        0x101 => "UIIT_STT_MASTERY_VI",
        0x102 => "UIIT_STT_MASTERY_HEUK",
        0x103 => "UIIT_STT_MASTERY_PA",
        0x111 => "UIIT_STT_MASTERY_HAN",
        0x112 => "UIIT_STT_MASTERY_PUNG",
        0x113 => "UIIT_STT_MASTERY_HWA",
        0x114 => "UIIT_STT_MASTERY_GI",
        0x201 => "UIIT_STT_WARRIOR",
        0x202 => "UIIT_STT_WIZARD",
        0x203 => "UIIT_STT_ROG",
        0x204 => "UIIT_STT_WARLOCK",
        0x205 => "UIIT_STT_BARD",
        0x206 => "UIIT_STT_CLERIC",
        _ => return None,
    })
}

impl Item {
    fn parse(c: &[&str]) -> Option<(u32, Self)> {
        if c.len() <= 54 || c[9] != "3" {
            return None;
        }
        let id = c[1].parse().ok()?;
        let kind = std::array::from_fn(|i| number(c, 9 + i));
        let mut models = c[52]
            .split(',')
            .map(|s| path(s, true))
            .filter(|s| !s.is_empty());
        let level = (32..40)
            .step_by(2)
            .filter(|&n| c[n] == "1")
            .map(|n| number(c, n + 1))
            .max()
            .unwrap_or_default();
        Some((
            id,
            Self {
                code: c[2].into(),
                org: if c[4].eq_ignore_ascii_case("xxx") {
                    String::new()
                } else {
                    c[4].into()
                },
                name: c[5].into(),
                plain_name: if c[3].bytes().all(|b| (32..=126).contains(&b) && b != b'?')
                    && c[3].bytes().any(|b| b.is_ascii_alphabetic())
                    && !c[3].eq_ignore_ascii_case("xxx")
                {
                    c[3].into()
                } else {
                    String::new()
                },
                description: c[6].into(),
                cash: c[7] == "1",
                kind,
                country: number(c, 14),
                rarity: number(c, 15),
                level,
                bsr: models.next().unwrap_or_default(),
                no_model: c[52].trim().eq_ignore_ascii_case("xxx"),
                fullset: models.next().unwrap_or_default(),
                icon: path(
                    c.iter()
                        .find(|s| {
                            s.as_bytes()
                                .last_chunk::<4>()
                                .is_some_and(|ext| ext.eq_ignore_ascii_case(b".ddj"))
                        })
                        .copied()
                        .unwrap_or(c[54]),
                    false,
                ),
                gender: number(c, 58),
                req_str: number(c, 59),
                req_int: number(c, 60),
                item_class: number(c, 61),
                set_id: number(c, 62),
                param7: field(c, 130)
                    .strip_prefix("0x")
                    .or_else(|| field(c, 130).strip_prefix("0X"))
                    .and_then(|s| u32::from_str_radix(s, 16).ok())
                    .map(|n| n as i32)
                    .unwrap_or_else(|| number(c, 130)),
                max_options: field(c, 158).parse().ok(),
                masteries: (32..40)
                    .step_by(2)
                    .filter_map(|i| Some((mastery(number(c, i))?, number(c, i + 1))))
                    .collect(),
                attachable: number::<u32>(c, 159) > 0,
                stats: stats(c, kind),
            },
        ))
    }

    fn info(&self, catalog: &Catalog) -> Value {
        let seal = if matches!(self.rarity, 2 | 6) && self.item_class > 0 {
            match (self.item_class - 1) % 3 {
                0 if self.item_class >= 31 => catalog.text("PARAM_RARE_FIRST2", "Seal of Nova"),
                0 => catalog.text("PARAM_RARE_FIRST", "Seal of Star"),
                1 => catalog.text("PARAM_RARE_SECOND", "Seal of Moon"),
                _ => catalog.text("PARAM_RARE_THIRD", "Seal of Sun"),
            }
        } else {
            ""
        };
        let armor = matches!(self.kind, [3, 1, 1..=3 | 9..=11, _]);
        let equipment = armor || matches!(self.kind, [3, 1, 4, 1 | 2] | [3, 1, 5 | 6 | 12, _]);
        let position = if armor {
            let suffix = ["", "HEAD", "SHOULDER", "BREAST", "LEG", "HAND", "FOOT"]
                .get(self.kind[3] as usize)
                .copied()
                .unwrap_or_default();
            catalog.text(&format!("UIIT_STT_ARMOR_POSITION_{suffix}"), "")
        } else {
            ""
        };
        let avatar = match self.kind {
            [3, 1, 13, n @ 1..=4] => Some(n - 1),
            [3, 1, 14, 1] => Some(4),
            _ => None,
        };
        let req_gender = match self.gender {
            0 => catalog.text("UIO_NEWCHAR_CTL_FEMALE", "Female"),
            1 => catalog.text("UIO_NEWCHAR_CTL_MALE", "Male"),
            _ => "",
        };
        let req_country = match self.country {
            0 => catalog.text("UIO_NEWCHAR_CTL_CHINESE", "Chinese"),
            1 => catalog.text("UIO_NEWCHAR_CTL_EUROPEAN", "European"),
            2 => catalog.text("UIO_NEWCHAR_CTL_ARABIAN", "Arabian"),
            _ => "",
        };
        let req_masteries: Vec<_> = self
            .masteries
            .iter()
            .filter_map(|(key, level)| {
                let name = catalog.strings.get(*key)?;
                Some(format!("{name} Mastery {level}"))
            })
            .collect();
        let attachment = if avatar == Some(1) {
            if self.attachable {
                catalog.text("UIIT_STT_AVATAR_WEAR", "Available")
            } else {
                catalog.text("UIIT_STT_AVATAR_NOT_WEAR", "Unavailable")
            }
        } else {
            ""
        };
        let name_fallback = if self.plain_name.is_empty() {
            &self.code
        } else {
            &self.plain_name
        };
        let avatar_labels = avatar.map(|_| {
            ["DRUA", "DARA", "MDIA", "HPRG", "MPRG"]
                .into_iter()
                .filter_map(|name| {
                    let label = catalog.strings.get(&format!("PARAM_AVATAR_{name}"))?;
                    Some((name, label))
                })
                .collect::<HashMap<_, _>>()
        });
        let degree = self.item_class.div_ceil(3);
        let set = catalog.sets.get(&self.set_id).filter(|_| self.rarity > 2);
        json!({
            "name":catalog.text(&self.name, name_fallback), "code":self.code, "icon":!self.icon.is_empty(),
            "type":catalog.types.get(&self.kind).map_or("", |k| catalog.text(k, "")),
            "seal":seal, "level":self.level, "degree":degree, "position":position,
            "req_str":self.req_str,"req_int":self.req_int, "avatar_slot":avatar,
            "max_options":self.max_options.filter(|_| equipment || matches!(avatar,Some(0..=3))), "equipment":equipment,
            "set_name":set.map_or("", |k| catalog.text(k,"")), "description":description(catalog.text(&self.description,"")),
            "req_gender":req_gender, "req_country":req_country,
            "req_masteries":req_masteries, "attachment":attachment, "avatar_labels":avatar_labels,
            "stats":self.stats,
            "magic_ranges":catalog.magic_ranges.get(&degree).filter(|_| equipment),
            "irreparable_bonus":catalog.irreparable_bonus.get(&degree).filter(|_| equipment),
        })
    }
}

// The same reference columns as ItemTableReader. Keep the ranges here,
// separate from the per-character rolls and bonuses. No private inventory
// rows enter this shared catalog or the icon cache.
#[derive(Serialize)]
struct Stat {
    label: &'static str,
    range: [f32; 2],
    #[serde(skip_serializing_if = "Option::is_none")]
    high: Option<[f32; 2]>,
    group: u8,
    inc: f32,
    format: &'static str,
}

fn stats(c: &[&str], kind: [u8; 4]) -> Vec<Stat> {
    let mut list = Vec::new();
    let value = |i| {
        let n: f32 = number(c, i);
        if n.is_finite() {
            n
        } else {
            0.0
        }
    };
    let pair = |i: usize| [value(i), value(i + 1)];
    let mut add = |label, i, group, inc, format, dual| {
        let range = if format == "distance" {
            [value(i); 2]
        } else {
            pair(i)
        };
        if range != [0.0; 2] {
            list.push(Stat {
                label,
                range,
                high: if dual { Some(pair(i + 2)) } else { None },
                group,
                inc: if inc == 0 { 0.0 } else { value(inc) },
                format,
            });
        }
    };
    match kind {
        [3, 1, 6, _] => {
            add("Phy. atk. pwr.", 95, 4, 99, "int", true);
            add("Mag. atk. pwr.", 100, 5, 104, "int", true);
            add("Durability", 63, 0, 0, "durability", false);
            if value(94) > 0.0 {
                add("Attack distance", 94, 0, 0, "distance", false);
            }
            add("Attack rate", 113, 3, 115, "int", false);
            add("Critical", 116, 6, 0, "int", false);
            add("Phy. reinforce", 105, 1, 0, "reinforce", true);
            add("Mag. reinforce", 109, 2, 0, "reinforce", true);
        }
        [3, 1, 1..=3 | 9..=11, _] | [3, 1, 4, 1 | 2] => {
            let shield = kind[2] == 4;
            add(
                "Phy. def. pwr.",
                65,
                if shield { 4 } else { 3 },
                67,
                "float",
                false,
            );
            add(
                "Mag. def. pwr.",
                76,
                if shield { 5 } else { 4 },
                78,
                "float",
                false,
            );
            add("Durability", 63, 0, 0, "durability", false);
            if shield {
                add("Blocking rate", 74, 3, 0, "int", false);
            } else {
                add("Parry rate", 68, 5, 70, "int", false);
            }
            add("Phy. reinforce", 82, 1, 0, "reinforce", false);
            add("Mag. reinforce", 84, 2, 0, "reinforce", false);
        }
        [3, 1, 5 | 12, _] => {
            add("Phy. absorption", 71, 0, 73, "float", false);
            add("Mag. absorption", 79, 1, 81, "float", false);
        }
        _ => {}
    }
    list
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_weapon() {
        let mut c = ["0"; 160];
        for (n, value) in [
            (1, "29"),
            (2, "TEST"),
            (5, "TOKEN"),
            (9, "3"),
            (10, "1"),
            (11, "6"),
            (15, "2"),
            (32, "1"),
            (33, "90"),
            (52, r"Tools\staff.bsr,xxx,Tools\both.bsr"),
            (54, r"ICON\tools\Staff.ddj"),
            (61, "28"),
            (95, "50"),
            (96, "60"),
            (97, "65"),
            (98, "70"),
            (99, "1.5"),
        ] {
            c[n] = value;
        }
        let mut cat = Catalog::default();
        cat.strings.insert("TOKEN".into(), "Blue staff".into());
        let (id, item) = Item::parse(&c).unwrap();
        assert_eq!(item.bsr, "res/tools/staff.bsr");
        assert_eq!(item.fullset, "res/tools/both.bsr");
        assert_eq!(item.icon, "icon/tools/staff.ddj");
        cat.items.insert(id, item);
        let info = cat.info("item", 29).unwrap();
        assert_eq!(info["name"], "Blue staff");
        assert_eq!(info["level"], 90);
        assert_eq!(info["degree"], 10);
        assert_eq!(info["seal"], "Seal of Star");
        assert_eq!(info["stats"][0]["high"][1], 70.0);
        assert_eq!(info["stats"][0]["group"], 4);
        assert_eq!(info["stats"][0]["inc"], 1.5);
        assert!(cat.info("skill", 29).is_none());
        assert!(cat.info("file", 29).is_none());
    }

    #[test]
    fn icon_only_headgear_is_distinct_from_an_invalid_model_path() {
        let mut c = ["0"; 160];
        c[1] = "73";
        c[9] = "3";
        c[10] = "1";
        c[11] = "1";
        c[12] = "1";
        c[52] = "xxx";
        c[54] = "sample/hat.ddj";
        let (_, hat) = Item::parse(&c).unwrap();
        assert!(hat.no_model);
        assert_eq!(hat.icon, "icon/sample/hat.ddj");
        c[52] = "../missing.bsr";
        let (_, broken) = Item::parse(&c).unwrap();
        assert!(!broken.no_model);
        assert!(broken.bsr.is_empty());
    }

    #[test]
    fn paths_and_descriptions() {
        assert_eq!(path(r"skill\one.ddj", false), "icon/skill/one.ddj");
        for name in [
            "../x.ddj",
            "skill/../private.ddj",
            "/x.ddj",
            "x.bsr",
            "x.ddj:1",
        ] {
            assert!(path(name, false).is_empty());
        }
        assert_eq!(description("<sml2><strong>A</strong><br>B</sml2>"), "A\nB");
    }

    #[test]
    fn avatar_display_does_not_depend_on_storage_slot() {
        let mut c = ["0"; 160];
        c[1] = "10";
        c[2] = "DRESS";
        c[3] = "Sample dress";
        c[4] = "BASE_DRESS";
        c[9] = "3";
        c[10] = "1";
        c[11] = "13";
        c[12] = "2";
        c[14] = "3";
        c[54] = "xxx";
        c[58] = "2";
        c[130] = "0x20";
        c[159] = "1";
        let cat = Catalog::default();
        let (_, dress) = Item::parse(&c).unwrap();
        assert_eq!(dress.org, "BASE_DRESS");
        assert_eq!(dress.param7, 32);
        let info = dress.info(&cat);
        assert_eq!(info["name"], "Sample dress");
        assert_eq!(info["avatar_slot"], 1);
        assert_eq!(info["icon"], false);
        assert_eq!(info["attachment"], "Available");
        assert_eq!(info["req_country"], "");
        assert_eq!(info["req_gender"], "");
        c[11] = "14";
        c[12] = "1";
        assert_eq!(Item::parse(&c).unwrap().1.info(&cat)["avatar_slot"], 4);
    }

    #[test]
    fn option_ranges_end_at_first_zero_half_word() {
        assert_eq!(
            magic_range([5 << 16 | 10, 15 << 16 | 20, 30 << 16 | 60]),
            [5, 60]
        );
        assert_eq!(magic_range([1 << 16 | 2, 3 << 16, 4 << 16 | 5]), [1, 3]);
        assert_eq!(magic_range([0; 3]), [0, 0]);
    }

    #[test]
    fn operator_pack() {
        let Some(root) = std::env::var_os("OPENFILTER_TEST_ASSETS") else {
            return;
        };
        let lib = Library::open(std::path::Path::new(&root)).unwrap();
        let cat = &lib.catalog;
        assert!(!cat.bodies.is_empty());
        for (kind, id) in [
            (
                "item",
                cat.items
                    .iter()
                    .filter(|(_, i)| !i.icon.is_empty())
                    .min_by_key(|(id, _)| *id)
                    .map(|(&id, _)| id),
            ),
            (
                "skill",
                cat.skills
                    .iter()
                    .filter(|(_, i)| !i.icon.is_empty())
                    .min_by_key(|(id, _)| *id)
                    .map(|(&id, _)| id),
            ),
        ] {
            let id = id.expect("archive contains playable icons");
            let info = cat.info(kind, id).unwrap();
            assert_eq!(info["icon"], true);
            let bytes = cat.icon(&lib, kind, id).unwrap();
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
        }
    }
}
