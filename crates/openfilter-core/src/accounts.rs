//! Rules that go by the account a connection logs in as: account bans, the
//! addresses an account may log in from, and how many logins an account or
//! an address may hold at once.
//!
//! The filter learns an account's name from the login the client sends
//! (`opensro::login_username`, `opensro::gateway_login_username`). A rule is
//! applied before that login is sent on, so the server never sees a login
//! the filter refuses.
//!
//! Names are compared without regard to ASCII case. OpenSRO's account store
//! matches a name exactly (`server/internal/account/sqlstore.go`), so two
//! accounts whose names differ only in case are one account to these rules:
//! a ban on one covers the other. That is the safe side for a ban.

use std::collections::{HashMap, VecDeque};
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use crate::net::{any_contains, canonical, Cidr};

/// The longest account name a rule or a ban may carry, in characters.
pub const ACCOUNT_NAME_MAX: usize = 64;

/// The form of a name the rules compare: ASCII letters lower-cased.
pub fn account_key(name: &str) -> String {
    name.to_ascii_lowercase()
}

/// Why `name` cannot be used in a rule or a ban (`None` when it can).
pub fn account_name_problem(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("an account name is empty".to_string());
    }
    if name.chars().count() > ACCOUNT_NAME_MAX {
        return Some(format!(
            "an account name is longer than {ACCOUNT_NAME_MAX} characters"
        ));
    }
    if name.chars().any(|c| c.is_control()) {
        return Some("an account name holds a control character".to_string());
    }
    None
}

/// Accounts that may log in only from the addresses named: a GM's account
/// and the office's address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Restriction {
    /// The accounts.
    pub accounts: Vec<String>,
    /// The addresses they may log in from.
    pub allow: Vec<Cidr>,
}

/// What is done about an address whose logins keep being refused for a wrong
/// password.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FailurePolicy {
    /// Wrong passwords that ban the address.
    pub limit: u32,
    /// How long a wrong password counts, in seconds.
    pub window_secs: u64,
    /// How long the address is banned, in seconds.
    pub ban_secs: u64,
}

/// The account rules.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountsConfig {
    /// Connections one account may be logged in on at once (0: no limit).
    pub max_sessions: u32,
    /// Different accounts that may be logged in from one address at once
    /// (0: no limit).
    pub max_per_ip: u32,
    /// Addresses many players share, as the gate has them: held to
    /// `shared_max_per_ip` instead of `max_per_ip`.
    pub shared: Vec<Cidr>,
    /// Different accounts that may be logged in from one shared address at
    /// once (0: no limit).
    pub shared_max_per_ip: u32,
    /// Accounts tied to addresses.
    pub restricted: Vec<Restriction>,
    /// The rule for wrong passwords (`None`: they are not counted).
    pub login_failures: Option<FailurePolicy>,
    /// The accounts that may still log in while the filter is in
    /// maintenance: the staff.
    pub maintenance_accounts: Vec<String>,
}

/// Maintenance: while it is on, the filter refuses every login but the
/// staff's, with the answer OpenSRO's server gives when it is under
/// inspection.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Maintenance {
    /// Who turned it on: an operator's token name.
    pub by: String,
    /// When, in Unix seconds.
    pub since_unix: u64,
    /// A note for the other operators. Players are not shown it.
    pub note: String,
}

impl AccountsConfig {
    /// Why these rules cannot be used (`Ok` when they can).
    pub fn validate(&self) -> Result<(), String> {
        let mut seen: Vec<String> = Vec::new();
        for r in &self.restricted {
            if r.accounts.is_empty() {
                return Err("restricted: a rule names no account".to_string());
            }
            if r.allow.is_empty() {
                return Err(format!(
                    "restricted: {:?} may log in from no address at all; to keep an account out, ban it",
                    r.accounts[0]
                ));
            }
            for name in &r.accounts {
                if let Some(why) = account_name_problem(name) {
                    return Err(format!("restricted: {why}"));
                }
                let key = account_key(name);
                if seen.contains(&key) {
                    return Err(format!(
                        "restricted: {name:?} is in two rules; an account has one"
                    ));
                }
                seen.push(key);
            }
        }
        for name in &self.maintenance_accounts {
            if let Some(why) = account_name_problem(name) {
                return Err(format!("maintenance_accounts: {why}"));
            }
        }
        if let Some(f) = &self.login_failures {
            if f.limit == 0 {
                return Err("login failures: limit must be at least 1".to_string());
            }
            if f.window_secs == 0 || f.ban_secs == 0 {
                return Err("login failures: window_secs and ban_secs must be above 0".to_string());
            }
        }
        Ok(())
    }
}

