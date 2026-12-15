//! Changing the configuration file from the API: one setting at a time, in
//! place, so that the file stays the operator's own: its comments, its order
//! and everything not asked about are left exactly as they were.
//!
//! Only the settings named in [`EDITABLE`] can be changed this way: limits
//! and rules that a reload applies at once. What decides who may reach the
//! filter or the machine (listeners, the API's tokens and addresses, files
//! and folders, the control API, alerts) is changed by hand in the file and
//! nowhere else, so that a token for the panel is never a way to widen its
//! own reach.
//!
//! This module only rewrites text. Whether the result is a configuration the
//! filter accepts is decided by the same checks a reload runs, on the result,
//! before the file is replaced.

use serde_json::Value;
use toml_edit::{Array, DocumentMut, InlineTable, Item, Table, Value as Toml};

/// The settings the API may change, as `section.key`.
pub const EDITABLE: [&str; 40] = [
    "gate.max_connections",
    "gate.max_per_ip",
    "gate.shared",
    "gate.shared_max_per_ip",
    "gate.connect_rate",
    "gate.allow",
    "gate.deny",
    "session.max_payload",
    "session.frames",
    "session.bytes",
    "session.on_rate",
    "session.unlisted",
    "session.pre_login_max_frames",
    "session.pre_login_timeout_secs",
    "session.idle_timeout_secs",
    "session.strict_login",
    "strikes.limit",
    "strikes.window_secs",
    "strikes.ban_secs",
    "accounts.max_sessions",
    "accounts.max_per_ip",
    "accounts.shared_max_per_ip",
    "accounts.maintenance_accounts",
    "accounts.login_failures",
    "chat.log",
    "chat.log_private",
    "chat.blocked_words",
    "chat.max_chars",
    "chat.repeat",
    "chat.block_links",
    "chat.allowed_links",
    "gm.log",
    "gm.accounts",
    "gm.blocked_commands",
    "silk_per_hour.amount",
    "silk_per_hour.balance",
    "silk_per_hour.every_minutes",
    "silk_per_hour.min_level",
    "silk_per_hour.one_per",
    "silk_per_hour.bots",
];

/// Whole tables that may be taken out (never set as one): doing so turns the
/// rule off.
pub const REMOVABLE: [&str; 1] = ["strikes"];

/// The most entries a list set through the API may have.
const MAX_LIST: usize = 2_000;

fn scalar(value: &Value) -> Result<Toml, String> {
    match value {
        Value::Bool(b) => Ok(Toml::from(*b)),
        Value::String(s) => Ok(Toml::from(s.as_str())),
        Value::Number(n) => match (n.as_i64(), n.as_f64()) {
            (Some(i), _) => Ok(Toml::from(i)),
            (None, Some(f)) if f.is_finite() => Ok(Toml::from(f)),
            _ => Err(format!("{n} is not a number a setting can hold")),
        },
        _ => Err("a value inside a list or a group must be a number, a word or yes/no".to_string()),
    }
}

/// A JSON value as the TOML value that is written for it.
fn to_toml(value: &Value) -> Result<Toml, String> {
    match value {
        Value::Array(items) => {
            if items.len() > MAX_LIST {
                return Err(format!("a list of more than {MAX_LIST} entries"));
            }
            let mut array = Array::new();
            for item in items {
                array.push(scalar(item)?);
            }
            Ok(Toml::Array(array))
        }
        Value::Object(fields) => {
            let mut table = InlineTable::new();
            for (key, field) in fields {
                table.insert(key, scalar(field)?);
            }
            Ok(Toml::InlineTable(table))
        }
        Value::Null => Err("null: name the setting under \"unset\" to take it out".to_string()),
        other => scalar(other),
    }
}

/// The section's table, made if the file has none.
fn section<'a>(doc: &'a mut DocumentMut, name: &str) -> Result<&'a mut Table, String> {
    let root = doc.as_table_mut();
    if root.get(name).is_none() {
        root.insert(name, Item::Table(Table::new()));
    }
    root.get_mut(name)
        .and_then(Item::as_table_mut)
        .ok_or_else(|| format!("[{name}] is not written as a table in the file: change it by hand"))
}

/// The configuration text with `set` written into it and `unset` taken out.
/// `Err` says which change cannot be made; the text is then not to be used.
pub fn apply(
    text: &str,
    set: &serde_json::Map<String, Value>,
    unset: &[String],
) -> Result<String, String> {
    let mut doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| format!("the file is not valid TOML: {e}"))?;
    for (name, value) in set {
        if !EDITABLE.contains(&name.as_str()) {
            return Err(format!("{name} cannot be changed from here"));
        }
        let (table, key) = name.split_once('.').expect("every editable name has a dot");
        let mut new = to_toml(value).map_err(|why| format!("{name}: {why}"))?;
        let table = section(&mut doc, table)?;
        // A comment written after the old value stays after the new one.
        if let Some(old) = table.get(key).and_then(Item::as_value) {
            *new.decor_mut() = old.decor().clone();
        }
        table.insert(key, Item::Value(new));
    }
    for name in unset {
        if REMOVABLE.contains(&name.as_str()) {
            doc.as_table_mut().remove(name);
            continue;
        }
        if !EDITABLE.contains(&name.as_str()) {
            return Err(format!("{name} cannot be changed from here"));
        }
        let (table, key) = name.split_once('.').expect("every editable name has a dot");
        if let Some(table) = doc
            .as_table_mut()
            .get_mut(table)
            .and_then(Item::as_table_mut)
        {
            table.remove(key);
        }
    }
    Ok(doc.to_string())
}

