//! Chat rules: who is muted, which words are refused, how long a line may
//! be, and which lines are kept for the chat log.
//!
//! The filter reads the chat a client sends (`0x00A5`, `0x00A8`; see
//! [`crate::opensro::chat_sent`]). A line the rules refuse is dropped: it
//! does not reach the server, and the sender is told nothing.

use std::collections::HashMap;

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
}

impl ChatConfig {
    /// Why these rules cannot be used (`Ok` when they can).
    pub fn validate(&self) -> Result<(), String> {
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
}

impl ChatRefusal {
    /// The refusal's name in events.
    pub fn as_str(&self) -> &'static str {
        match self {
            ChatRefusal::Muted => "chat_muted",
            ChatRefusal::Word => "chat_word",
            ChatRefusal::TooLong => "chat_length",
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
    /// are who sent it, as far as the connection has said.
    pub fn check(
        &self,
        account: Option<&str>,
        character: Option<&str>,
        line: &ChatSent,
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
            rules.check(Some("pain"), Some("Nagato"), &hi, 50),
            Err(ChatRefusal::Muted)
        );
        assert_eq!(
            rules.check(Some("Obito"), Some("TOBI"), &hi, 50),
            Err(ChatRefusal::Muted)
        );
        // An account's mute is not a character's of the same name.
        assert_eq!(rules.check(Some("Obito"), Some("Pain"), &hi, 50), Ok(()));
        assert_eq!(rules.check(None, None, &hi, 50), Ok(()));
        // Run out: no longer in force, even before it is swept.
        assert_eq!(rules.check(Some("Pain"), None, &hi, 100), Ok(()));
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
        assert_eq!(rules.check(None, None, &line("hello all"), 0), Ok(()));
        assert_eq!(
            rules.check(None, None, &line("buy GOLD4SALE.x"), 0),
            Err(ChatRefusal::Word)
        );
        assert_eq!(
            rules.check(None, None, &line("Cheap Silk here"), 0),
            Err(ChatRefusal::Word)
        );
        assert_eq!(
            rules.check(None, None, &line(&"a".repeat(21)), 0),
            Err(ChatRefusal::TooLong)
        );
        assert_eq!(rules.check(None, None, &line(&"a".repeat(20)), 0), Ok(()));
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
