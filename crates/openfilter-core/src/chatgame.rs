//! Chat games: trivia, guess the number and a lottery, played in the game's
//! public chat. The filter asks through the game server's notices, hears the
//! answers in the chat it already reads, and gives the prize through the
//! control API.
//!
//! This module holds the games operators made and plays one: it is given
//! what was said and the time, and answers with what to do ([`Do`]). The
//! program sends the notices and the prizes. Chance comes from a seed the
//! program passes in, so every game can be played again exactly in a test.

use serde::{Deserialize, Serialize};

use crate::automation::{Balance, ITEM_COUNT_MAX, PLUS_MAX, SILK_MAX};
use crate::reward::{ItemGift, SilkGift};

/// The most games kept.
pub const GAMES_MAX: usize = 50;
/// The longest name, in characters.
pub const NAME_MAX: usize = 64;
/// The most questions a trivia game holds.
pub const QUESTIONS_MAX: usize = 500;
/// The most answers a question accepts.
pub const ANSWERS_MAX: usize = 8;
/// The longest question or answer, in bytes: a notice carries it with a
/// few words more, within the game server's 512.
pub const TEXT_MAX: usize = 300;
/// The most rounds of one game.
pub const ROUNDS_MAX: u32 = 50;
/// The shortest and longest round, or time to enter a lottery, in seconds.
pub const SECONDS_MIN: u32 = 10;
/// See [`SECONDS_MIN`].
pub const SECONDS_MAX: u32 = 3_600;
/// The most lottery winners.
pub const WINNERS_MAX: u32 = 50;
/// The highest number to guess.
pub const NUMBER_MAX: u32 = 1_000_000;
/// The pause between two rounds, in seconds.
pub const PAUSE_SECS: i64 = 5;
/// The longest a notice the game makes may be, in bytes: the game server's
/// limit (TrueSRO `docs/CONTROL_API.md`, `POST /v1/notice`).
pub const NOTICE_MAX: usize = 512;

/// A trivia question and the answers taken for it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Question {
    /// The question.
    pub q: String,
    /// The answers taken, the first shown when nobody finds it. Compared
    /// without regard to case, spaces or punctuation.
    pub a: Vec<String>,
}

fn one() -> u32 {
    1
}

fn three() -> u32 {
    3
}

fn sixty() -> u32 {
    60
}

/// What is played.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Kind {
    /// A question each round, drawn from `questions`; the first right
    /// answer wins the round.
    Trivia {
        /// The questions to draw from.
        questions: Vec<Question>,
        /// How many are asked.
        #[serde(default = "three")]
        rounds: u32,
    },
    /// A number from `min` to `max` each round; the first to type it wins.
    Number {
        /// The lowest.
        #[serde(default = "one")]
        min: u32,
        /// The highest.
        max: u32,
        /// How many rounds.
        #[serde(default = "one")]
        rounds: u32,
    },
    /// Players enter by typing `word`; at the end `winners` of them are
    /// drawn, each account and each PC (or address) once.
    Lottery {
        /// What to type.
        word: String,
        /// How many win.
        #[serde(default = "one")]
        winners: u32,
    },
}

impl Kind {
    /// `trivia`, `number` or `lottery`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Kind::Trivia { .. } => "trivia",
            Kind::Number { .. } => "number",
            Kind::Lottery { .. } => "lottery",
        }
    }
}

/// What a winner gets: silk, an item, or nothing but the glory.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prize {
    /// Silk, to the winner's account, or ...
    #[serde(default)]
    pub silk: Option<SilkGift>,
    /// ... an item, into the winning character's bag.
    #[serde(default)]
    pub item: Option<ItemGift>,
}

impl Prize {
    /// The prize in words, e.g. `20 gift silk`; empty without one.
    pub fn words(&self) -> String {
        match (&self.silk, &self.item) {
            (Some(silk), _) => format!(
                "{} {}",
                silk.amount,
                match silk.balance {
                    Balance::Silk => "silk",
                    Balance::Gift => "gift silk",
                    Balance::Point => "silk points",
                }
            ),
            (_, Some(item)) => {
                let count = if item.count > 1 {
                    format!("{} x ", item.count)
                } else {
                    String::new()
                };
                let plus = if item.plus > 0 {
                    format!(" +{}", item.plus)
                } else {
                    String::new()
                };
                format!("{count}{}{plus}", item.item.trim())
            }
            _ => String::new(),
        }
    }

