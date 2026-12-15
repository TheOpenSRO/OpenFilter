//! The GM console: which command lines are sent on, and which are noted.
//!
//! OpenSRO's server decides who is a GM and what a command does. These rules
//! are a second lock in front of it, for an operator who wants one: only the
//! accounts named may send a command at all, some commands nobody may send,
//! and some accounts may send only the commands listed for them. A line the
//! rules refuse is dropped: it does not reach the server, and the sender is
//! told nothing.
//!
//! The command is the word OpenSRO's server would take from the line (see
//! [`crate::opensro::gm_command`]).

use crate::opensro::GmCommand;

/// The most accounts `accounts` or one `limited` entry may name.
pub const GM_ACCOUNTS_MAX: usize = 500;
/// The most commands one list may name.
pub const GM_COMMANDS_MAX: usize = 200;
/// The longest command name.
pub const GM_COMMAND_NAME_MAX: usize = 32;

/// Accounts that may send only the commands listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GmLimit {
    /// The accounts, matched without regard to ASCII case.
    pub accounts: Vec<String>,
    /// The commands they may send, as [`command_name`] gives them.
    pub commands: Vec<String>,
}

/// The GM console rules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GmConfig {
    /// Note every command line in an event.
    pub log: bool,
    /// When not empty: only these accounts may send a command.
    pub accounts: Vec<String>,
    /// Commands nobody may send, as [`command_name`] gives them.
    pub blocked_commands: Vec<String>,
    /// Accounts held to a list of commands. An account in several entries
    /// may send the commands of all of them.
    pub limited: Vec<GmLimit>,
}

/// A command's name as the rules hold it: without the leading `/`, in lower
/// case. `None` when what is left is not 1 to [`GM_COMMAND_NAME_MAX`] ASCII
/// letters, digits, `_` or `-`.
pub fn command_name(written: &str) -> Option<String> {
    let name = written.trim();
    let name = name.strip_prefix('/').unwrap_or(name);
    let fits = !name.is_empty()
        && name.len() <= GM_COMMAND_NAME_MAX
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    fits.then(|| name.to_ascii_lowercase())
}

/// Why a command line was not sent on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GmRefusal {
    /// The account is not one that may send commands.
    Account,
    /// The command is blocked, or is not one the account may send.
    Command,
}

impl GmRefusal {
    /// The name used in events.
    pub fn as_str(self) -> &'static str {
        match self {
            GmRefusal::Account => "gm_account",
            GmRefusal::Command => "gm_command",
        }
    }
}

fn names(list: &[String], account: &str) -> bool {
    list.iter().any(|a| a.eq_ignore_ascii_case(account))
}

impl GmConfig {
    /// Checks the rules can mean what they say.
    pub fn validate(&self) -> Result<(), String> {
        let accounts = |what: &str, list: &[String]| {
            if list.len() > GM_ACCOUNTS_MAX {
                return Err(format!("{what} names more than {GM_ACCOUNTS_MAX} accounts"));
            }
            match list.iter().find(|a| a.trim().is_empty() || a.trim() != *a) {
                Some(bad) => Err(format!("{what}: {bad:?} is not an account name")),
                None => Ok(()),
            }
        };
        let commands = |what: &str, list: &[String]| {
            if list.len() > GM_COMMANDS_MAX {
                return Err(format!("{what} names more than {GM_COMMANDS_MAX} commands"));
            }
            match list
                .iter()
                .find(|c| command_name(c).as_deref() != Some(c.as_str()))
            {
                Some(bad) => Err(format!(
                    "{what}: {bad:?} is not a command name (letters, digits, _ and -, in lower case, without the /)"
                )),
                None => Ok(()),
            }
        };
        accounts("accounts", &self.accounts)?;
        commands("blocked_commands", &self.blocked_commands)?;
        for (i, limit) in self.limited.iter().enumerate() {
            let what = format!("limited #{}", i + 1);
            if limit.accounts.is_empty() {
                return Err(format!("{what} names no account"));
            }
            accounts(&format!("{what} accounts"), &limit.accounts)?;
            commands(&format!("{what} commands"), &limit.commands)?;
        }
        Ok(())
    }

    /// Whether any rule can refuse a line.
    pub fn restricts(&self) -> bool {
        !self.accounts.is_empty() || !self.blocked_commands.is_empty() || !self.limited.is_empty()
    }