/// One account ban: logins as this account are refused until it expires.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountBan {
    /// The account, as the operator wrote it.
    pub account: String,
    /// Why. The player is shown this.
    pub reason: String,
    /// Who placed it: an operator's token name.
    pub by: String,
    /// When it was placed, in Unix seconds.
    pub created_unix: u64,
    /// When it ends, in Unix seconds (`None`: until lifted).
    pub expires_unix: Option<u64>,
}

impl AccountBan {
    /// Whether the ban has run out at `now_unix`.
    pub fn expired(&self, now_unix: u64) -> bool {
        self.expires_unix.is_some_and(|t| now_unix >= t)
    }
}

/// Why a login was refused by the filter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoginRefusal {
    /// The account is banned.
    Banned {
        /// The ban's reason.
        reason: String,
        /// When the ban ends, in Unix seconds (`None`: until lifted).
        expires_unix: Option<u64>,
    },
    /// The account may not log in from this address.
    AddressNotAllowed,
    /// The account is already logged in on as many connections as allowed.
    TooManySessions,
    /// As many accounts as allowed are already logged in from this address.
    TooManyAccounts,
    /// The filter is in maintenance and this account is not staff.
    Maintenance,
}

impl LoginRefusal {
    /// The refusal's name as events and counters spell it.
    pub fn as_str(&self) -> &'static str {
        match self {
            LoginRefusal::Banned { .. } => "account_banned",
            LoginRefusal::AddressNotAllowed => "account_address",
            LoginRefusal::TooManySessions => "account_sessions",
            LoginRefusal::TooManyAccounts => "address_accounts",
            LoginRefusal::Maintenance => "maintenance",
        }
    }
}

/// Decides logins and keeps what the decisions depend on: the account bans,
/// who is logged in from where, and the wrong passwords per address.
#[derive(Debug)]
pub struct Accounts {
    cfg: AccountsConfig,
    bans: HashMap<String, AccountBan>,
    /// Logged-in connections per account.
    online: HashMap<String, u32>,
    /// Logged-in connections per address, per account.
    per_ip: HashMap<IpAddr, HashMap<String, u32>>,
    /// When each wrong password still inside the window was seen.
    failures: HashMap<IpAddr, VecDeque<u64>>,
    maintenance: Option<Maintenance>,
}

impl Accounts {
    /// No bans, nobody logged in.
    pub fn new(cfg: AccountsConfig) -> Self {
        Accounts {
            cfg,
            bans: HashMap::new(),
            online: HashMap::new(),
            per_ip: HashMap::new(),
            failures: HashMap::new(),
            maintenance: None,
        }
    }

    /// Turns maintenance on (`Some`) or off (`None`). Returns what it was.
    pub fn set_maintenance(&mut self, maintenance: Option<Maintenance>) -> Option<Maintenance> {
        std::mem::replace(&mut self.maintenance, maintenance)
    }

    /// The maintenance in force, if it is on.
    pub fn maintenance(&self) -> Option<&Maintenance> {
        self.maintenance.as_ref()
    }

    /// Whether `name` from an address that is or is not `trusted` may log in
    /// during maintenance: the staff accounts, and anyone at an address the
    /// operator has exempted.
    pub fn staff(&self, name: &str, trusted: bool) -> bool {
        let key = account_key(name);
        trusted
            || self
                .cfg
                .maintenance_accounts
                .iter()
                .any(|a| account_key(a) == key)
    }

    /// Replaces the rules (a reload). Who is logged in is kept; a login the
    /// old rules allowed stays.
    pub fn set_config(&mut self, cfg: AccountsConfig) {
        if cfg.login_failures.is_none() {
            self.failures.clear();
        }
        self.cfg = cfg;
    }

    /// The rules in force.
    pub fn config(&self) -> &AccountsConfig {
        &self.cfg
    }

