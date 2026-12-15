//! Chat rules: who is muted, which words are refused, how long a line may
//! be, and which lines are kept for the chat log.
//!
//! The filter reads the chat a client sends (`0x00A5`, `0x00A8`; see
//! [`crate::opensro::chat_sent`]). A line the rules refuse is dropped: it
//! does not reach the server, and the sender is told nothing.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};

use crate::accounts::{account_key, account_name_problem};
use crate::opensro::ChatSent;

/// The channel of a chat line, from OpenSRO's chat type byte (`ChatAll` and
/// the rest, `server/internal/session/chat.go`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    /// To everyone near (0x01), and a GM's line of the same kind (0x03).
    All,
    /// To one player (0x02).
    Whisper,
    /// To the party (0x04).
    Party,
    /// To the guild (0x05).
    Guild,
    /// To the whole server, paid for with an item (0x06).
    Global,
    /// A notice (0x07).
    Notice,
    /// In a stall's window (0x09).
    Stall,
    /// To the union (0x0b).
    Union,
    /// To the academy (0x10).
    Academy,
    /// A type byte OpenSRO's server does not name.
    Other,
}

impl Channel {
    /// The channel of a chat type byte.
    pub fn of(kind: u8) -> Channel {
        match kind {
            0x01 | 0x03 => Channel::All,
            0x02 => Channel::Whisper,
            0x04 => Channel::Party,
            0x05 => Channel::Guild,
            0x06 => Channel::Global,
            0x07 => Channel::Notice,
            0x09 => Channel::Stall,
            0x0b => Channel::Union,
            0x10 => Channel::Academy,
            _ => Channel::Other,
        }
    }

    /// Whether only the people it is addressed to see it.
    pub fn private(self) -> bool {
        matches!(
            self,
            Channel::Whisper | Channel::Party | Channel::Guild | Channel::Union | Channel::Academy
        )
    }
}

/// The longest word or phrase a word list may hold, in characters.
pub const BLOCKED_WORD_MAX: usize = 64;
/// The most words a word list may hold.
pub const BLOCKED_WORDS_MAX: usize = 2000;

/// The chat rules an operator sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatConfig {
    /// Keep public lines (all, global, stall, notice) for the chat log.
    pub log: bool,
    /// Keep private lines (whisper, party, guild, union, academy) too.
    pub log_private: bool,
    /// Words and phrases a line may not contain, matched without regard to
    /// case anywhere in the text.
    pub blocked_words: Vec<String>,
    /// The most characters a line may have (0: no limit of the filter's).
    pub max_chars: usize,
    /// How often one connection may send the same line.
    pub repeat: Option<Repeat>,
    /// Drop a line that holds a web address (see [`link_in`]).
    pub block_links: bool,
    /// Sites a line may name all the same: a host, which also allows the
    /// hosts under it.
    pub allowed_links: Vec<String>,
}

/// How often one connection may send the same line: at most `limit` times in
/// any `window_secs` seconds. A line past that is dropped and not counted, so
/// the line is let through again once enough earlier ones are old.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Repeat {
    /// Times the same line goes through within the window.
    pub limit: u32,
    /// The window, in seconds.
    pub window_secs: u64,
}

/// The longest window a repeat rule may have, in seconds.
pub const REPEAT_WINDOW_MAX: u64 = 3600;
/// The most a repeat rule's limit may be.
pub const REPEAT_LIMIT_MAX: u32 = 50;
/// The most sites `allowed_links` may hold.
pub const ALLOWED_LINKS_MAX: usize = 100;

/// The lines a connection sent lately, for the repeat rule.
#[derive(Debug, Default)]
pub struct ChatMemory {
    /// What went through, oldest first: the line as it is compared, and when.
    recent: VecDeque<(String, u64)>,
}