    /// Whether `command`, sent by `account`, goes on to the server.
    pub fn check(&self, account: Option<&str>, command: &GmCommand) -> Result<(), GmRefusal> {
        if !self.accounts.is_empty() && !account.is_some_and(|a| names(&self.accounts, a)) {
            return Err(GmRefusal::Account);
        }
        let mut limited = false;
        let mut allowed = false;
        // One leading slash more than the server removes makes a word the
        // server does not know; it is matched as the command it resembles.
        let word = command.word.trim_start_matches('/');
        if let Some(account) = account {
            for limit in self.limited.iter().filter(|l| names(&l.accounts, account)) {
                limited = true;
                allowed |= limit.commands.iter().any(|c| c == word);
            }
        }
        if !limited && self.blocked_commands.is_empty() {
            return Ok(());
        }
        // The server lowers the word by Unicode's rules, which this code
        // does not copy letter for letter. A word outside ASCII is no
        // command of the server's that the rules could name, so where a rule
        // goes by the command it is refused rather than guessed at.
        if !word.is_ascii() {
            return Err(GmRefusal::Command);
        }
        if self.blocked_commands.iter().any(|c| c == word) || (limited && !allowed) {
            return Err(GmRefusal::Command);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(word: &str) -> GmCommand {
        GmCommand {
            character: "Nagato".into(),
            line: format!("/{word} 1"),
            word: word.into(),
        }
    }

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn with_no_rule_every_line_goes_on() {
        let cfg = GmConfig::default();
        assert!(!cfg.restricts());
        assert_eq!(cfg.check(None, &line("give")), Ok(()));
        assert_eq!(cfg.check(Some("Pain"), &line("g\u{130}ve")), Ok(()));
    }

    #[test]
    fn only_the_accounts_named_may_send_commands() {
        let cfg = GmConfig {
            accounts: list(&["GM_One"]),
            ..GmConfig::default()
        };
        assert!(cfg.restricts());
        assert_eq!(cfg.check(Some("gm_one"), &line("give")), Ok(()));
        assert_eq!(
            cfg.check(Some("Pain"), &line("give")),
            Err(GmRefusal::Account)
        );
        assert_eq!(cfg.check(None, &line("give")), Err(GmRefusal::Account));
    }

    #[test]
    fn a_blocked_command_is_refused_for_everyone() {
        let cfg = GmConfig {
            blocked_commands: list(&["give", "gold"]),
            ..GmConfig::default()
        };
        assert_eq!(
            cfg.check(Some("GM_One"), &line("give")),
            Err(GmRefusal::Command)
        );
        assert_eq!(cfg.check(Some("GM_One"), &line("heal")), Ok(()));
        // Not the server's command, but not let through as if it were none.
        assert_eq!(
            cfg.check(Some("GM_One"), &line("/give")),
            Err(GmRefusal::Command)
        );
        // A word the server might lower into a blocked one.
        assert_eq!(
            cfg.check(Some("GM_One"), &line("g\u{130}ve")),
            Err(GmRefusal::Command)
        );
    }

    #[test]
    fn a_limited_account_sends_only_its_commands() {
        let cfg = GmConfig {
            limited: vec![
                GmLimit {
                    accounts: list(&["Helper"]),
                    commands: list(&["block", "chatban"]),
                },
                GmLimit {
                    accounts: list(&["helper", "Other"]),
                    commands: list(&["notice"]),
                },
            ],
            ..GmConfig::default()
        };
        assert_eq!(cfg.check(Some("HELPER"), &line("chatban")), Ok(()));
        assert_eq!(cfg.check(Some("Helper"), &line("notice")), Ok(()));
        assert_eq!(
            cfg.check(Some("Helper"), &line("give")),
            Err(GmRefusal::Command)
        );
        assert_eq!(
            cfg.check(Some("Helper"), &line("")),
            Err(GmRefusal::Command)
        );
        assert_eq!(
            cfg.check(Some("Other"), &line("block")),
            Err(GmRefusal::Command)
        );
        // Nobody else is held to a list.
        assert_eq!(cfg.check(Some("GM_One"), &line("give")), Ok(()));
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(command_name(" /Give "), Some("give".into()));
        assert_eq!(command_name("un-chat_ban2"), Some("un-chat_ban2".into()));
        assert_eq!(command_name("/"), None);
        assert_eq!(command_name("give all"), None);
        assert_eq!(command_name(&"x".repeat(GM_COMMAND_NAME_MAX + 1)), None);

        let bad = |cfg: GmConfig| cfg.validate().unwrap_err();
        assert!(bad(GmConfig {
            blocked_commands: list(&["/give"]),
            ..GmConfig::default()
        })
        .contains("blocked_commands"));
        assert!(bad(GmConfig {
            accounts: list(&[" "]),
            ..GmConfig::default()
        })
        .contains("accounts"));
        assert!(bad(GmConfig {
            limited: vec![GmLimit::default()],
            ..GmConfig::default()
        })
        .contains("limited #1"));
        // An account with an empty list may send nothing: that is allowed.
        assert!(GmConfig {
            limited: vec![GmLimit {
                accounts: list(&["Helper"]),
                commands: vec![],
            }],
            ..GmConfig::default()
        }
        .validate()
        .is_ok());
    }
}
