//! Operations planned ahead: game server rules changed for a while (double
//! experience for a weekend, then back), maintenance at a set time with
//! warnings before it, a notice. Once or every so many days.
//!
//! This module only decides what is due. The program asks [`Schedule::due`]
//! with the time now, carries out each [`Step`], and tells the schedule what
//! it will have to put back ([`Schedule::set_undo`]) or that a start could
//! not be made ([`Schedule::abandon`]).
//!
//! Times are Unix seconds. A repeat adds whole days: across a change to or
//! from daylight-saving time the local hour it runs at moves by one
//! (DECIDED: the filter carries no time-zone database).

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::reward::Handout;

/// The most plans kept, finished ones included.
pub const MAX_ENTRIES: usize = 100;
/// The longest name, in characters.
pub const NAME_MAX: usize = 64;
/// The longest notice, in bytes: the game server's own limit for a notice
/// (OpenSRO `docs/CONTROL_API.md`, `POST /v1/notice`).
pub const TEXT_MAX_BYTES: usize = 512;
/// The most warnings before a start.
pub const WARNINGS_MAX: usize = 6;
/// The earliest warning, in minutes before the start.
pub const WARN_MINUTES_MAX: u32 = 1440;
/// The most rules one plan changes.
pub const SETTINGS_MAX: usize = 20;
/// The longest repeat, in days.
pub const EVERY_DAYS_MAX: u32 = 365;
/// The longest a plan may run, in seconds: 31 days.
pub const DURATION_MAX_SECS: u64 = 31 * 86_400;
/// How late a plan without an end may still start, in seconds: the filter
/// may have been stopped when it was due.
pub const LATE_START_SECS: i64 = 3600;
/// How late a warning is still given, in seconds. Later ones are skipped,
/// so a filter that was down does not send them all at once.
pub const LATE_WARNING_SECS: i64 = 120;
/// How far in the past a new plan that does not repeat may start: the
/// panel's clock and the filter's differ a little.
pub const PAST_START_SECS: i64 = 300;
/// How long a finished plan stays in the list, in seconds.
pub const KEEP_FINISHED_SECS: i64 = 30 * 86_400;

/// What a plan does.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    /// Sets game server rules (`GET /v1/settings` names) for the time it
    /// runs. At the end each is put back as it was before: the value it had
    /// been changed to, or the server's own.
    Settings {
        /// The rules and their values, as the control API takes them.
        set: Map<String, Value>,
    },
    /// Turns the filter's maintenance on for the time it runs: only staff
    /// log in. At the end it is turned off again, unless it was on before.
    Maintenance {
        /// Also disconnect the players online when it starts.
        #[serde(default)]
        kick: bool,
    },
    /// Only a notice: `start_text`.
    Notice,
    /// Gives silk or an item to everyone in the world at the start, as
    /// [`Handout`] says. Each run is a hand-out of its own: a player gets it
    /// once a run however often the program tries.
    Handout {
        /// What is given and to whom. Its `request_id` is left out: each run
        /// has its own. It is never a dry run.
        handout: Handout,
    },
    /// Starts a chat game (`openfilter_core::chatgame`) from the list, by
    /// its number. It ends by itself.
    ChatGame {
        /// The game's number.
        game: u64,
    },
}

impl Action {
    /// The action's name: `settings`, `maintenance` or `notice`.
    pub fn kind(&self) -> &'static str {
        match self {
            Action::Settings { .. } => "settings",
            Action::Maintenance { .. } => "maintenance",
            Action::Notice => "notice",
            Action::Handout { .. } => "handout",
            Action::ChatGame { .. } => "chat_game",
        }
    }
}

/// What an operator plans.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    /// What the operators call it, e.g. "Double experience weekend".
    pub name: String,
    /// What it does.
    pub action: Action,
    /// When it starts.
    pub start_unix: i64,
    /// How long it runs. `None`: it is done at once and nothing is put back.
    #[serde(default)]
    pub duration_secs: Option<u64>,
    /// Every so many days it runs again. `None`: once.
    #[serde(default)]
    pub every_days: Option<u32>,
    /// Notices this many minutes before the start.
    #[serde(default)]
    pub warn_minutes: Vec<u32>,
    /// The warning's text; `{minutes}` becomes the minutes left.
    #[serde(default)]
    pub warn_text: Option<String>,
    /// A notice at the start.
    #[serde(default)]
    pub start_text: Option<String>,
    /// A notice at the end.
    #[serde(default)]
    pub end_text: Option<String>,
}