/// A line as the repeat rule compares it: without regard to case or to
/// spaces. Two lines that differ in anything else are different lines.
fn compared(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

/// The endings that make a dotted word a web address when nothing else says
/// it is one (DECIDED: a short list of the common ones; an ending that is
/// also an everyday word, like `me` or `to`, is left out, because `trust.me`
/// is a typing slip far more often than it is a site).
const LINK_ENDINGS: [&str; 17] = [
    "com", "net", "org", "info", "biz", "gg", "io", "tv", "cc", "xyz", "top", "site", "online",
    "club", "shop", "store", "ru",
];

/// The host of the first web address in `text` that `allowed` does not cover,
/// lowercased.
///
/// A web address is a word that starts with `http://`, `https://` or `www.`,
/// or a dotted name that ends in one of a short list of common endings
/// (`example.com`, `discord.gg/abc`). It is a plain reading of the text: an
/// address written to get around it (`example dot com`) is not seen.
pub fn link_in(text: &str, allowed: &[String]) -> Option<String> {
    let lower = text.to_lowercase();
    let part_of_address = |c: char| c.is_alphanumeric() || matches!(c, '.' | '-' | ':' | '/' | '_');
    for word in lower.split(|c: char| !part_of_address(c)) {
        let (rest, schemed) = match word
            .strip_prefix("https://")
            .or_else(|| word.strip_prefix("http://"))
        {
            Some(rest) => (rest, true),
            None => (word, false),
        };
        let (rest, www) = match rest.strip_prefix("www.") {
            Some(rest) => (rest, true),
            None => (rest, false),
        };
        let host = rest
            .split(['/', ':'])
            .next()
            .unwrap_or("")
            .trim_matches('.');
        let mut labels = host.rsplit('.');
        let ending = labels.next().unwrap_or("");
        let named = labels.next().is_some_and(|label| !label.is_empty());
        let by_ending = named && LINK_ENDINGS.contains(&ending);
        let link = !host.is_empty() && (schemed || (www && named) || by_ending);
        if !link {
            continue;
        }
        let covered = allowed.iter().any(|site| {
            let site = site.trim().to_lowercase();
            host == site
                || host
                    .strip_suffix(site.as_str())
                    .is_some_and(|before| before.ends_with('.'))
        });
        if !covered {
            return Some(host.to_string());
        }
    }
    None
}

impl ChatConfig {
    /// Why these rules cannot be used (`Ok` when they can).
    pub fn validate(&self) -> Result<(), String> {
        if let Some(repeat) = &self.repeat {
            if repeat.limit == 0 || repeat.limit > REPEAT_LIMIT_MAX {
                return Err(format!("repeat: limit must be 1 to {REPEAT_LIMIT_MAX}"));
            }
            if repeat.window_secs == 0 || repeat.window_secs > REPEAT_WINDOW_MAX {
                return Err(format!(
                    "repeat: window_secs must be 1 to {REPEAT_WINDOW_MAX}"
                ));
            }
        }
        if self.allowed_links.len() > ALLOWED_LINKS_MAX {
            return Err(format!(
                "allowed_links: at most {ALLOWED_LINKS_MAX} entries"
            ));
        }
        for site in &self.allowed_links {
            let site = site.trim();
            let host_like = !site.is_empty()
                && site.len() <= 253
                && site.contains('.')
                && !site.starts_with('.')
                && !site.ends_with('.')
                && site
                    .chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '.' | '-'));
            if !host_like {
                return Err(format!(
                    "allowed_links: {site:?} is not a site's name, like example.com \
                     (no http://, no path)"
                ));
            }
        }
        if self.blocked_words.len() > BLOCKED_WORDS_MAX {
            return Err(format!(
                "blocked_words: at most {BLOCKED_WORDS_MAX} entries"
            ));
        }
        for word in &self.blocked_words {
            let chars = word.chars().count();
            if word.trim().is_empty() {
                return Err("blocked_words: an entry is empty".to_string());
            }
            if chars > BLOCKED_WORD_MAX {
                return Err(format!(
                    "blocked_words: an entry is longer than {BLOCKED_WORD_MAX} characters"
                ));
            }
        }
        Ok(())
    }
}

/// Whether a mute names an account or a character.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MuteKind {
    /// Every character of the account.
    Account,
    /// One character.
    Character,
}

/// One mute: the chat of an account or a character is dropped.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mute {
    /// What `name` is.
    pub kind: MuteKind,
    /// The account or character, as the operator wrote it.
    pub name: String,
    /// Why. The player is not shown it.
    pub reason: String,
    /// Who placed it.
    pub by: String,
    /// When, in Unix seconds.
    pub created_unix: u64,
    /// When it ends, in Unix seconds; `None` holds until lifted.
    pub expires_unix: Option<u64>,
}

