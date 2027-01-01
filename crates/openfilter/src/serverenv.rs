//! The game server's own settings, kept in the filter's file.
//!
//! Some of what an operator customises is decided inside the game server,
//! not on the wire: how fast characters gain experience, how many players
//! fit, how many accounts one address may log in. TrueSRO's server reads
//! those from `TRUESRO_*` environment variables when it starts
//! (`server/README.md`, "cmd/server flags"; `server/internal/rates`).
//!
//! So that an operator has one file to edit, the `[server]` table holds
//! them, and `openfilter server-env` writes them out as an environment file
//! for the server's service or compose stack. **They take effect when the
//! server next starts**: the filter does not reach into a running server.
//!
//! Every value is held to the bounds the server itself applies, so a value
//! the server would quietly clamp or ignore is refused here with the reason.

use crate::config::{ConfigError, ServerSection};

/// A percentage knob the server reads with a floor of 100 and a ceiling of
/// its own (`rates.resolve`: `value / 100`, below 1.0 becomes 1.0, at or
/// above the cap becomes the cap).
struct Ratio {
    key: &'static str,
    env: &'static str,
    /// The server's ceiling, in percent.
    cap: u32,
}

/// The ceiling of every rate, in percent: `rates.MaxRatio` is 1000x
/// (`server/internal/rates/rates.go`).
const RATE_CAP: u32 = 100_000;

const EXP: Ratio = Ratio {
    key: "exp_ratio",
    env: "TRUESRO_EXP_RATIO",
    cap: RATE_CAP,
};
const EXP_PARTY: Ratio = Ratio {
    key: "exp_ratio_party",
    env: "TRUESRO_EXP_RATIO_PARTY",
    cap: RATE_CAP,
};
const SP: Ratio = Ratio {
    key: "sp_ratio",
    env: "TRUESRO_SP_RATIO",
    cap: RATE_CAP,
};
const SP_PARTY: Ratio = Ratio {
    key: "sp_ratio_party",
    env: "TRUESRO_SP_RATIO_PARTY",
    cap: RATE_CAP,
};
const DROP_ITEM: Ratio = Ratio {
    key: "drop_item_ratio",
    env: "TRUESRO_DROP_ITEM_RATIO",
    cap: RATE_CAP,
};
const DROP_GOLD: Ratio = Ratio {
    key: "drop_gold_ratio",
    env: "TRUESRO_DROP_GOLD_AMOUNT_COEF",
    cap: RATE_CAP,
};

/// The server's rules that are a whole number in a range
/// (`server/cmd/server/serverrules.go`, bounds in
/// `server/internal/settings/settings.go`): the key, the variable, the
/// lowest and the highest value.
const RULES: [(&str, &str, u32, u32); 12] = [
    (
        "global_chat_min_level",
        "TRUESRO_GLOBAL_CHAT_MIN_LEVEL",
        0,
        255,
    ),
    ("exchange_min_level", "TRUESRO_EXCHANGE_MIN_LEVEL", 0, 255),
    ("stall_min_level", "TRUESRO_STALL_MIN_LEVEL", 0, 255),
    (
        "party_match_min_level",
        "TRUESRO_PARTY_MATCH_MIN_LEVEL",
        0,
        255,
    ),
    (
        "party_create_min_level",
        "TRUESRO_PARTY_CREATE_MIN_LEVEL",
        0,
        255,
    ),
    (
        "global_chat_delay_secs",
        "TRUESRO_GLOBAL_CHAT_DELAY_SECONDS",
        0,
        86_400,
    ),
    (
        "exchange_delay_secs",
        "TRUESRO_EXCHANGE_DELAY_SECONDS",
        0,
        86_400,
    ),
    ("stall_delay_secs", "TRUESRO_STALL_DELAY_SECONDS", 0, 86_400),
    ("logout_secs", "TRUESRO_LOGOUT_SECONDS", 0, 255),
    ("logout_trade_secs", "TRUESRO_LOGOUT_TRADE_SECONDS", 0, 255),
    ("max_plus", "TRUESRO_MAX_PLUS", 0, 250),
    ("level_cap", "TRUESRO_LEVEL_CAP", 0, 255),
];