    fn validate(&self) -> Result<(), String> {
        match (&self.silk, &self.item) {
            (Some(_), Some(_)) => Err("prize: silk or an item, not both".to_string()),
            (Some(silk), None) if !(1..=SILK_MAX).contains(&silk.amount) => {
                Err(format!("prize: silk 1 to {SILK_MAX}"))
            }
            (None, Some(item)) => {
                let name = item.item.trim();
                if name.is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
                    Err("prize: the item's id or code name, 1 to 64 characters".to_string())
                } else if item.count == 0 || item.count > ITEM_COUNT_MAX {
                    Err(format!("prize: count 1 to {ITEM_COUNT_MAX}"))
                } else if item.plus > PLUS_MAX {
                    Err(format!("prize: plus 0 to {PLUS_MAX}"))
                } else {
                    Ok(())
                }
            }
            _ => Ok(()),
        }
    }
}

/// A game as an operator made it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Game {
    /// What the players are told it is, e.g. "Evening trivia".
    pub name: String,
    /// What is played.
    pub game: Kind,
    /// What each winner gets.
    #[serde(default)]
    pub prize: Prize,
    /// How long a round lasts, or how long a lottery takes entries, in
    /// seconds.
    #[serde(default = "sixty")]
    pub seconds: u32,
    /// Whether staff (the maintenance accounts) may win: off, so a game is
    /// the players'; on to try one out.
    #[serde(default)]
    pub staff: bool,
}

/// An answer as it is compared: lower case, letters and digits, one space
/// between words.
pub fn plain(text: &str) -> String {
    text.chars()
        .map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().next().unwrap_or(c)
            } else {
                ' '
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn text_ok(what: &str, text: &str) -> Result<(), String> {
    if text.trim().is_empty() || text.len() > TEXT_MAX || text.chars().any(char::is_control) {
        return Err(format!("{what}: 1 to {TEXT_MAX} bytes on one line"));
    }
    Ok(())
}

impl Game {
    /// Whether the game can be played.
    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > NAME_MAX || name.chars().any(char::is_control)
        {
            return Err(format!("name: 1 to {NAME_MAX} characters on one line"));
        }
        if !(SECONDS_MIN..=SECONDS_MAX).contains(&self.seconds) {
            return Err(format!("seconds: {SECONDS_MIN} to {SECONDS_MAX}"));
        }
        self.prize.validate()?;
        match &self.game {
            Kind::Trivia { questions, rounds } => {
                if questions.is_empty() || questions.len() > QUESTIONS_MAX {
                    return Err(format!("questions: 1 to {QUESTIONS_MAX}"));
                }
                for (i, question) in questions.iter().enumerate() {
                    let at = format!("question {}", i + 1);
                    text_ok(&at, &question.q)?;
                    if question.a.is_empty() || question.a.len() > ANSWERS_MAX {
                        return Err(format!("{at}: 1 to {ANSWERS_MAX} answers"));
                    }
                    for answer in &question.a {
                        text_ok(&format!("{at}'s answer"), answer)?;
                        if plain(answer).is_empty() {
                            return Err(format!("{at}: an answer needs a letter or a digit"));
                        }
                    }
                }
                if *rounds == 0 || *rounds > ROUNDS_MAX || *rounds as usize > questions.len() {
                    return Err(format!(
                        "rounds: 1 to {ROUNDS_MAX}, and no more than there are questions"
                    ));
                }
            }
            Kind::Number { min, max, rounds } => {
                if min >= max || *max > NUMBER_MAX {
                    return Err(format!("min below max, max at most {NUMBER_MAX}"));
                }
                if *rounds == 0 || *rounds > ROUNDS_MAX {
                    return Err(format!("rounds: 1 to {ROUNDS_MAX}"));
                }
            }
            Kind::Lottery { word, winners } => {
                let plain_word = plain(word);
                if plain_word.is_empty() || word.len() > 32 || word.chars().any(char::is_control) {
                    return Err("word: 1 to 32 bytes, with a letter or a digit".to_string());
                }
                if *winners == 0 || *winners > WINNERS_MAX {
                    return Err(format!("winners: 1 to {WINNERS_MAX}"));
                }
            }
        }
        Ok(())
    }
}

/// A game in the list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// Its number.
    pub id: u64,
    /// The game.
    pub game: Game,
    /// Who made it, or last changed it.
    pub by: String,
    /// When it was made.
    pub created_unix: i64,
}

/// The games operators made.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Games {
    entries: Vec<Entry>,
    #[serde(default)]
    last_id: u64,
}