fn check_text(what: &str, text: &Option<String>) -> Result<(), String> {
    let Some(text) = text else { return Ok(()) };
    if text.trim().is_empty() {
        return Err(format!("{what}: empty; leave it out instead"));
    }
    if text.len() > TEXT_MAX_BYTES {
        return Err(format!("{what}: at most {TEXT_MAX_BYTES} bytes"));
    }
    if text.chars().any(char::is_control) {
        return Err(format!("{what}: one line, without control characters"));
    }
    Ok(())
}

impl Plan {
    /// Whether the plan holds together. Whether the game server accepts its
    /// rules' values is only known when it starts.
    pub fn validate(&self) -> Result<(), String> {
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > NAME_MAX || name.chars().any(char::is_control)
        {
            return Err(format!("name: 1 to {NAME_MAX} characters on one line"));
        }
        if self.start_unix <= 0 {
            return Err("start_unix: a time is needed".to_string());
        }
        check_text("warn_text", &self.warn_text)?;
        check_text("start_text", &self.start_text)?;
        check_text("end_text", &self.end_text)?;
        match &self.action {
            Action::Settings { set } => {
                if set.is_empty() {
                    return Err("set: name at least one rule".to_string());
                }
                if set.len() > SETTINGS_MAX {
                    return Err(format!("set: at most {SETTINGS_MAX} rules"));
                }
                if let Some(bad) = set.keys().find(|k| {
                    k.is_empty()
                        || k.len() > 64
                        || !k
                            .bytes()
                            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                }) {
                    return Err(format!("set: {bad:?} is not a rule's name"));
                }
            }
            Action::Notice => {
                if self.start_text.is_none() {
                    return Err("a notice needs start_text".to_string());
                }
                if self.duration_secs.is_some() {
                    return Err("a notice has no length".to_string());
                }
            }
            Action::Maintenance { .. } => {}
            Action::Handout { handout } => {
                if self.duration_secs.is_some() {
                    return Err("a hand-out has no length".to_string());
                }
                if !handout.request_id.is_empty() {
                    return Err("handout: leave request_id out; each run has its own".to_string());
                }
                if handout.dry_run {
                    return Err("handout: a planned hand-out is never a dry run".to_string());
                }
                let mut check = handout.clone();
                check.request_id = "plan".to_string();
                check.validate().map_err(|e| format!("handout: {e}"))?;
            }
            Action::ChatGame { game } => {
                if self.duration_secs.is_some() {
                    return Err("a chat game has no length: it ends by itself".to_string());
                }
                if *game == 0 {
                    return Err("game: a chat game's number".to_string());
                }
            }
        }
        if let Some(d) = self.duration_secs {
            if d == 0 || d > DURATION_MAX_SECS {
                return Err(format!("duration_secs: 1 to {DURATION_MAX_SECS} (31 days)"));
            }
        } else if self.end_text.is_some() {
            return Err("end_text needs a duration: without one there is no end".to_string());
        }
        if let Some(days) = self.every_days {
            if days == 0 || days > EVERY_DAYS_MAX {
                return Err(format!("every_days: 1 to {EVERY_DAYS_MAX}"));
            }
            if self
                .duration_secs
                .is_some_and(|d| d >= u64::from(days) * 86_400)
            {
                return Err(
                    "it would still be running when it comes round again: shorten it or repeat less often"
                        .to_string(),
                );
            }
        }
        if self.warn_minutes.len() > WARNINGS_MAX {
            return Err(format!("warn_minutes: at most {WARNINGS_MAX}"));
        }
        let distinct: BTreeSet<u32> = self.warn_minutes.iter().copied().collect();
        if distinct.len() != self.warn_minutes.len()
            || self
                .warn_minutes
                .iter()
                .any(|&m| m == 0 || m > WARN_MINUTES_MAX)
        {
            return Err(format!(
                "warn_minutes: each 1 to {WARN_MINUTES_MAX}, each once"
            ));
        }
        if !self.warn_minutes.is_empty() && self.warn_text.is_none() {
            return Err("warn_minutes needs warn_text".to_string());
        }
        Ok(())
    }