fn fail<T>(msg: String) -> Result<T, ConfigError> {
    Err(ConfigError(format!("[server]: {msg}")))
}

fn ratio(
    out: &mut Vec<(String, String)>,
    knob: &Ratio,
    value: Option<u32>,
) -> Result<(), ConfigError> {
    let Some(v) = value else { return Ok(()) };
    if v < 100 {
        return fail(format!(
            "{} = {v}: it is a percentage and the server's floor is 100 (1x); a lower value is read as 100",
            knob.key
        ));
    }
    if v > knob.cap {
        return fail(format!(
            "{} = {v}: TrueSRO's server caps it at {} ({}x); a higher value is read as {}",
            knob.key,
            knob.cap,
            f64::from(knob.cap) / 100.0,
            knob.cap
        ));
    }
    out.push((knob.env.to_string(), v.to_string()));
    Ok(())
}

fn ranged(
    out: &mut Vec<(String, String)>,
    key: &str,
    env: &str,
    value: Option<u32>,
    min: u32,
    max: u32,
) -> Result<(), ConfigError> {
    let Some(v) = value else { return Ok(()) };
    if v < min || v > max {
        return fail(format!("{key} = {v}: the server takes {min}-{max}"));
    }
    out.push((env.to_string(), v.to_string()));
    Ok(())
}

fn flag(out: &mut Vec<(String, String)>, env: &str, value: Option<bool>) {
    if let Some(v) = value {
        out.push((env.to_string(), v.to_string()));
    }
}