impl Games {
    /// Every game, in the order they were made.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Game `id`.
    pub fn get(&self, id: u64) -> Option<&Entry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// Adds a game.
    pub fn add(&mut self, game: Game, by: &str, now: i64) -> Result<Entry, String> {
        game.validate()?;
        if self.entries.len() >= GAMES_MAX {
            return Err(format!("{GAMES_MAX} games are kept already: remove one"));
        }
        self.last_id += 1;
        let entry = Entry {
            id: self.last_id,
            game,
            by: by.to_string(),
            created_unix: now,
        };
        self.entries.push(entry.clone());
        Ok(entry)
    }

    /// Puts `game` in the place of game `id`. `Ok(None)` when there is no
    /// such game.
    pub fn replace(&mut self, id: u64, game: Game, by: &str) -> Result<Option<Entry>, String> {
        game.validate()?;
        let Some(entry) = self.entries.iter_mut().find(|e| e.id == id) else {
            return Ok(None);
        };
        entry.game = game;
        entry.by = by.to_string();
        Ok(Some(entry.clone()))
    }

    /// Takes game `id` out.
    pub fn remove(&mut self, id: u64) -> Option<Entry> {
        let at = self.entries.iter().position(|e| e.id == id)?;
        Some(self.entries.remove(at))
    }
}

/// A small, fast generator (SplitMix64): enough to draw questions and
/// winners fairly, from a seed the program takes from the system.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From 0 to `n - 1`, without the bias of a plain remainder.
    fn below(&mut self, n: u64) -> u64 {
        if n <= 1 {
            return 0;
        }
        let zone = u64::MAX - u64::MAX % n;
        loop {
            let x = self.next();
            if x < zone {
                return x % n;
            }
        }
    }

    fn shuffle<T>(&mut self, list: &mut [T]) {
        for i in (1..list.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            list.swap(i, j);
        }
    }
}

/// Someone who won.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Winner {
    /// The round (0 in a lottery).
    pub round: u32,
    /// The character.
    pub character: String,
    /// Its account.
    pub account: String,
}

/// What the program is to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Do {
    /// Send this notice to everyone in the game.
    Notice(String),
    /// Give the prize to this winner.
    Give(Winner),
    /// Record what happened: `started`, `won`, `unanswered`, `drawn`,
    /// `ended` or `stopped`, with a winner when there is one.
    Note {
        /// What.
        step: &'static str,
        /// The winner, when one won.
        winner: Option<Winner>,
        /// More, in words.
        detail: Option<String>,
    },
}

/// A line of the public chat, as a game hears it.
#[derive(Clone, Copy, Debug)]
pub struct Said<'a> {
    /// The character who said it.
    pub character: &'a str,
    /// Its account.
    pub account: &'a str,
    /// Its PC's tag, or its address when there is none.
    pub place: &'a str,
    /// What was said.
    pub text: &'a str,
    /// Whether it is staff.
    pub staff: bool,
}

/// A game being played.
#[derive(Clone, Debug, Serialize)]
pub struct Play {
    /// The game's number in the list.
    pub id: u64,
    /// This play's own number: what the prizes are given under.
    pub run: u64,
    /// The game's name.
    pub name: String,
    /// `trivia`, `number` or `lottery`.
    pub kind: &'static str,
    /// Who started it.
    pub by: String,
    /// When it started.
    pub started_unix: i64,
    /// The round being played, from 1; 0 for a lottery.
    pub round: u32,
    /// How many rounds.
    pub rounds: u32,
    /// When the round or the entries end, or the pause before the next
    /// round.
    pub ends_unix: i64,
    /// Between two rounds.
    pub pause: bool,
    /// The question or the challenge now, as the players were told.
    pub asked: Option<String>,
    /// The answer now: for the operators, never told to the players before
    /// the round ends.
    pub answer: Option<String>,
    /// How many have entered the lottery.
    pub entrants: usize,
    /// Who won, so far.
    pub winners: Vec<Winner>,
    /// Whether it is over.
    pub over: bool,
    #[serde(skip)]
    game: Game,
    #[serde(skip)]
    accepted: Vec<String>,
    #[serde(skip)]
    order: Vec<usize>,
    #[serde(skip)]
    entered: Vec<Winner>,
    #[serde(skip)]
    places: Vec<String>,
    #[serde(skip)]
    draw: Draw,
}