    fn period(&self) -> Option<i64> {
        self.every_days.map(|d| i64::from(d) * 86_400)
    }

    /// How long after its start an occurrence can still be begun.
    fn grace(&self) -> i64 {
        self.duration_secs
            .map_or(LATE_START_SECS, |d| d.min(i64::MAX as u64) as i64)
    }
}

/// A plan while it runs.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Running {
    /// When this run was due to start.
    pub started_unix: i64,
    /// When it ends.
    pub ends_unix: i64,
    /// What the program needs to put things back, as it recorded it.
    #[serde(default)]
    pub undo: Value,
}

/// A plan in the schedule.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Its number.
    pub id: u64,
    /// What was planned.
    pub plan: Plan,
    /// Who planned it.
    pub by: String,
    /// When.
    pub created_unix: i64,
    /// When it starts next, or the start of the run going on. `None`: it is
    /// finished.
    pub next_unix: Option<i64>,
    /// When it last started, ended or was missed.
    #[serde(default)]
    pub last_unix: Option<i64>,
    /// The warnings already given before `next_unix`, in minutes.
    #[serde(default)]
    pub warned: Vec<u32>,
    /// While it runs.
    #[serde(default)]
    pub running: Option<Running>,
}

impl Entry {
    /// Moves on past the run that was due at `from`: to the next repeat that
    /// has not wholly gone by at `now`, or to finished.
    fn advance(&mut self, from: i64, now: i64) {
        self.warned.clear();
        self.next_unix = self.plan.period().map(|period| {
            let mut next = from + period;
            while next + self.plan.grace() <= now {
                next += period;
            }
            next
        });
    }

    fn settings_keys(&self) -> Vec<&str> {
        match &self.plan.action {
            Action::Settings { set } => set.keys().map(String::as_str).collect(),
            _ => Vec::new(),
        }
    }
}

/// What is due.
#[derive(Clone, Debug, PartialEq)]
pub enum StepKind {
    /// A warning: this many minutes are left.
    Warn {
        /// The minutes left.
        minutes: u32,
    },
    /// The plan starts. Without a duration, this is all it does.
    Start,
    /// The plan ends: put back what [`Step::undo`] says.
    End,
    /// Its time went by while the filter was not running.
    Missed,
    /// It would change a rule another running plan holds, so it was not
    /// started.
    Conflict {
        /// The other plan's name.
        with: String,
    },
}

/// One thing for the program to do.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    /// The plan, as it stood when the step was decided.
    pub entry: Entry,
    /// What to do.
    pub kind: StepKind,
    /// For an end: what was recorded at the start.
    pub undo: Value,
}

/// The plans.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    entries: Vec<Entry>,
    #[serde(default)]
    last_id: u64,
}

impl Schedule {
    /// Every plan, in the order they were made.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Adds a plan. One that does not repeat may not start in the past; one
    /// that does is moved on to its next start.
    pub fn add(&mut self, plan: Plan, by: &str, now: i64) -> Result<Entry, String> {
        plan.validate()?;
        self.prune(now);
        if self.entries.len() >= MAX_ENTRIES {
            return Err(format!(
                "the schedule holds {MAX_ENTRIES} plans already: remove some"
            ));
        }
        let mut next = plan.start_unix;
        if next < now - PAST_START_SECS {
            let Some(period) = plan.period() else {
                return Err("it starts in the past".to_string());
            };
            while next < now {
                next += period;
            }
        }
        self.last_id += 1;
        let entry = Entry {
            id: self.last_id,
            plan,
            by: by.to_string(),
            created_unix: now,
            next_unix: Some(next),
            last_unix: None,
            warned: Vec::new(),
            running: None,
        };
        self.entries.push(entry.clone());
        Ok(entry)
    }