/// The `[server]` table as environment variables, sorted by name.
pub fn render(server: &ServerSection) -> Result<Vec<(String, String)>, ConfigError> {
    let mut out: Vec<(String, String)> = Vec::new();
    ratio(&mut out, &EXP, server.exp_ratio)?;
    ratio(&mut out, &EXP_PARTY, server.exp_ratio_party)?;
    ratio(&mut out, &SP, server.sp_ratio)?;
    ratio(&mut out, &SP_PARTY, server.sp_ratio_party)?;
    ratio(&mut out, &DROP_ITEM, server.drop_item_ratio)?;
    ratio(&mut out, &DROP_GOLD, server.drop_gold_ratio)?;
    let rules = [
        server.global_chat_min_level,
        server.exchange_min_level,
        server.stall_min_level,
        server.party_match_min_level,
        server.party_create_min_level,
        server.global_chat_delay_secs,
        server.exchange_delay_secs,
        server.stall_delay_secs,
        server.logout_secs,
        server.logout_trade_secs,
        server.max_plus,
        server.level_cap,
    ];
    for ((key, env, min, max), value) in RULES.into_iter().zip(rules) {
        ranged(&mut out, key, env, value, min, max)?;
    }
    ranged(
        &mut out,
        "max_accounts_per_device",
        "TRUESRO_MAX_ACCOUNTS_PER_DEVICE",
        server.max_accounts_per_device,
        0,
        2_147_483_647,
    )?;
    flag(
        &mut out,
        "TRUESRO_REQUIRE_DEVICE_ID",
        server.require_device_id,
    );
    // Round 907 (`server/cmd/server/bot.go`): a value the server does not
    // know stops it at start, so it is refused here.
    if let Some(policy) = &server.bot_policy {
        if !["allowed", "builtin", "refused"].contains(&policy.as_str()) {
            return fail(format!(
                "bot_policy = {policy:?}: the server takes \"allowed\", \"builtin\" or \"refused\""
            ));
        }
        out.push(("TRUESRO_BOT_POLICY".to_string(), policy.clone()));
    }
    ranged(
        &mut out,
        "max_bots_per_ip",
        "TRUESRO_MAX_BOTS_PER_IP",
        server.max_bots_per_ip,
        0,
        65_535,
    )?;
    ranged(
        &mut out,
        "max_players",
        "TRUESRO_MAX_PLAYERS",
        server.max_players,
        1,
        65_535,
    )?;
    ranged(
        &mut out,
        "max_users_per_ip",
        "TRUESRO_MAX_USERS_PER_IP",
        server.max_users_per_ip,
        0,
        65_535,
    )?;
    ranged(
        &mut out,
        "login_failure_tolerance",
        "TRUESRO_LOGIN_FAILURE_TOLERANCE",
        server.login_failure_tolerance,
        1,
        100,
    )?;
    ranged(
        &mut out,
        "login_failure_block_min",
        "TRUESRO_LOGIN_FAILURE_BLOCK_MIN",
        server.login_failure_block_min,
        0,
        525_600,
    )?;
    ranged(
        &mut out,
        "inventory_size",
        "TRUESRO_INVENTORY_SIZE",
        server.inventory_size,
        1,
        96,
    )?;
    ranged(
        &mut out,
        "starting_silk",
        "TRUESRO_STARTING_SILK",
        server.starting_silk,
        0,
        u32::MAX,
    )?;
    if let Some(accounts) = &server.gm_accounts {
        for name in accounts {
            let ok = !name.is_empty()
                && !name.contains(',')
                && name == name.trim()
                && !name.chars().any(|c| c.is_control());
            if !ok {
                return fail(format!(
                    "gm_accounts: {name:?} is not an account name the server's comma-separated list can hold"
                ));
            }
        }
        out.push(("TRUESRO_GM_ACCOUNTS".to_string(), accounts.join(",")));
    }
    flag(&mut out, "TRUESRO_INSPECTION", server.inspection);
    flag(&mut out, "TRUESRO_PLAYER_KILLING", server.player_killing);
    flag(&mut out, "TRUESRO_TELEPORT_FREE", server.teleport_free);

    for (key, value) in &server.env {
        // A file from before the project's rename has the old prefix; the
        // setting is written out by its present name.
        let key = &match key.strip_prefix("OPENSRO_") {
            Some(rest) => format!("TRUESRO_{rest}"),
            None => key.clone(),
        };
        let name_ok = key.strip_prefix("TRUESRO_").is_some_and(|rest| {
            !rest.is_empty()
                && rest
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        });
        if !name_ok {
            return fail(format!(
                "env: {key:?} is not an TRUESRO_ setting's name (TRUESRO_ then capitals, digits and _)"
            ));
        }
        if value.chars().any(|c| c.is_control()) {
            return fail(format!("env: {key} holds a control character"));
        }
        if out.iter().any(|(k, _)| k == key) {
            return fail(format!(
                "env: {key} is already set by a key of its own in [server]"
            ));
        }
        out.push((key.clone(), value.clone()));
    }
    out.sort();
    Ok(out)
}