/// What was asked, in a line for the audit trail (cut at 300 characters).
pub fn describe(set: &serde_json::Map<String, Value>, unset: &[String]) -> String {
    let mut parts: Vec<String> = set.iter().map(|(k, v)| format!("{k} = {v}")).collect();
    parts.extend(unset.iter().map(|k| format!("{k} removed")));
    let text = parts.join(", ");
    match text.char_indices().nth(300) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FILE: &str = "# My server.\n\
[gate]\n\
max_per_ip = 8      # a household\n\
# The office.\n\
allow = [\"203.0.113.10\"]\n\
\n\
[accounts]\n\
max_sessions = 1\n\
\n\
[accounts.login_failures]\n\
limit = 20\n\
window_secs = 600\n\
ban_secs = 900\n\
\n\
[strikes]\n\
limit = 10\n\
window_secs = 60\n\
\n\
[[admin.token]]\n\
name = \"owner\"\n";

    fn set(changes: Value) -> Result<String, String> {
        apply(FILE, changes.as_object().unwrap(), &[])
    }

    #[test]
    fn changes_one_setting_and_leaves_the_rest_of_the_file_alone() {
        let out = set(json!({"gate.max_per_ip": 12})).unwrap();
        assert_eq!(
            out,
            FILE.replace(
                "max_per_ip = 8      # a household",
                "max_per_ip = 12      # a household"
            )
        );
    }

    #[test]
    fn writes_lists_groups_and_new_sections() {
        let out = set(json!({
            "gate.deny": ["198.51.100.0/24", "2001:db8::/32"],
            "gate.connect_rate": {"burst": 20, "per_second": 0.5},
            "chat.blocked_words": ["cheap gold"],
            "chat.log": true,
            "accounts.login_failures": {"limit": 5, "window_secs": 60, "ban_secs": 0},
        }))
        .unwrap();
        let read: toml::Value = toml::from_str(&out).unwrap();
        assert_eq!(read["gate"]["deny"][1].as_str(), Some("2001:db8::/32"));
        assert_eq!(
            read["gate"]["connect_rate"]["per_second"].as_float(),
            Some(0.5)
        );
        assert_eq!(read["gate"]["connect_rate"]["burst"].as_integer(), Some(20));
        // A section the file did not have is added.
        assert_eq!(
            read["chat"]["blocked_words"][0].as_str(),
            Some("cheap gold")
        );
        assert_eq!(read["chat"]["log"].as_bool(), Some(true));
        // A group written as a table of its own is replaced whole.
        assert_eq!(
            read["accounts"]["login_failures"]["limit"].as_integer(),
            Some(5)
        );
        assert_eq!(out.matches("login_failures").count(), 1);
        // What was not asked about is as it was.
        assert!(out.starts_with(
            "# My server.\n[gate]\nmax_per_ip = 8      # a household\n# The office.\n"
        ));
        assert_eq!(read["admin"]["token"][0]["name"].as_str(), Some("owner"));
    }

    #[test]
    fn takes_a_setting_or_a_removable_rule_out() {
        let out = apply(
            FILE,
            &serde_json::Map::new(),
            &[
                "gate.allow".to_string(),
                "strikes".to_string(),
                "chat.max_chars".to_string(),
            ],
        )
        .unwrap();
        let read: toml::Value = toml::from_str(&out).unwrap();
        assert!(read["gate"].get("allow").is_none());
        assert!(read.get("strikes").is_none());
        assert_eq!(read["gate"]["max_per_ip"].as_integer(), Some(8));
    }

    #[test]
    fn only_what_is_listed_can_be_changed() {
        for name in [
            "admin.allow",
            "admin.listen",
            "admin.token",
            "control.url",
            "state.dir",
            "log.events_file",
            "gate.deny_files",
            "listener",
            "nonsense",
            "gate",
        ] {
            let mut changes = serde_json::Map::new();
            changes.insert(name.to_string(), json!("x"));
            let err = apply(FILE, &changes, &[]).unwrap_err();
            assert!(err.contains("cannot be changed from here"), "{name}: {err}");
            let err = apply(FILE, &serde_json::Map::new(), &[name.to_string()]).unwrap_err();
            assert!(err.contains("cannot be changed from here"), "{name}: {err}");
        }
        assert!(set(json!({"gate.max_per_ip": null}))
            .unwrap_err()
            .contains("unset"));
        assert!(set(json!({"gate.allow": [["nested"]]})).is_err());
        assert!(set(json!({"gate.connect_rate": {"burst": {"deep": 1}}})).is_err());
        assert!(apply("not = [valid", &serde_json::Map::new(), &[]).is_err());
    }

    #[test]
    fn says_what_was_asked_in_a_line() {
        let changes = json!({"gate.max_per_ip": 12, "chat.blocked_words": ["a", "b"]});
        assert_eq!(
            describe(changes.as_object().unwrap(), &["strikes".to_string()]),
            "chat.blocked_words = [\"a\",\"b\"], gate.max_per_ip = 12, strikes removed"
        );
    }
}