    /// Takes a plan out. When it was running, the step that ends it comes
    /// with it: what it changed must still be put back.
    pub fn remove(&mut self, id: u64) -> Option<(Entry, Option<Step>)> {
        let at = self.entries.iter().position(|e| e.id == id)?;
        let entry = self.entries.remove(at);
        let end = entry.running.as_ref().map(|running| Step {
            entry: entry.clone(),
            kind: StepKind::End,
            undo: running.undo.clone(),
        });
        Some((entry, end))
    }

    /// Ends a running plan now. A plan that repeats comes round again as
    /// usual.
    pub fn stop(&mut self, id: u64, now: i64) -> Result<Step, String> {
        let entry = self
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .ok_or("there is no such plan")?;
        let snapshot = entry.clone();
        let running = entry.running.take().ok_or("it is not running")?;
        let step = Step {
            entry: snapshot,
            kind: StepKind::End,
            undo: running.undo,
        };
        entry.last_unix = Some(now);
        entry.advance(running.started_unix, now);
        Ok(step)
    }

    /// Records what the run of plan `id` that started at `started_unix` must
    /// put back at its end.
    pub fn set_undo(&mut self, id: u64, started_unix: i64, undo: Value) {
        if let Some(running) = self
            .entries
            .iter_mut()
            .find(|e| e.id == id)
            .and_then(|e| e.running.as_mut())
            .filter(|r| r.started_unix == started_unix)
        {
            running.undo = undo;
        }
    }

    /// The start of plan `id`'s run at `started_unix` could not be made:
    /// there is nothing to end, and it moves on to its next run.
    pub fn abandon(&mut self, id: u64, started_unix: i64, now: i64) {
        if let Some(entry) = self.entries.iter_mut().find(|e| {
            e.id == id
                && e.running
                    .as_ref()
                    .is_some_and(|r| r.started_unix == started_unix)
        }) {
            entry.running = None;
            entry.advance(started_unix, now);
        }
    }