/// Names joined for a notice, within `room` bytes: `A, B and 3 more`.
fn names(winners: &[Winner], room: usize) -> String {
    let mut out = String::new();
    for (i, w) in winners.iter().enumerate() {
        let sep = if i == 0 { "" } else { ", " };
        let left = winners.len() - i;
        if out.len() + sep.len() + w.character.len() + 16 > room {
            out.push_str(&format!(" and {left} more"));
            break;
        }
        out.push_str(sep);
        out.push_str(&w.character);
    }
    out
}

/// Cut to the notice limit, on a character boundary.
fn notice(text: String) -> Do {
    if text.len() <= NOTICE_MAX {
        return Do::Notice(text);
    }
    let mut end = NOTICE_MAX;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    Do::Notice(text[..end].to_string())
}

impl Play {
    /// Starts game `id`, for `by`, at `now`, its chances drawn from `seed`.
    /// The game is taken as valid.
    pub fn start(id: u64, game: &Game, by: &str, now: i64, seed: u64) -> (Play, Vec<Do>) {
        let mut play = Play {
            id,
            run: (now as u64).wrapping_mul(1000) + id % 1000,
            name: game.name.trim().to_string(),
            kind: game.game.as_str(),
            by: by.to_string(),
            started_unix: now,
            round: 0,
            rounds: 0,
            ends_unix: now + i64::from(game.seconds),
            pause: false,
            asked: None,
            answer: None,
            entrants: 0,
            winners: Vec::new(),
            over: false,
            game: game.clone(),
            accepted: Vec::new(),
            order: Vec::new(),
            entered: Vec::new(),
            places: Vec::new(),
            draw: Draw(seed),
        };
        let prize = play.prize_words();
        let mut out = Vec::new();
        match &game.game {
            Kind::Trivia { questions, rounds } => {
                play.rounds = *rounds;
                let mut order: Vec<usize> = (0..questions.len()).collect();
                play.draw.shuffle(&mut order);
                order.truncate(*rounds as usize);
                play.order = order;
                out.push(notice(format!(
                    "{}: {} {}, {} seconds each. Answer in the chat; the first right answer wins{prize}.",
                    play.name,
                    rounds,
                    if *rounds == 1 { "question" } else { "questions" },
                    game.seconds
                )));
                out.extend(play.ask(now));
            }
            Kind::Number { rounds, .. } => {
                play.rounds = *rounds;
                out.extend(play.ask(now));
            }
            Kind::Lottery { word, winners } => {
                play.asked = Some(word.trim().to_string());
                out.push(notice(format!(
                    "{}: type {} in the chat in the next {} to enter. {} {} drawn{prize}.",
                    play.name,
                    word.trim(),
                    span(game.seconds),
                    winners,
                    if *winners == 1 {
                        "winner is"
                    } else {
                        "winners are"
                    },
                )));
            }
        }
        out.insert(
            0,
            Do::Note {
                step: "started",
                winner: None,
                detail: None,
            },
        );
        (play, out)
    }

    /// The game as it was when it started.
    pub fn game(&self) -> &Game {
        &self.game
    }

    fn prize_words(&self) -> String {
        let words = self.game.prize.words();
        if words.is_empty() {
            String::new()
        } else {
            format!(" {words}")
        }
    }

    /// The next round's question or number.
    fn ask(&mut self, now: i64) -> Vec<Do> {
        self.round += 1;
        self.pause = false;
        self.ends_unix = now + i64::from(self.game.seconds);
        let at = format!("({}/{})", self.round, self.rounds);
        let text = match &self.game.game {
            Kind::Trivia { questions, .. } => {
                let question = &questions[self.order[(self.round - 1) as usize]];
                self.accepted = question.a.iter().map(|a| plain(a)).collect();
                self.answer = Some(question.a[0].trim().to_string());
                self.asked = Some(question.q.trim().to_string());
                format!("{} {at}: {}", self.name, question.q.trim())
            }
            Kind::Number { min, max, .. } => {
                let n = u64::from(*min) + self.draw.below(u64::from(max - min) + 1);
                self.accepted = vec![n.to_string()];
                self.answer = Some(n.to_string());
                let asked = format!("a number from {min} to {max}");
                self.asked = Some(asked.clone());
                format!(
                    "{} {at}: guess {asked}! The first to type it in the chat wins{}.",
                    self.name,
                    self.prize_words()
                )
            }
            Kind::Lottery { .. } => return Vec::new(),
        };
        vec![notice(text)]
    }

    /// Whether an account already holds a ticket in this draw.
    pub fn registered(&self, account: &str) -> bool {
        let key = crate::accounts::account_key(account);
        self.entered
            .iter()
            .any(|e| crate::accounts::account_key(&e.account) == key)
    }