impl Mute {
    /// Whether the mute has run out at `now_unix`.
    pub fn expired(&self, now_unix: u64) -> bool {
        self.expires_unix.is_some_and(|t| t <= now_unix)
    }
}

/// Why a chat line was dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatRefusal {
    /// The account or the character is muted.
    Muted,
    /// The line contains a blocked word.
    Word,
    /// The line is longer than allowed.
    TooLong,
    /// The line holds a web address.
    Link,
    /// The connection has sent the same line too often.
    Repeat,
}

impl ChatRefusal {
    /// The refusal's name in events.
    pub fn as_str(&self) -> &'static str {
        match self {
            ChatRefusal::Muted => "chat_muted",
            ChatRefusal::Word => "chat_word",
            ChatRefusal::TooLong => "chat_length",
            ChatRefusal::Link => "chat_link",
            ChatRefusal::Repeat => "chat_repeat",
        }
    }
}

/// The chat rules and the mutes in force.
#[derive(Default)]
pub struct ChatRules {
    cfg: ChatConfig,
    /// The blocked words, lowercased once.
    words: Vec<String>,
    mutes: HashMap<(MuteKind, String), Mute>,
}

impl ChatRules {
    /// Rules with no mutes.
    pub fn new(cfg: ChatConfig) -> Self {
        let mut rules = ChatRules::default();
        rules.set_config(cfg);
        rules
    }

    /// Replaces the rules (a reload). Mutes are kept.
    pub fn set_config(&mut self, cfg: ChatConfig) {
        self.words = cfg
            .blocked_words
            .iter()
            .map(|w| w.trim().to_lowercase())
            .collect();
        self.cfg = cfg;
    }

    /// The rules in force.
    pub fn config(&self) -> &ChatConfig {
        &self.cfg
    }

    /// Whether a line on `channel` is kept for the chat log.
    pub fn logged(&self, channel: Channel) -> bool {
        if channel.private() {
            self.cfg.log && self.cfg.log_private
        } else {
            self.cfg.log
        }
    }

    /// Whether the line may go on to the server. `account` and `character`
    /// are who sent it, as far as the connection has said; `memory` is the
    /// connection's own, and a line that goes through is noted in it.
    pub fn check(
        &self,
        account: Option<&str>,
        character: Option<&str>,
        line: &ChatSent,
        memory: &mut ChatMemory,
        now_unix: u64,
    ) -> Result<(), ChatRefusal> {
        let muted = |kind: MuteKind, name: Option<&str>| {
            name.and_then(|n| self.mutes.get(&(kind, account_key(n))))
                .is_some_and(|m| !m.expired(now_unix))
        };
        if muted(MuteKind::Account, account) || muted(MuteKind::Character, character) {
            return Err(ChatRefusal::Muted);
        }
        if self.cfg.max_chars > 0 && line.text.chars().count() > self.cfg.max_chars {
            return Err(ChatRefusal::TooLong);
        }
        if !self.words.is_empty() {
            let text = line.text.to_lowercase();
            if self.words.iter().any(|w| text.contains(w.as_str())) {
                return Err(ChatRefusal::Word);
            }
        }
        if self.cfg.block_links && link_in(&line.text, &self.cfg.allowed_links).is_some() {
            return Err(ChatRefusal::Link);
        }
        match self.cfg.repeat {
            Some(repeat) => {
                let limit = repeat.limit as usize;
                while memory
                    .recent
                    .front()
                    .is_some_and(|(_, at)| at.saturating_add(repeat.window_secs) <= now_unix)
                {
                    memory.recent.pop_front();
                }
                let text = compared(&line.text);
                if memory.recent.iter().filter(|(t, _)| *t == text).count() >= limit {
                    return Err(ChatRefusal::Repeat);
                }
                // Enough to judge any one line; a connection that floods
                // different lines is the rate limits' business.
                if memory.recent.len() >= limit.saturating_mul(4).max(16) {
                    memory.recent.pop_front();
                }
                memory.recent.push_back((text, now_unix));
            }
            // The rule was taken away: nothing is remembered.
            None => memory.recent.clear(),
        }
        Ok(())
    }