    /// The end of plan `id`'s run that started at `started_unix` could not
    /// be made (the game server did not answer): it is tried again at
    /// `again_unix`, with the same `undo`. The plan's next run stays as it
    /// was moved on to. `false` when the plan is no longer there.
    pub fn retry_end(&mut self, id: u64, started_unix: i64, undo: Value, again_unix: i64) -> bool {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|e| e.id == id && e.running.is_none())
        else {
            return false;
        };
        entry.running = Some(Running {
            started_unix,
            ends_unix: again_unix,
            undo,
        });
        true
    }

    /// Drops plans finished more than [`KEEP_FINISHED_SECS`] ago.
    pub fn prune(&mut self, now: i64) {
        self.entries.retain(|e| {
            e.next_unix.is_some()
                || e.running.is_some()
                || e.last_unix.unwrap_or(e.created_unix) > now - KEEP_FINISHED_SECS
        });
    }

    /// What is due at `now`, in the order of the plans. The schedule is
    /// moved on as if each step were done; the program reports a start it
    /// could not make with [`Schedule::abandon`].
    pub fn due(&mut self, now: i64) -> Vec<Step> {
        let mut steps = Vec::new();
        // The rules held by plans that run, and by which.
        let mut held: Vec<(u64, String, Vec<String>)> = self
            .entries
            .iter()
            .filter(|e| e.running.is_some())
            .map(|e| {
                let keys = e.settings_keys().into_iter().map(String::from).collect();
                (e.id, e.plan.name.clone(), keys)
            })
            .collect();
        for entry in &mut self.entries {
            if let Some(running) = &entry.running {
                if now >= running.ends_unix {
                    let started = running.started_unix;
                    let undo = running.undo.clone();
                    let snapshot = entry.clone();
                    entry.running = None;
                    entry.last_unix = Some(now);
                    held.retain(|(id, _, _)| *id != entry.id);
                    steps.push(Step {
                        entry: snapshot,
                        kind: StepKind::End,
                        undo,
                    });
                    entry.advance(started, now);
                }
                continue;
            }
            let Some(next) = entry.next_unix else {
                continue;
            };
            if now < next {
                // The warnings whose time has come; only the latest is
                // given, and only when it is not stale.
                let mut give: Option<u32> = None;
                for &minutes in &entry.plan.warn_minutes {
                    if entry.warned.contains(&minutes) {
                        continue;
                    }
                    let at = next - i64::from(minutes) * 60;
                    if now >= at {
                        entry.warned.push(minutes);
                        if now - at <= LATE_WARNING_SECS {
                            give = Some(give.map_or(minutes, |g| g.min(minutes)));
                        }
                    }
                }
                if let Some(minutes) = give {
                    steps.push(Step {
                        entry: entry.clone(),
                        kind: StepKind::Warn { minutes },
                        undo: Value::Null,
                    });
                }
                continue;
            }
            entry.last_unix = Some(now);
            if now - next >= entry.plan.grace() {
                steps.push(Step {
                    entry: entry.clone(),
                    kind: StepKind::Missed,
                    undo: Value::Null,
                });
                entry.advance(next, now);
                continue;
            }
            let keys: Vec<String> = entry
                .settings_keys()
                .into_iter()
                .map(String::from)
                .collect();
            if let Some((_, with, _)) = held
                .iter()
                .find(|(_, _, theirs)| keys.iter().any(|k| theirs.contains(k)))
            {
                steps.push(Step {
                    entry: entry.clone(),
                    kind: StepKind::Conflict { with: with.clone() },
                    undo: Value::Null,
                });
                entry.advance(next, now);
                continue;
            }
            match entry.plan.duration_secs {
                Some(duration) => {
                    entry.running = Some(Running {
                        started_unix: next,
                        ends_unix: next + duration as i64,
                        undo: Value::Null,
                    });
                    held.push((entry.id, entry.plan.name.clone(), keys));
                    steps.push(Step {
                        entry: entry.clone(),
                        kind: StepKind::Start,
                        undo: Value::Null,
                    });
                }
                None => {
                    steps.push(Step {
                        entry: entry.clone(),
                        kind: StepKind::Start,
                        undo: Value::Null,
                    });
                    entry.advance(next, now);
                }
            }
        }
        steps
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const HOUR: i64 = 3600;
    const DAY: i64 = 86_400;
    const T0: i64 = 1_800_000_000;

    fn rates(start: i64, hours: u64) -> Plan {
        Plan {
            name: "Double experience".into(),
            action: Action::Settings {
                set: json!({"exp_rate": 2}).as_object().unwrap().clone(),
            },
            start_unix: start,
            duration_secs: Some(hours * 3600),
            every_days: None,
            warn_minutes: Vec::new(),
            warn_text: None,
            start_text: Some("Double experience has begun.".into()),
            end_text: Some("Double experience is over.".into()),
        }
    }

    fn kinds(steps: &[Step]) -> Vec<StepKind> {
        steps.iter().map(|s| s.kind.clone()).collect()
    }

    #[test]
    fn a_plan_starts_ends_and_puts_back_what_it_recorded() {
        let mut s = Schedule::default();
        let e = s.add(rates(T0 + HOUR, 2), "owner", T0).unwrap();
        assert!(s.due(T0).is_empty());
        assert!(s.due(T0 + HOUR - 1).is_empty());
        let start = s.due(T0 + HOUR);
        assert_eq!(kinds(&start), [StepKind::Start]);
        s.set_undo(e.id, T0 + HOUR, json!({"exp_rate": null}));
        // Asked again, nothing more is due until the end.
        assert!(s.due(T0 + HOUR + 5).is_empty());
        let end = s.due(T0 + 3 * HOUR);
        assert_eq!(kinds(&end), [StepKind::End]);
        assert_eq!(end[0].undo, json!({"exp_rate": null}));
        // Once only: it is finished.
        assert_eq!(s.entries()[0].next_unix, None);
        assert!(s.due(T0 + 10 * DAY).is_empty());
    }

    #[test]
    fn warnings_come_before_the_start_and_a_stale_one_is_skipped() {
        let mut s = Schedule::default();
        let mut plan = rates(T0 + HOUR, 1);
        plan.action = Action::Maintenance { kick: true };
        plan.warn_minutes = vec![10, 5, 1];
        plan.warn_text = Some("Maintenance in {minutes} minutes.".into());
        s.add(plan, "owner", T0).unwrap();
        assert!(s.due(T0 + HOUR - 11 * 60).is_empty());
        assert_eq!(
            kinds(&s.due(T0 + HOUR - 10 * 60)),
            [StepKind::Warn { minutes: 10 }]
        );
        assert!(s.due(T0 + HOUR - 9 * 60).is_empty());
        // Down from 6 minutes before to 30 seconds before: the 5 is stale,
        // the 1 is given, and only once.
        assert_eq!(
            kinds(&s.due(T0 + HOUR - 30)),
            [StepKind::Warn { minutes: 1 }]
        );
        assert!(s.due(T0 + HOUR - 20).is_empty());
        assert_eq!(kinds(&s.due(T0 + HOUR)), [StepKind::Start]);
    }

    #[test]
    fn a_repeat_comes_round_again_and_a_missed_run_is_said() {
        let mut s = Schedule::default();
        let mut plan = rates(T0 + HOUR, 2);
        plan.every_days = Some(7);
        let e = s.add(plan, "owner", T0).unwrap();
        assert_eq!(kinds(&s.due(T0 + HOUR)), [StepKind::Start]);
        assert_eq!(kinds(&s.due(T0 + 3 * HOUR)), [StepKind::End]);
        assert_eq!(s.entries()[0].next_unix, Some(T0 + HOUR + 7 * DAY));
        // The filter was down for the whole of the next run.
        assert_eq!(kinds(&s.due(T0 + 7 * DAY + 4 * HOUR)), [StepKind::Missed]);
        assert_eq!(s.entries()[0].next_unix, Some(T0 + HOUR + 14 * DAY));
        // Back during a run: it starts late, and ends on time.
        assert_eq!(kinds(&s.due(T0 + 14 * DAY + 2 * HOUR)), [StepKind::Start]);
        assert_eq!(
            s.entries()[0].running.as_ref().unwrap().ends_unix,
            T0 + 14 * DAY + 3 * HOUR
        );
        // Stopped early, it still comes round the week after.
        let stop = s.stop(e.id, T0 + 14 * DAY + 2 * HOUR + 60).unwrap();
        assert_eq!(stop.kind, StepKind::End);
        assert_eq!(s.entries()[0].next_unix, Some(T0 + HOUR + 21 * DAY));
        assert!(s.stop(e.id, T0 + 15 * DAY).is_err());
    }

    #[test]
    fn two_plans_do_not_hold_the_same_rule_at_once() {
        let mut s = Schedule::default();
        s.add(rates(T0 + HOUR, 3), "owner", T0).unwrap();
        let mut other = rates(T0 + 2 * HOUR, 1);
        other.name = "Happy hour".into();
        s.add(other, "owner", T0).unwrap();
        let mut gold = rates(T0 + 2 * HOUR, 1);
        gold.name = "Gold".into();
        gold.action = Action::Settings {
            set: json!({"gold_rate": 3}).as_object().unwrap().clone(),
        };
        s.add(gold, "owner", T0).unwrap();
        assert_eq!(kinds(&s.due(T0 + HOUR)), [StepKind::Start]);
        assert_eq!(
            kinds(&s.due(T0 + 2 * HOUR)),
            [
                StepKind::Conflict {
                    with: "Double experience".into()
                },
                StepKind::Start
            ]
        );
    }

    #[test]
    fn a_failed_start_leaves_nothing_to_end_and_removing_a_run_ends_it() {
        let mut s = Schedule::default();
        let e = s.add(rates(T0 + HOUR, 2), "owner", T0).unwrap();
        s.due(T0 + HOUR);
        s.abandon(e.id, T0 + HOUR, T0 + HOUR);
        assert!(s.due(T0 + 3 * HOUR).is_empty());

        let e = s.add(rates(T0 + 4 * HOUR, 2), "owner", T0).unwrap();
        s.due(T0 + 4 * HOUR);
        s.set_undo(e.id, T0 + 4 * HOUR, json!({"exp_rate": 1}));
        let (removed, end) = s.remove(e.id).unwrap();
        assert_eq!(removed.id, e.id);
        let end = end.unwrap();
        assert_eq!(end.kind, StepKind::End);
        assert_eq!(end.undo, json!({"exp_rate": 1}));
        assert!(s.remove(e.id).is_none());
    }

    #[test]
    fn an_end_that_failed_is_tried_again() {
        let mut s = Schedule::default();
        let mut plan = rates(T0 + HOUR, 2);
        plan.every_days = Some(7);
        let e = s.add(plan, "owner", T0).unwrap();
        s.due(T0 + HOUR);
        s.set_undo(e.id, T0 + HOUR, json!({"exp_rate": null}));
        let end = s.due(T0 + 3 * HOUR);
        assert_eq!(kinds(&end), [StepKind::End]);
        // The step knows which run it ends.
        assert_eq!(
            end[0].entry.running.as_ref().unwrap().started_unix,
            T0 + HOUR
        );
        assert!(s.retry_end(e.id, T0 + HOUR, end[0].undo.clone(), T0 + 3 * HOUR + 60));
        assert!(s.due(T0 + 3 * HOUR + 30).is_empty());
        let again = s.due(T0 + 3 * HOUR + 60);
        assert_eq!(kinds(&again), [StepKind::End]);
        assert_eq!(again[0].undo, json!({"exp_rate": null}));
        // And the week after is still planned.
        assert_eq!(s.entries()[0].next_unix, Some(T0 + HOUR + 7 * DAY));
    }

    #[test]
    fn a_plan_without_an_end_starts_once_and_late_only_a_little() {
        let mut s = Schedule::default();
        let notice = Plan {
            name: "Vote".into(),
            action: Action::Notice,
            start_unix: T0 + HOUR,
            duration_secs: None,
            every_days: Some(1),
            warn_minutes: Vec::new(),
            warn_text: None,
            start_text: Some("Vote for us!".into()),
            end_text: None,
        };
        s.add(notice, "owner", T0).unwrap();
        assert_eq!(kinds(&s.due(T0 + HOUR + 30)), [StepKind::Start]);
        assert!(s.entries()[0].running.is_none());
        assert_eq!(s.entries()[0].next_unix, Some(T0 + HOUR + DAY));
        // Two hours late is too late for a notice.
        assert_eq!(kinds(&s.due(T0 + DAY + 3 * HOUR)), [StepKind::Missed]);
    }

    #[test]
    fn a_planned_hand_out_has_no_length_and_no_id_of_its_own() {
        let plan = |handout: serde_json::Value, duration: Option<u64>| Plan {
            name: "Weekend silk".into(),
            action: Action::Handout {
                handout: serde_json::from_value(handout).unwrap(),
            },
            start_unix: T0 + HOUR,
            duration_secs: duration,
            every_days: Some(7),
            warn_minutes: Vec::new(),
            warn_text: None,
            start_text: Some("Silk for everyone online!".into()),
            end_text: None,
        };
        let silk = json!({"silk": {"amount": 50, "balance": "gift"}, "min_level": 20});
        let ok = plan(silk.clone(), None);
        assert_eq!(ok.validate(), Ok(()));
        assert_eq!(ok.action.kind(), "handout");
        assert!(plan(silk.clone(), Some(HOUR as u64))
            .validate()
            .unwrap_err()
            .contains("no length"));
        let mut with_id = silk.clone();
        with_id["request_id"] = json!("panel-1");
        assert!(plan(with_id, None)
            .validate()
            .unwrap_err()
            .contains("request_id"));
        let mut dry = silk;
        dry["dry_run"] = json!(true);
        assert!(plan(dry, None).validate().unwrap_err().contains("dry run"));
        assert!(plan(json!({"silk": {"amount": 0}}), None)
            .validate()
            .unwrap_err()
            .starts_with("handout: silk"));
        // It starts like a notice: once, and then moves on to its next run.
        let mut s = Schedule::default();
        s.add(ok, "owner", T0).unwrap();
        let start = s.due(T0 + HOUR);
        assert_eq!(kinds(&start), [StepKind::Start]);
        assert_eq!(start[0].entry.next_unix, Some(T0 + HOUR));
        assert!(s.entries()[0].running.is_none());
        assert_eq!(s.entries()[0].next_unix, Some(T0 + HOUR + 7 * DAY));
        let game: Plan = serde_json::from_value(json!({
            "name": "Evening trivia",
            "action": {"kind": "chat_game", "game": 3},
            "start_unix": T0,
        }))
        .unwrap();
        assert_eq!(game.validate(), Ok(()));
        assert_eq!(game.action.kind(), "chat_game");
        let mut long = game.clone();
        long.duration_secs = Some(600);
        assert!(long.validate().unwrap_err().contains("no length"));
        // From JSON, as the panel sends it.
        let sent: Plan = serde_json::from_value(json!({
            "name": "Prize",
            "action": {"kind": "handout", "handout": {"item": {"item": "ITEM_X"}}},
            "start_unix": T0,
        }))
        .unwrap();
        assert_eq!(sent.validate(), Ok(()));
    }

    #[test]
    fn a_repeat_planned_in_the_past_starts_at_its_next_turn() {
        let mut s = Schedule::default();
        let mut plan = rates(T0 - 10 * DAY, 2);
        assert_eq!(
            s.add(plan.clone(), "owner", T0).unwrap_err(),
            "it starts in the past"
        );
        plan.every_days = Some(7);
        let e = s.add(plan, "owner", T0).unwrap();
        assert_eq!(e.next_unix, Some(T0 + 4 * DAY));
        // A minute ago is close enough to now.
        assert!(s.add(rates(T0 - 60, 1), "owner", T0).is_ok());
    }

    #[test]
    fn refuses_a_plan_that_does_not_hold_together() {
        let ok = rates(T0, 2);
        assert_eq!(ok.validate(), Ok(()));
        let bad = |change: fn(&mut Plan)| {
            let mut plan = ok.clone();
            change(&mut plan);
            plan.validate().unwrap_err()
        };
        assert!(bad(|p| p.name = " ".into()).contains("name"));
        assert!(bad(|p| p.duration_secs = Some(0)).contains("duration"));
        assert!(bad(|p| p.every_days = Some(0)).contains("every_days"));
        assert!(bad(|p| {
            p.every_days = Some(1);
            p.duration_secs = Some(86_400);
        })
        .contains("still be running"));
        assert!(bad(|p| p.warn_minutes = vec![5]).contains("warn_text"));
        assert!(bad(|p| {
            p.warn_minutes = vec![5, 5];
            p.warn_text = Some("x".into());
        })
        .contains("each once"));
        assert!(bad(|p| p.start_text = Some("a\nb".into())).contains("one line"));
        assert!(bad(|p| p.start_text = Some("x".repeat(513))).contains("512"));
        assert!(bad(|p| {
            p.duration_secs = None;
        })
        .contains("end_text"));
        assert!(bad(|p| p.action = Action::Settings { set: Map::new() }).contains("at least one"));
        assert!(bad(|p| {
            p.action = Action::Settings {
                set: json!({"Exp Rate": 2}).as_object().unwrap().clone(),
            }
        })
        .contains("not a rule"));
        assert!(bad(|p| p.action = Action::Notice).contains("no length"));
        // From JSON, an unknown field is refused.
        assert!(serde_json::from_value::<Plan>(json!({
            "name": "x", "action": {"kind": "notice"}, "start_unix": 1, "colour": "red"
        }))
        .is_err());
    }

    #[test]
    fn finished_plans_are_dropped_after_a_while() {
        let mut s = Schedule::default();
        s.add(rates(T0 + HOUR, 1), "owner", T0).unwrap();
        s.due(T0 + HOUR);
        s.due(T0 + 2 * HOUR);
        s.prune(T0 + 2 * HOUR + KEEP_FINISHED_SECS - 10);
        assert_eq!(s.entries().len(), 1);
        s.prune(T0 + 2 * HOUR + KEEP_FINISHED_SECS + 10);
        assert!(s.entries().is_empty());
    }
}