    /// Enter from chat or a server-confirmed menu action. The draw number
    /// binds a press to the game the character actually saw.
    pub fn register(&mut self, run: u64, player: Said<'_>, now: i64) -> Result<(), &'static str> {
        if run != self.run
            || !matches!(self.game.game, Kind::Lottery { .. })
            || self.over
            || self.pause
            || now >= self.ends_unix
        {
            return Err("That draw has closed. Refresh to see the current event.");
        }
        if player.character.is_empty() || player.account.is_empty() {
            return Err("Unable to confirm your character.");
        }
        if player.staff && !self.game.staff {
            return Err("Staff cannot enter this draw.");
        }
        if self.registered(player.account) {
            return Err("Your account has already entered.");
        }
        if !player.place.is_empty() && self.places.iter().any(|p| p == player.place) {
            return Err("This device or address has already entered.");
        }
        self.entered.push(Winner {
            round: self.round,
            character: player.character.to_string(),
            account: player.account.to_string(),
        });
        if !player.place.is_empty() {
            self.places.push(player.place.to_string());
        }
        self.entrants = self.entered.len();
        Ok(())
    }

    /// What `said` means to the game at `now`.
    pub fn heard(&mut self, said: Said<'_>, now: i64) -> Vec<Do> {
        if self.over || self.pause || now >= self.ends_unix {
            return Vec::new();
        }
        let text = plain(said.text);
        if text.is_empty() || said.character.is_empty() || (said.staff && !self.game.staff) {
            return Vec::new();
        }
        match &self.game.game {
            Kind::Lottery { word, .. } => {
                if text == plain(word) {
                    let _ = self.register(self.run, said, now);
                }
                Vec::new()
            }
            _ => {
                if !self.accepted.contains(&text) {
                    return Vec::new();
                }
                let winner = Winner {
                    round: self.round,
                    character: said.character.to_string(),
                    account: said.account.to_string(),
                };
                let answer = self.answer.clone().unwrap_or_default();
                self.winners.push(winner.clone());
                let mut out = vec![
                    notice(format!(
                        "{} got it: {answer}!{}",
                        winner.character,
                        if self.prize_words().is_empty() {
                            String::new()
                        } else {
                            format!(" They win{}.", self.prize_words())
                        }
                    )),
                    Do::Give(winner.clone()),
                    Do::Note {
                        step: "won",
                        winner: Some(winner),
                        detail: Some(format!("round {}: {answer}", self.round)),
                    },
                ];
                out.extend(self.next(now));
                out
            }
        }
    }

    /// After a round: a pause before the next, or the end.
    fn next(&mut self, now: i64) -> Vec<Do> {
        if self.round >= self.rounds {
            return self.finish();
        }
        self.pause = true;
        self.ends_unix = now + PAUSE_SECS;
        Vec::new()
    }

    fn finish(&mut self) -> Vec<Do> {
        self.over = true;
        self.pause = false;
        let mut out = Vec::new();
        let summary = if self.winners.is_empty() {
            format!("{} is over. Nobody won this time.", self.name)
        } else {
            let room = NOTICE_MAX - self.name.len() - 40;
            format!(
                "{} is over. {} {}. Thanks for playing!",
                self.name,
                if self.kind == "lottery" {
                    "Winners:"
                } else {
                    "Won by"
                },
                names(&self.winners, room)
            )
        };
        if self.kind != "lottery" {
            out.push(notice(summary));
        }
        out.push(Do::Note {
            step: "ended",
            winner: None,
            detail: Some(format!(
                "{} {}",
                self.winners.len(),
                if self.winners.len() == 1 {
                    "winner"
                } else {
                    "winners"
                }
            )),
        });
        out
    }

    /// What is due at `now`: a round that ran out, the next round after a
    /// pause, the lottery's draw.
    pub fn tick(&mut self, now: i64) -> Vec<Do> {
        if self.over || now < self.ends_unix {
            return Vec::new();
        }
        if self.pause {
            return self.ask(now);
        }
        let lottery = match &self.game.game {
            Kind::Lottery { winners, .. } => Some(*winners as usize),
            _ => None,
        };
        match lottery {
            Some(winners) => {
                let mut pool = std::mem::take(&mut self.entered);
                self.draw.shuffle(&mut pool);
                pool.truncate(winners);
                let mut out = Vec::new();
                if pool.is_empty() {
                    out.push(notice(format!(
                        "{}: nobody entered, so nobody won.",
                        self.name
                    )));
                } else {
                    let room = NOTICE_MAX - self.name.len() - 60;
                    out.push(notice(format!(
                        "{}: {} entered. {} {}{}!",
                        self.name,
                        self.entrants,
                        if pool.len() == 1 {
                            "The winner is"
                        } else {
                            "The winners are"
                        },
                        names(&pool, room),
                        if self.prize_words().is_empty() {
                            String::new()
                        } else {
                            format!(", each winning{}", self.prize_words())
                        }
                    )));
                    for winner in &pool {
                        out.push(Do::Give(winner.clone()));
                        out.push(Do::Note {
                            step: "drawn",
                            winner: Some(winner.clone()),
                            detail: None,
                        });
                    }
                }
                self.winners = pool;
                out.extend(self.finish());
                out
            }
            None => {
                let answer = self.answer.clone().unwrap_or_default();
                let mut out = vec![
                    notice(format!("Time is up: the answer was {answer}.")),
                    Do::Note {
                        step: "unanswered",
                        winner: None,
                        detail: Some(format!("round {}: {answer}", self.round)),
                    },
                ];
                out.extend(self.next(now));
                out
            }
        }
    }

    /// Ends it now, for an operator: nobody more wins.
    pub fn stop(&mut self) -> Vec<Do> {
        if self.over {
            return Vec::new();
        }
        self.over = true;
        vec![
            notice(format!("{} was ended early.", self.name)),
            Do::Note {
                step: "stopped",
                winner: None,
                detail: None,
            },
        ]
    }
}

/// Seconds as players read them: `90 seconds`, `5 minutes`.
fn span(seconds: u32) -> String {
    if seconds.is_multiple_of(60) {
        let m = seconds / 60;
        format!("{m} {}", if m == 1 { "minute" } else { "minutes" })
    } else {
        format!("{seconds} seconds")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn game(v: serde_json::Value) -> Game {
        let g: Game = serde_json::from_value(v).unwrap();
        g.validate().unwrap();
        g
    }

    fn said<'a>(character: &'a str, account: &'a str, place: &'a str, text: &'a str) -> Said<'a> {
        Said {
            character,
            account,
            place,
            text,
            staff: false,
        }
    }

    fn notices(dos: &[Do]) -> Vec<String> {
        dos.iter()
            .filter_map(|d| match d {
                Do::Notice(t) => Some(t.clone()),
                _ => None,
            })
            .collect()
    }

    fn given(dos: &[Do]) -> Vec<String> {
        dos.iter()
            .filter_map(|d| match d {
                Do::Give(w) => Some(w.character.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn answers_are_compared_plainly() {
        assert_eq!(plain("  The Great-Wall!! "), "the great wall");
        assert_eq!(plain("ÉCOLE"), "école");
        assert_eq!(plain("?!"), "");
    }

    #[test]
    fn a_game_that_does_not_hold_together_is_refused() {
        let bad = |v: serde_json::Value| {
            serde_json::from_value::<Game>(v)
                .map_err(|e| e.to_string())
                .and_then(|g| g.validate())
                .unwrap_err()
        };
        assert!(
            bad(json!({"name": "T", "game": {"kind": "trivia", "questions": []}}))
                .contains("questions")
        );
        assert!(
            bad(json!({"name": "T", "game": {"kind": "trivia", "rounds": 2,
            "questions": [{"q": "2+2?", "a": ["4"]}]}}))
            .contains("rounds")
        );
        assert!(bad(json!({"name": "T", "game": {"kind": "trivia",
            "questions": [{"q": "x", "a": ["?"]}]}}))
        .contains("letter"));
        assert!(
            bad(json!({"name": "N", "game": {"kind": "number", "min": 5, "max": 5}}))
                .contains("min")
        );
        assert!(
            bad(json!({"name": "L", "game": {"kind": "lottery", "word": "!!"}})).contains("word")
        );
        assert!(bad(
            json!({"name": "L", "game": {"kind": "lottery", "word": "join", "winners": 0}})
        )
        .contains("winners"));
        assert!(bad(
            json!({"name": "L", "seconds": 5, "game": {"kind": "lottery", "word": "join"}})
        )
        .contains("seconds"));
        assert!(bad(
            json!({"name": "L", "game": {"kind": "lottery", "word": "join"},
            "prize": {"silk": {"amount": 1}, "item": {"item": "X"}}})
        )
        .contains("not both"));
        assert!(
            bad(json!({"name": "L", "game": {"kind": "lottery", "word": "j", "luck": 1}}))
                .contains("luck")
        );
    }

    #[test]
    fn trivia_asks_takes_the_first_right_answer_and_moves_on() {
        let g = game(json!({"name": "Trivia night", "seconds": 30,
            "prize": {"silk": {"amount": 20, "balance": "gift"}},
            "game": {"kind": "trivia", "rounds": 2, "questions": [
                {"q": "The capital of the east?", "a": ["Jangan", "Chang'an"]},
                {"q": "Two plus two?", "a": ["4", "four"]}]}}));
        let (mut play, start) = Play::start(1, &g, "owner", 1000, 7);
        assert!(matches!(
            start[0],
            Do::Note {
                step: "started",
                ..
            }
        ));
        let told = notices(&start);
        assert!(
            told[0].contains("2 questions, 30 seconds each"),
            "{}",
            told[0]
        );
        assert!(told[0].contains("20 gift silk"), "{}", told[0]);
        assert!(told[1].starts_with("Trivia night (1/2): "), "{}", told[1]);
        let first = play.asked.clone().unwrap();
        let right = if first.contains("capital") {
            "chang an"
        } else {
            "FOUR"
        };
        let wrong = if first.contains("capital") {
            "4"
        } else {
            "jangan"
        };

        assert!(play
            .heard(said("Aria", "alice", "pc1", wrong), 1001)
            .is_empty());
        let won = play.heard(said("Bram", "bob", "pc2", right), 1002);
        assert_eq!(given(&won), ["Bram"]);
        assert!(notices(&won)[0].starts_with("Bram got it: "), "{won:?}");
        // A second right answer is too late, and the pause is quiet.
        assert!(play
            .heard(said("Aria", "alice", "pc1", right), 1003)
            .is_empty());
        assert!(play.pause);
        assert!(play.tick(1003).is_empty());
        let second = play.tick(1002 + PAUSE_SECS);
        assert!(notices(&second)[0].contains("(2/2)"));
        assert_ne!(play.asked.clone().unwrap(), first, "no question twice");

        // Nobody gets the second: the answer is told and the game ends.
        let end = play.tick(1002 + PAUSE_SECS + 30);
        let told = notices(&end);
        assert!(
            told[0].starts_with("Time is up: the answer was "),
            "{told:?}"
        );
        assert!(told[1].contains("Won by Bram"), "{told:?}");
        assert!(play.over);
        assert!(play.tick(5000).is_empty());
        assert!(play
            .heard(said("Aria", "alice", "pc1", right), 5000)
            .is_empty());
    }

    #[test]
    fn a_number_is_drawn_from_the_range_and_the_same_seed_draws_the_same() {
        let g = game(json!({"name": "Lucky number",
            "game": {"kind": "number", "min": 1, "max": 100}}));
        let (a, _) = Play::start(2, &g, "owner", 0, 42);
        let (b, _) = Play::start(2, &g, "owner", 0, 42);
        assert_eq!(a.answer, b.answer);
        for seed in 0..200 {
            let (p, _) = Play::start(2, &g, "owner", 0, seed);
            let n: u32 = p.answer.unwrap().parse().unwrap();
            assert!((1..=100).contains(&n));
        }
        let mut a = a;
        let n = a.answer.clone().unwrap();
        let won = a.heard(said("Cid", "cid", "", &format!(" {n} ")), 5);
        assert_eq!(given(&won), ["Cid"]);
        assert!(a.over, "one round");
    }

    #[test]
    fn menu_and_chat_share_one_draw_and_the_same_checks() {
        let g =
            game(json!({"name":"Night draw","seconds":20,"game":{"kind":"lottery","word":"join"}}));
        let (mut p, _) = Play::start(1, &g, "host", 100, 4);
        let a = || said("Aria", "a", "pc1", "");
        assert!(p.register(p.run + 1, a(), 105).is_err());
        assert!(p.register(p.run, Said { staff: true, ..a() }, 105).is_err());
        assert_eq!(p.register(p.run, a(), 105), Ok(()));
        p.heard(said("Other", "A", "other", "join"), 106);
        p.heard(said("Bob", "b", "pc2", "join"), 107);
        assert!(p.register(p.run, said("Cid", "c", "pc2", ""), 108).is_err());
        assert!(p
            .register(p.run, said("Dora", "B", "pc3", ""), 109)
            .is_err());
        assert!(p.register(p.run, said("Cid", "c", "pc3", ""), 120).is_err());
        assert_eq!(p.entrants, 2);
        assert_eq!(given(&p.tick(120)).len(), 1);
        assert!(p.register(p.run, a(), 121).is_err());
    }

    #[test]
    fn a_lottery_takes_each_account_and_pc_once_and_draws_from_them() {
        let g = game(json!({"name": "Lottery", "seconds": 300,
            "prize": {"item": {"item": "ITEM_TICKET", "count": 2}},
            "game": {"kind": "lottery", "word": "!join", "winners": 2}}));
        let (mut play, start) = Play::start(3, &g, "owner", 0, 9);
        assert!(notices(&start)[0].contains("type !join in the chat in the next 5 minutes"));
        play.heard(said("Aria", "alice", "pc1", "join"), 1);
        play.heard(said("Aria2", "ALICE", "pc9", "!join"), 2);
        play.heard(said("Mule", "mule", "pc1", "!join"), 3);
        play.heard(said("Bram", "bob", "pc2", "!join please"), 4);
        play.heard(said("Bram", "bob", "pc2", "!JOIN"), 5);
        play.heard(said("Cid", "cid", "", "!join"), 6);
        assert_eq!(play.entrants, 3, "alice once, pc1 once: Aria, Bram, Cid");
        assert!(play.tick(299).is_empty());
        let drawn = play.tick(300);
        let won = given(&drawn);
        assert_eq!(won.len(), 2);
        assert!(won
            .iter()
            .all(|w| ["Aria", "Bram", "Cid"].contains(&w.as_str())));
        let told = notices(&drawn);
        assert!(told[0].contains("3 entered"), "{told:?}");
        assert!(told[0].contains("each winning 2 x ITEM_TICKET"), "{told:?}");
        assert!(play.over);

        let (mut empty, _) = Play::start(3, &g, "owner", 0, 9);
        let none = empty.tick(300);
        assert!(given(&none).is_empty());
        assert!(notices(&none)[0].contains("nobody entered"));
    }

    #[test]
    fn staff_win_only_when_the_game_lets_them() {
        let players = game(json!({"name": "N", "game": {"kind": "number", "max": 10}}));
        let (mut play, _) = Play::start(5, &players, "owner", 0, 3);
        let n = play.answer.clone().unwrap();
        let mut gm = said("[GM]Ann", "staff1", "", &n);
        gm.staff = true;
        assert!(play.heard(gm, 1).is_empty());
        assert_eq!(
            given(&play.heard(said("Aria", "alice", "", &n), 2)),
            ["Aria"]
        );

        let mut open = players.clone();
        open.staff = true;
        let (mut play, _) = Play::start(5, &open, "owner", 0, 3);
        assert_eq!(given(&play.heard(gm, 1)), ["[GM]Ann"]);
    }

    #[test]
    fn a_stopped_game_gives_nothing_more() {
        let g = game(json!({"name": "N", "game": {"kind": "number", "max": 10}}));
        let (mut play, _) = Play::start(4, &g, "owner", 0, 1);
        let stopped = play.stop();
        assert!(notices(&stopped)[0].contains("ended early"));
        let n = play.answer.clone().unwrap();
        assert!(play.heard(said("A", "a", "", &n), 1).is_empty());
        assert!(play.stop().is_empty());
    }

    #[test]
    fn the_list_keeps_numbers_and_limits() {
        let g = game(json!({"name": "N", "game": {"kind": "number", "max": 10}}));
        let mut games = Games::default();
        let a = games.add(g.clone(), "owner", 0).unwrap();
        let b = games.add(g.clone(), "owner", 0).unwrap();
        assert_eq!((a.id, b.id), (1, 2));
        assert!(games.remove(1).is_some());
        assert_eq!(games.add(g.clone(), "owner", 0).unwrap().id, 3);
        assert!(games.replace(9, g.clone(), "owner").unwrap().is_none());
        for _ in 0..GAMES_MAX - 2 {
            games.add(g.clone(), "owner", 0).unwrap();
        }
        assert!(games.add(g, "owner", 0).is_err());
    }

    #[test]
    fn many_winners_fit_in_a_notice() {
        let w: Vec<Winner> = (0..60)
            .map(|i| Winner {
                round: 0,
                character: format!("Character_{i:03}"),
                account: format!("a{i}"),
            })
            .collect();
        let text = names(&w, 300);
        assert!(text.len() <= 300, "{}", text.len());
        assert!(text.ends_with("more"), "{text}");
    }
}