/// The variables as an environment file: one `NAME=value` a line, the form
/// a systemd `EnvironmentFile=` and a compose `env_file:` both read.
pub fn env_file(vars: &[(String, String)]) -> String {
    let mut text = String::from(
        "# Written by `openfilter server-env` from the [server] table of the filter's\n\
         # configuration. Edit that table, not this file. The game server reads these\n\
         # when it starts.\n",
    );
    for (key, value) in vars {
        text.push_str(key);
        text.push('=');
        text.push_str(value);
        text.push('\n');
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn section(toml_text: &str) -> ServerSection {
        toml::from_str(toml_text).unwrap()
    }

    fn rendered(toml_text: &str) -> Vec<(String, String)> {
        render(&section(toml_text)).unwrap()
    }

    fn refused(toml_text: &str) -> String {
        render(&section(toml_text)).unwrap_err().0
    }

    #[test]
    fn nothing_set_writes_nothing() {
        assert!(rendered("").is_empty());
    }

    #[test]
    fn writes_the_servers_own_names() {
        let vars = rendered(
            r#"
exp_ratio = 2500
exp_ratio_party = 200
drop_item_ratio = 300
drop_gold_ratio = 150
max_players = 500
max_users_per_ip = 3
login_failure_tolerance = 5
login_failure_block_min = 15
inventory_size = 96
starting_silk = 100
gm_accounts = ["alice", "bob"]
inspection = false
player_killing = true
teleport_free = true

[env]
TRUESRO_MONSTER_AI = "true"
TRUESRO_LOGIN_COPYRIGHT = "(c) My Server"
"#,
        );
        let want = [
            ("TRUESRO_DROP_GOLD_AMOUNT_COEF", "150"),
            ("TRUESRO_DROP_ITEM_RATIO", "300"),
            ("TRUESRO_EXP_RATIO", "2500"),
            ("TRUESRO_EXP_RATIO_PARTY", "200"),
            ("TRUESRO_GM_ACCOUNTS", "alice,bob"),
            ("TRUESRO_INSPECTION", "false"),
            ("TRUESRO_INVENTORY_SIZE", "96"),
            ("TRUESRO_LOGIN_COPYRIGHT", "(c) My Server"),
            ("TRUESRO_LOGIN_FAILURE_BLOCK_MIN", "15"),
            ("TRUESRO_LOGIN_FAILURE_TOLERANCE", "5"),
            ("TRUESRO_MAX_PLAYERS", "500"),
            ("TRUESRO_MAX_USERS_PER_IP", "3"),
            ("TRUESRO_MONSTER_AI", "true"),
            ("TRUESRO_PLAYER_KILLING", "true"),
            ("TRUESRO_STARTING_SILK", "100"),
            ("TRUESRO_TELEPORT_FREE", "true"),
        ];
        let got: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(got, want);
    }

    #[test]
    fn a_rate_the_server_would_clamp_is_refused_with_the_reason() {
        assert!(refused("exp_ratio = 100001").contains("caps it at 100000 (1000x)"));
        assert!(refused("exp_ratio = 99").contains("floor is 100"));
        assert!(refused("exp_ratio_party = 200000").contains("100000"));
        assert!(refused("sp_ratio = 50").contains("sp_ratio"));
        assert!(refused("sp_ratio_party = 100001").contains("sp_ratio_party"));
        assert!(refused("drop_item_ratio = 100001").contains("100000"));
        assert!(refused("drop_gold_ratio = 0").contains("floor"));
        // The bounds themselves are fine.
        assert_eq!(rendered("exp_ratio = 100")[0].1, "100");
        assert_eq!(rendered("drop_item_ratio = 100000")[0].1, "100000");
        assert_eq!(
            rendered("sp_ratio = 300\nsp_ratio_party = 400"),
            [
                ("TRUESRO_SP_RATIO".to_string(), "300".to_string()),
                ("TRUESRO_SP_RATIO_PARTY".to_string(), "400".to_string()),
            ]
        );
    }

    #[test]
    fn writes_the_server_rules_and_holds_them_to_their_ranges() {
        let vars = rendered(
            "global_chat_min_level = 20\nexchange_min_level = 10\nstall_min_level = 15\n\
             party_match_min_level = 5\nparty_create_min_level = 1\nglobal_chat_delay_secs = 30\n\
             exchange_delay_secs = 5\nstall_delay_secs = 60\nlogout_secs = 10\n\
             logout_trade_secs = 90\nmax_plus = 12\nlevel_cap = 110\n\
             max_accounts_per_device = 2\nrequire_device_id = true\n",
        );
        let want = [
            ("TRUESRO_EXCHANGE_DELAY_SECONDS", "5"),
            ("TRUESRO_EXCHANGE_MIN_LEVEL", "10"),
            ("TRUESRO_GLOBAL_CHAT_DELAY_SECONDS", "30"),
            ("TRUESRO_GLOBAL_CHAT_MIN_LEVEL", "20"),
            ("TRUESRO_LEVEL_CAP", "110"),
            ("TRUESRO_LOGOUT_SECONDS", "10"),
            ("TRUESRO_LOGOUT_TRADE_SECONDS", "90"),
            ("TRUESRO_MAX_ACCOUNTS_PER_DEVICE", "2"),
            ("TRUESRO_MAX_PLUS", "12"),
            ("TRUESRO_PARTY_CREATE_MIN_LEVEL", "1"),
            ("TRUESRO_PARTY_MATCH_MIN_LEVEL", "5"),
            ("TRUESRO_REQUIRE_DEVICE_ID", "true"),
            ("TRUESRO_STALL_DELAY_SECONDS", "60"),
            ("TRUESRO_STALL_MIN_LEVEL", "15"),
        ];
        let got: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(got, want);

        assert!(refused("global_chat_min_level = 256").contains("0-255"));
        assert!(refused("stall_delay_secs = 86401").contains("0-86400"));
        assert!(refused("logout_secs = 256").contains("0-255"));
        assert!(refused("max_plus = 251").contains("0-250"));
        assert!(refused("level_cap = 300").contains("0-255"));
        assert!(refused("max_users_per_ip = 65536").contains("0-65535"));
        assert_eq!(rendered("max_plus = 0")[0].1, "0");
    }

    #[test]
    fn writes_the_bot_rules() {
        let vars = rendered("bot_policy = \"builtin\"\nmax_bots_per_ip = 2\n");
        let got: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            got,
            [
                ("TRUESRO_BOT_POLICY", "builtin"),
                ("TRUESRO_MAX_BOTS_PER_IP", "2")
            ]
        );
        assert!(refused("bot_policy = \"none\"").contains("allowed"));
        assert!(refused("max_bots_per_ip = 65536").contains("0-65535"));
    }

    #[test]
    fn holds_the_other_settings_to_the_servers_ranges() {
        assert!(refused("max_players = 0").contains("1-65535"));
        assert!(refused("max_players = 70000").contains("1-65535"));
        assert!(refused("login_failure_tolerance = 0").contains("1-100"));
        assert!(refused("login_failure_tolerance = 101").contains("1-100"));
        assert!(refused("login_failure_block_min = 525601").contains("0-525600"));
        assert!(refused("inventory_size = 97").contains("1-96"));
        assert!(refused("inventory_size = 0").contains("1-96"));
        assert_eq!(rendered("max_users_per_ip = 0")[0].1, "0");
    }

    #[test]
    fn refuses_names_and_values_that_would_break_the_file() {
        assert!(refused("gm_accounts = [\"a,b\"]").contains("gm_accounts"));
        assert!(refused("gm_accounts = [\"\"]").contains("gm_accounts"));
        assert!(refused("gm_accounts = [\" a\"]").contains("gm_accounts"));
        assert!(refused("[env]\nPATH = \"/tmp\"").contains("not an TRUESRO_"));
        assert!(refused("[env]\nTRUESRO_ = \"x\"").contains("not an TRUESRO_"));
        assert!(refused("[env]\nTRUESRO_lower = \"x\"").contains("not an TRUESRO_"));
        assert!(refused("[env]\nTRUESRO_X = \"a\\nB=1\"").contains("control character"));
        assert!(
            refused("exp_ratio = 200\n[env]\nTRUESRO_EXP_RATIO = \"250\"").contains("already set")
        );
    }

    #[test]
    fn a_setting_by_its_old_name_is_written_by_its_new_one() {
        let vars = rendered("[env]\nOPENSRO_MONSTER_AI = \"true\"");
        assert!(vars.contains(&("TRUESRO_MONSTER_AI".to_string(), "true".to_string())));
        assert!(
            refused("exp_ratio = 200\n[env]\nOPENSRO_EXP_RATIO = \"250\"").contains("already set")
        );
        assert!(refused("[env]\nTRUESRO_X = \"1\"\nOPENSRO_X = \"2\"").contains("already set"));
    }

    #[test]
    fn the_file_is_one_assignment_a_line() {
        let vars = rendered("exp_ratio = 200\nmax_players = 300");
        let text = env_file(&vars);
        let lines: Vec<&str> = text.lines().filter(|l| !l.starts_with('#')).collect();
        assert_eq!(lines, ["TRUESRO_EXP_RATIO=200", "TRUESRO_MAX_PLAYERS=300"]);
        assert!(text.ends_with('\n'));
    }
}