    /// Whether `name` may log in from `ip` now. `trusted` is an address the
    /// operator has exempted from per-address limits (the gate's allow
    /// list): the per-address account limit does not apply to it, and it may
    /// log in during maintenance. Bans and address restrictions apply to
    /// everyone.
    pub fn check_login(
        &self,
        name: &str,
        ip: IpAddr,
        trusted: bool,
        now_unix: u64,
    ) -> Result<(), LoginRefusal> {
        let ip = canonical(ip);
        let key = account_key(name);
        if let Some(ban) = self.bans.get(&key) {
            if !ban.expired(now_unix) {
                return Err(LoginRefusal::Banned {
                    reason: ban.reason.clone(),
                    expires_unix: ban.expires_unix,
                });
            }
        }
        for r in &self.cfg.restricted {
            if r.accounts.iter().any(|a| account_key(a) == key) && !any_contains(&r.allow, ip) {
                return Err(LoginRefusal::AddressNotAllowed);
            }
        }
        if self.maintenance.is_some() && !self.staff(name, trusted) {
            return Err(LoginRefusal::Maintenance);
        }
        if self.cfg.max_sessions > 0
            && self.online.get(&key).copied().unwrap_or(0) >= self.cfg.max_sessions
        {
            return Err(LoginRefusal::TooManySessions);
        }
        let limit = if any_contains(&self.cfg.shared, ip) {
            self.cfg.shared_max_per_ip
        } else {
            self.cfg.max_per_ip
        };
        if limit > 0 && !trusted {
            let here = self.per_ip.get(&ip);
            let already = here.is_some_and(|m| m.contains_key(&key));
            let accounts = here.map_or(0, |m| m.len());
            if !already && accounts >= limit as usize {
                return Err(LoginRefusal::TooManyAccounts);
            }
        }
        Ok(())
    }

    /// The server accepted a login as `name` from `ip`. Counted until
    /// [`Accounts::logged_out`] is called for it.
    pub fn logged_in(&mut self, name: &str, ip: IpAddr) {
        let key = account_key(name);
        *self.online.entry(key.clone()).or_insert(0) += 1;
        *self
            .per_ip
            .entry(canonical(ip))
            .or_default()
            .entry(key)
            .or_insert(0) += 1;
    }

    /// A connection that was logged in as `name` from `ip` has ended.
    pub fn logged_out(&mut self, name: &str, ip: IpAddr) {
        let key = account_key(name);
        if let Some(n) = self.online.get_mut(&key) {
            *n -= 1;
            if *n == 0 {
                self.online.remove(&key);
            }
        }
        let ip = canonical(ip);
        if let Some(here) = self.per_ip.get_mut(&ip) {
            if let Some(n) = here.get_mut(&key) {
                *n -= 1;
                if *n == 0 {
                    here.remove(&key);
                }
            }
            if here.is_empty() {
                self.per_ip.remove(&ip);
            }
        }
    }

    /// Accounts logged in now.
    pub fn online(&self) -> usize {
        self.online.len()
    }

    /// Connections `name` is logged in on now.
    pub fn sessions_of(&self, name: &str) -> u32 {
        self.online.get(&account_key(name)).copied().unwrap_or(0)
    }

    /// The server refused a login from `ip` for a wrong password. Returns
    /// how long the address is to be banned, in seconds, when this one
    /// reached the limit; its count then starts again.
    pub fn login_failed(&mut self, ip: IpAddr, now_unix: u64) -> Option<u64> {
        let policy = self.cfg.login_failures?;
        let ip = canonical(ip);
        let seen = self.failures.entry(ip).or_default();
        while seen
            .front()
            .is_some_and(|&at| now_unix.saturating_sub(at) >= policy.window_secs)
        {
            seen.pop_front();
        }
        seen.push_back(now_unix);
        if seen.len() >= policy.limit as usize {
            self.failures.remove(&ip);
            return Some(policy.ban_secs);
        }
        None
    }

    /// Places a ban, replacing one on the same account. Returns the ban it
    /// replaced.
    pub fn ban(&mut self, ban: AccountBan) -> Option<AccountBan> {
        self.bans.insert(account_key(&ban.account), ban)
    }