    /// Places a mute, replacing one on the same name. `Err` says why the
    /// name cannot be muted.
    pub fn mute(&mut self, mute: Mute) -> Result<(), String> {
        if let Some(why) = account_name_problem(&mute.name) {
            return Err(why);
        }
        self.mutes
            .insert((mute.kind, account_key(&mute.name)), mute);
        Ok(())
    }

    /// Lifts a mute. Returns it when there was one.
    pub fn unmute(&mut self, kind: MuteKind, name: &str) -> Option<Mute> {
        self.mutes.remove(&(kind, account_key(name)))
    }

    /// The mutes in force, the newest first.
    pub fn mutes(&self) -> Vec<Mute> {
        let mut out: Vec<Mute> = self.mutes.values().cloned().collect();
        out.sort_by(|a, b| {
            b.created_unix
                .cmp(&a.created_unix)
                .then_with(|| a.name.cmp(&b.name))
        });
        out
    }

    /// Forgets the mutes that have run out and returns them.
    pub fn sweep(&mut self, now_unix: u64) -> Vec<Mute> {
        let gone: Vec<(MuteKind, String)> = self
            .mutes
            .iter()
            .filter(|(_, m)| m.expired(now_unix))
            .map(|(k, _)| k.clone())
            .collect();
        gone.iter().filter_map(|k| self.mutes.remove(k)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(text: &str) -> ChatSent {
        ChatSent {
            kind: 0x01,
            target: String::new(),
            text: text.to_string(),
        }
    }

    fn mute(kind: MuteKind, name: &str, expires_unix: Option<u64>) -> Mute {
        Mute {
            kind,
            name: name.to_string(),
            reason: "spam".into(),
            by: "owner".into(),
            created_unix: 10,
            expires_unix,
        }
    }

    #[test]
    fn channels_follow_the_type_byte() {
        assert_eq!(Channel::of(0x01), Channel::All);
        assert_eq!(Channel::of(0x03), Channel::All);
        assert_eq!(Channel::of(0x02), Channel::Whisper);
        assert_eq!(Channel::of(0x06), Channel::Global);
        assert_eq!(Channel::of(0x0b), Channel::Union);
        assert_eq!(Channel::of(0x10), Channel::Academy);
        assert_eq!(Channel::of(0x7f), Channel::Other);
        assert!(Channel::Whisper.private());
        assert!(Channel::Guild.private());
        assert!(!Channel::All.private());
        assert!(!Channel::Global.private());
        assert!(!Channel::Stall.private());
    }

    #[test]
    fn a_mute_drops_the_chat_of_its_account_or_character_until_it_ends() {
        let mut rules = ChatRules::default();
        rules
            .mute(mute(MuteKind::Account, "Pain", Some(100)))
            .unwrap();
        rules.mute(mute(MuteKind::Character, "Tobi", None)).unwrap();
        let hi = line("hi");
        assert_eq!(
            rules.check(
                Some("pain"),
                Some("Nagato"),
                &hi,
                &mut ChatMemory::default(),
                50
            ),
            Err(ChatRefusal::Muted)
        );
        assert_eq!(
            rules.check(
                Some("Obito"),
                Some("TOBI"),
                &hi,
                &mut ChatMemory::default(),
                50
            ),
            Err(ChatRefusal::Muted)
        );
        // An account's mute is not a character's of the same name.
        assert_eq!(
            rules.check(
                Some("Obito"),
                Some("Pain"),
                &hi,
                &mut ChatMemory::default(),
                50
            ),
            Ok(())
        );
        assert_eq!(
            rules.check(None, None, &hi, &mut ChatMemory::default(), 50),
            Ok(())
        );
        // Run out: no longer in force, even before it is swept.
        assert_eq!(
            rules.check(Some("Pain"), None, &hi, &mut ChatMemory::default(), 100),
            Ok(())
        );
        let gone = rules.sweep(100);
        assert_eq!(gone.len(), 1);
        assert_eq!(gone[0].name, "Pain");
        assert_eq!(rules.mutes().len(), 1);
        assert!(rules.unmute(MuteKind::Account, "tobi").is_none());
        assert!(rules.unmute(MuteKind::Character, "tobi").is_some());
        assert!(rules.mutes().is_empty());
        assert!(rules.mute(mute(MuteKind::Account, "", None)).is_err());
    }

    #[test]
    fn blocked_words_and_length_are_refused() {
        let rules = ChatRules::new(ChatConfig {
            blocked_words: vec!["Gold4Sale".into(), " cheap silk ".into()],
            max_chars: 20,
            ..ChatConfig::default()
        });
        assert_eq!(
            rules.check(
                None,
                None,
                &line("hello all"),
                &mut ChatMemory::default(),
                0
            ),
            Ok(())
        );
        assert_eq!(
            rules.check(
                None,
                None,
                &line("buy GOLD4SALE.x"),
                &mut ChatMemory::default(),
                0
            ),
            Err(ChatRefusal::Word)
        );
        assert_eq!(
            rules.check(
                None,
                None,
                &line("Cheap Silk here"),
                &mut ChatMemory::default(),
                0
            ),
            Err(ChatRefusal::Word)
        );
        assert_eq!(
            rules.check(
                None,
                None,
                &line(&"a".repeat(21)),
                &mut ChatMemory::default(),
                0
            ),
            Err(ChatRefusal::TooLong)
        );
        assert_eq!(
            rules.check(
                None,
                None,
                &line(&"a".repeat(20)),
                &mut ChatMemory::default(),
                0
            ),
            Ok(())
        );
    }

    #[test]
    fn the_same_line_goes_through_only_so_often() {
        let rules = ChatRules::new(ChatConfig {
            repeat: Some(Repeat {
                limit: 2,
                window_secs: 30,
            }),
            ..ChatConfig::default()
        });
        let mut mine = ChatMemory::default();
        let mut said = |text: &str, at: u64| rules.check(None, None, &line(text), &mut mine, at);
        assert_eq!(said("WTS sword", 100), Ok(()));
        assert_eq!(said("wts  SWORD", 105), Ok(()));
        // The third within the window, however it is spaced or cased.
        assert_eq!(said("WTS sword", 110), Err(ChatRefusal::Repeat));
        assert_eq!(said(" w t s sword ", 129), Err(ChatRefusal::Repeat));
        // Other lines are not held back by it.
        assert_eq!(said("WTS bow", 111), Ok(()));
        // A dropped line is not counted: when the first is 30 seconds old
        // there is room for one more, and only one.
        assert_eq!(said("WTS sword", 130), Ok(()));
        assert_eq!(said("WTS sword", 131), Err(ChatRefusal::Repeat));
        assert_eq!(said("WTS sword", 135), Ok(()));
        // Another connection has its own count.
        let mut theirs = ChatMemory::default();
        assert_eq!(
            rules.check(None, None, &line("WTS sword"), &mut theirs, 131),
            Ok(())
        );
    }

    #[test]
    fn what_is_remembered_for_the_repeat_rule_is_bounded() {
        let rules = ChatRules::new(ChatConfig {
            repeat: Some(Repeat {
                limit: 3,
                window_secs: 3600,
            }),
            ..ChatConfig::default()
        });
        let mut memory = ChatMemory::default();
        for n in 0..1000 {
            let text = format!("line {n}");
            assert_eq!(
                rules.check(None, None, &line(&text), &mut memory, 10),
                Ok(())
            );
        }
        assert_eq!(memory.recent.len(), 16);
        // Without the rule nothing is kept.
        let off = ChatRules::default();
        assert_eq!(off.check(None, None, &line("x"), &mut memory, 10), Ok(()));
        assert!(memory.recent.is_empty());
    }

    #[test]
    fn finds_web_addresses_and_lets_the_allowed_ones_be() {
        let none: [String; 0] = [];
        for (text, host) in [
            ("visit http://Example.test/shop now", "example.test"),
            ("https://gold.example:8080/x", "gold.example"),
            ("go to WWW.Example.test!", "example.test"),
            ("cheap gold at goldshop.com", "goldshop.com"),
            ("join discord.gg/abcdef", "discord.gg"),
            ("(silk.example.net)", "silk.example.net"),
        ] {
            assert_eq!(link_in(text, &none).as_deref(), Some(host), "{text}");
        }
        for text in [
            "hello all",
            "wait...what",
            "lvl 80.5% done",
            "trust.me its fine",
            "ok.then",
            "www. is not a site",
            "sell 3.com",
            ".com",
            "a/b and c:d",
        ] {
            let found = link_in(text, &none);
            // `3.com` is a name with an ending: it is read as an address.
            if text == "sell 3.com" {
                assert_eq!(found.as_deref(), Some("3.com"));
            } else {
                assert_eq!(found, None, "{text}");
            }
        }
        let allowed = vec!["Example.org".to_string()];
        assert_eq!(link_in("see example.org/rules", &allowed), None);
        assert_eq!(link_in("see https://wiki.example.org", &allowed), None);
        // Not the same site: one that only ends in the same letters.
        assert_eq!(
            link_in("see notexample.org", &allowed).as_deref(),
            Some("notexample.org")
        );
        assert_eq!(
            link_in("example.org and goldshop.com", &allowed).as_deref(),
            Some("goldshop.com")
        );

        let rules = ChatRules::new(ChatConfig {
            block_links: true,
            allowed_links: allowed,
            ..ChatConfig::default()
        });
        let mut memory = ChatMemory::default();
        assert_eq!(
            rules.check(None, None, &line("buy at goldshop.com"), &mut memory, 0),
            Err(ChatRefusal::Link)
        );
        assert_eq!(
            rules.check(None, None, &line("rules: example.org"), &mut memory, 0),
            Ok(())
        );
        // Off unless asked for.
        assert_eq!(
            ChatRules::default().check(None, None, &line("goldshop.com"), &mut memory, 0),
            Ok(())
        );
    }

    #[test]
    fn refuses_repeat_rules_and_sites_that_could_not_mean_what_they_say() {
        let repeat = |limit, window_secs| {
            ChatConfig {
                repeat: Some(Repeat { limit, window_secs }),
                ..ChatConfig::default()
            }
            .validate()
        };
        assert!(repeat(0, 30).is_err());
        assert!(repeat(REPEAT_LIMIT_MAX + 1, 30).is_err());
        assert!(repeat(3, 0).is_err());
        assert!(repeat(3, REPEAT_WINDOW_MAX + 1).is_err());
        assert!(repeat(3, 30).is_ok());
        let sites = |sites: Vec<&str>| {
            ChatConfig {
                allowed_links: sites.into_iter().map(String::from).collect(),
                ..ChatConfig::default()
            }
            .validate()
        };
        assert!(sites(vec!["example.org", "wiki.example.org"]).is_ok());
        for bad in [
            "",
            "https://example.org",
            "example.org/rules",
            "example",
            ".org",
            "a b.org",
        ] {
            assert!(sites(vec![bad]).is_err(), "{bad}");
        }
        assert!(sites(vec!["example.org"; ALLOWED_LINKS_MAX + 1]).is_err());
    }

    #[test]
    fn private_lines_are_logged_only_when_asked() {
        let mut rules = ChatRules::default();
        assert!(!rules.logged(Channel::All));
        rules.set_config(ChatConfig {
            log: true,
            ..ChatConfig::default()
        });
        assert!(rules.logged(Channel::All));
        assert!(rules.logged(Channel::Global));
        assert!(!rules.logged(Channel::Whisper));
        rules.set_config(ChatConfig {
            log: true,
            log_private: true,
            ..ChatConfig::default()
        });
        assert!(rules.logged(Channel::Whisper));
        // Private lines are never logged by `log_private` alone.
        rules.set_config(ChatConfig {
            log_private: true,
            ..ChatConfig::default()
        });
        assert!(!rules.logged(Channel::Whisper));
    }

    #[test]
    fn refuses_word_lists_that_could_not_mean_what_they_say() {
        let bad = |words: Vec<String>| {
            ChatConfig {
                blocked_words: words,
                ..ChatConfig::default()
            }
            .validate()
        };
        assert!(bad(vec!["  ".into()]).is_err());
        assert!(bad(vec!["x".repeat(BLOCKED_WORD_MAX + 1)]).is_err());
        assert!(bad(vec!["x".into(); BLOCKED_WORDS_MAX + 1]).is_err());
        assert!(bad(vec!["gold".into()]).is_ok());
    }
}