    /// Lifts the ban on `name`. Returns it if there was one.
    pub fn unban(&mut self, name: &str) -> Option<AccountBan> {
        self.bans.remove(&account_key(name))
    }

    /// Every ban that still holds at `now_unix`, oldest first.
    pub fn bans(&self, now_unix: u64) -> Vec<AccountBan> {
        let mut out: Vec<AccountBan> = self
            .bans
            .values()
            .filter(|b| !b.expired(now_unix))
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            a.created_unix
                .cmp(&b.created_unix)
                .then_with(|| a.account.cmp(&b.account))
        });
        out
    }

    /// Housekeeping, to be called now and then: forgets the bans that have
    /// run out (they are returned) and the wrong passwords that no longer
    /// count.
    pub fn sweep(&mut self, now_unix: u64) -> Vec<AccountBan> {
        let expired: Vec<String> = self
            .bans
            .iter()
            .filter(|(_, b)| b.expired(now_unix))
            .map(|(k, _)| k.clone())
            .collect();
        let gone = expired.iter().filter_map(|k| self.bans.remove(k)).collect();
        match self.cfg.login_failures {
            Some(policy) => self.failures.retain(|_, seen| {
                seen.back()
                    .is_some_and(|&at| now_unix.saturating_sub(at) < policy.window_secs)
            }),
            None => self.failures.clear(),
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn ban(account: &str, expires_unix: Option<u64>) -> AccountBan {
        AccountBan {
            account: account.into(),
            reason: "botting".into(),
            by: "owner".into(),
            created_unix: 100,
            expires_unix,
        }
    }

    fn accounts(cfg: AccountsConfig) -> Accounts {
        cfg.validate().expect("valid test rules");
        Accounts::new(cfg)
    }

    #[test]
    fn with_no_rules_everyone_may_log_in() {
        let mut a = accounts(AccountsConfig::default());
        for _ in 0..5 {
            assert_eq!(a.check_login("Pain", ip("203.0.113.1"), false, 0), Ok(()));
            a.logged_in("Pain", ip("203.0.113.1"));
        }
        assert_eq!(a.login_failed(ip("203.0.113.1"), 0), None);
    }

    #[test]
    fn a_banned_account_is_refused_whatever_its_case_until_the_ban_ends() {
        let mut a = accounts(AccountsConfig::default());
        a.ban(ban("Pain", Some(200)));
        for name in ["Pain", "pain", "PAIN"] {
            assert_eq!(
                a.check_login(name, ip("203.0.113.1"), true, 150),
                Err(LoginRefusal::Banned {
                    reason: "botting".into(),
                    expires_unix: Some(200)
                })
            );
        }
        assert_eq!(
            a.check_login("Painter", ip("203.0.113.1"), false, 150),
            Ok(())
        );
        assert_eq!(a.bans(150).len(), 1);
        // At its end the ban no longer holds, swept or not.
        assert_eq!(a.check_login("Pain", ip("203.0.113.1"), false, 200), Ok(()));
        assert_eq!(a.bans(200), Vec::new());
        assert_eq!(a.sweep(200), vec![ban("Pain", Some(200))]);
        assert_eq!(a.sweep(200), Vec::new());
    }

    #[test]
    fn a_shared_address_has_its_own_account_limit() {
        let mut a = accounts(AccountsConfig {
            max_per_ip: 1,
            shared: vec!["198.51.100.7".parse().unwrap()],
            shared_max_per_ip: 2,
            ..AccountsConfig::default()
        });
        let cafe = ip("198.51.100.7");
        for name in ["one", "two"] {
            assert_eq!(a.check_login(name, cafe, false, 0), Ok(()));
            a.logged_in(name, cafe);
        }
        assert_eq!(
            a.check_login("three", cafe, false, 0),
            Err(LoginRefusal::TooManyAccounts)
        );
        let home = ip("203.0.113.1");
        a.logged_in("four", home);
        assert_eq!(
            a.check_login("five", home, false, 0),
            Err(LoginRefusal::TooManyAccounts)
        );
    }

    #[test]
    fn a_ban_until_lifted_holds_until_lifted() {
        let mut a = accounts(AccountsConfig::default());
        a.ban(ban("Pain", None));
        assert!(a.check_login("pain", ip("::1"), false, u64::MAX).is_err());
        assert_eq!(a.sweep(u64::MAX), Vec::new());
        assert_eq!(a.unban("PAIN"), Some(ban("Pain", None)));
        assert_eq!(a.unban("Pain"), None);
        assert_eq!(a.check_login("pain", ip("::1"), false, 0), Ok(()));
    }

    #[test]
    fn a_restricted_account_logs_in_only_from_its_addresses() {
        let a = accounts(AccountsConfig {
            restricted: vec![Restriction {
                accounts: vec!["GM_One".into(), "gm_two".into()],
                allow: vec!["198.51.100.0/24".parse().unwrap()],
            }],
            ..AccountsConfig::default()
        });
        assert_eq!(
            a.check_login("gm_one", ip("198.51.100.9"), false, 0),
            Ok(())
        );
        assert_eq!(
            a.check_login("gm_one", ip("203.0.113.1"), false, 0),
            Err(LoginRefusal::AddressNotAllowed)
        );
        // Being exempt from limits does not lift a restriction.
        assert_eq!(
            a.check_login("GM_TWO", ip("203.0.113.1"), true, 0),
            Err(LoginRefusal::AddressNotAllowed)
        );
        // An IPv4 address written as IPv6 is the same address.
        assert_eq!(
            a.check_login("gm_one", ip("::ffff:198.51.100.9"), false, 0),
            Ok(())
        );
        assert_eq!(a.check_login("player", ip("203.0.113.1"), false, 0), Ok(()));
    }

    #[test]
    fn an_account_holds_no_more_logins_than_allowed() {
        let mut a = accounts(AccountsConfig {
            max_sessions: 1,
            ..AccountsConfig::default()
        });
        assert_eq!(a.check_login("Pain", ip("203.0.113.1"), false, 0), Ok(()));
        a.logged_in("Pain", ip("203.0.113.1"));
        assert_eq!(a.sessions_of("pain"), 1);
        assert_eq!(
            a.check_login("pain", ip("203.0.113.2"), true, 0),
            Err(LoginRefusal::TooManySessions)
        );
        a.logged_out("Pain", ip("203.0.113.1"));
        assert_eq!(a.online(), 0);
        assert_eq!(a.check_login("pain", ip("203.0.113.2"), false, 0), Ok(()));
    }

    #[test]
    fn an_address_holds_no_more_accounts_than_allowed() {
        let mut a = accounts(AccountsConfig {
            max_per_ip: 2,
            ..AccountsConfig::default()
        });
        let home = ip("203.0.113.1");
        for name in ["one", "two"] {
            assert_eq!(a.check_login(name, home, false, 0), Ok(()));
            a.logged_in(name, home);
        }
        assert_eq!(
            a.check_login("three", home, false, 0),
            Err(LoginRefusal::TooManyAccounts)
        );
        // An account already there may log in again: it is not another one.
        assert_eq!(a.check_login("ONE", home, false, 0), Ok(()));
        // Another address has its own count, and a trusted one has none.
        assert_eq!(a.check_login("three", ip("203.0.113.2"), false, 0), Ok(()));
        assert_eq!(a.check_login("three", home, true, 0), Ok(()));
        a.logged_out("two", home);
        assert_eq!(a.check_login("three", home, false, 0), Ok(()));
    }

    #[test]
    fn maintenance_refuses_every_login_but_the_staffs() {
        let mut a = accounts(AccountsConfig {
            maintenance_accounts: vec!["GM_One".into()],
            ..AccountsConfig::default()
        });
        let home = ip("203.0.113.1");
        assert_eq!(a.check_login("Pain", home, false, 0), Ok(()));
        assert_eq!(a.maintenance(), None);
        let on = Maintenance {
            by: "owner".into(),
            since_unix: 100,
            note: "patch day".into(),
        };
        assert_eq!(a.set_maintenance(Some(on.clone())), None);
        assert_eq!(a.maintenance(), Some(&on));
        assert_eq!(
            a.check_login("Pain", home, false, 0),
            Err(LoginRefusal::Maintenance)
        );
        assert_eq!(a.check_login("gm_one", home, false, 0), Ok(()));
        // An address the operator trusts may log in as anyone.
        assert_eq!(a.check_login("Pain", home, true, 0), Ok(()));
        // A ban still comes first, for staff too.
        a.ban(ban("gm_one", None));
        assert!(matches!(
            a.check_login("gm_one", home, false, 0),
            Err(LoginRefusal::Banned { .. })
        ));
        assert_eq!(a.set_maintenance(None), Some(on));
        assert_eq!(a.check_login("Pain", home, false, 0), Ok(()));
    }

    #[test]
    fn logging_out_more_than_in_does_not_wrap() {
        let mut a = accounts(AccountsConfig::default());
        a.logged_out("ghost", ip("203.0.113.1"));
        a.logged_in("Pain", ip("203.0.113.1"));
        a.logged_out("Pain", ip("203.0.113.1"));
        a.logged_out("Pain", ip("203.0.113.1"));
        assert_eq!(a.online(), 0);
        assert_eq!(a.sessions_of("Pain"), 0);
    }

    #[test]
    fn wrong_passwords_inside_the_window_ban_the_address() {
        let mut a = accounts(AccountsConfig {
            login_failures: Some(FailurePolicy {
                limit: 3,
                window_secs: 60,
                ban_secs: 900,
            }),
            ..AccountsConfig::default()
        });
        let who = ip("203.0.113.1");
        assert_eq!(a.login_failed(who, 0), None);
        assert_eq!(a.login_failed(who, 10), None);
        // Another address has its own count.
        assert_eq!(a.login_failed(ip("203.0.113.2"), 10), None);
        assert_eq!(a.login_failed(who, 20), Some(900));
        // The count starts again.
        assert_eq!(a.login_failed(who, 21), None);

        // One that has left the window no longer counts.
        let slow = ip("203.0.113.3");
        assert_eq!(a.login_failed(slow, 0), None);
        assert_eq!(a.login_failed(slow, 30), None);
        assert_eq!(a.login_failed(slow, 60), None);
        assert_eq!(a.login_failed(slow, 70), Some(900));
    }

    #[test]
    fn the_sweep_forgets_wrong_passwords_that_no_longer_count() {
        let mut a = accounts(AccountsConfig {
            login_failures: Some(FailurePolicy {
                limit: 2,
                window_secs: 60,
                ban_secs: 900,
            }),
            ..AccountsConfig::default()
        });
        a.login_failed(ip("203.0.113.1"), 0);
        a.sweep(59);
        assert_eq!(a.failures.len(), 1);
        a.sweep(60);
        assert_eq!(a.failures.len(), 0);
    }

    #[test]
    fn refuses_rules_that_could_not_mean_what_they_say() {
        let bad = [
            AccountsConfig {
                restricted: vec![Restriction {
                    accounts: vec![],
                    allow: vec!["127.0.0.1".parse().unwrap()],
                }],
                ..AccountsConfig::default()
            },
            AccountsConfig {
                restricted: vec![Restriction {
                    accounts: vec!["gm".into()],
                    allow: vec![],
                }],
                ..AccountsConfig::default()
            },
            AccountsConfig {
                restricted: vec![
                    Restriction {
                        accounts: vec!["gm".into()],
                        allow: vec!["127.0.0.1".parse().unwrap()],
                    },
                    Restriction {
                        accounts: vec!["GM".into()],
                        allow: vec!["::1".parse().unwrap()],
                    },
                ],
                ..AccountsConfig::default()
            },
            AccountsConfig {
                login_failures: Some(FailurePolicy {
                    limit: 0,
                    window_secs: 60,
                    ban_secs: 60,
                }),
                ..AccountsConfig::default()
            },
            AccountsConfig {
                login_failures: Some(FailurePolicy {
                    limit: 3,
                    window_secs: 60,
                    ban_secs: 0,
                }),
                ..AccountsConfig::default()
            },
        ];
        for cfg in bad {
            assert!(cfg.validate().is_err(), "{cfg:?}");
        }
        assert!(account_name_problem("").is_some());
        assert!(account_name_problem("a\nb").is_some());
        assert!(account_name_problem(&"x".repeat(65)).is_some());
        assert_eq!(account_name_problem("Pain"), None);
    }
}
