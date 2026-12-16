//! Carries out the schedule (`openfilter_core::schedule`): it asks what is
//! due every few seconds and does it. Rules and notices go to the game
//! server's control API; maintenance is the filter's own; a hand-out goes
//! through the rewarder, as one from the panel does.
//!
//! The plans are kept in `schedule.json` in the state directory, what a
//! running plan must put back included, so a restart in the middle of a
//! double-experience weekend still ends it.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use openfilter_core::event::Event;
use openfilter_core::reward::Handout;
use openfilter_core::schedule::{Action, Entry, Plan, Schedule, Step, StepKind};
use openfilter_proxy::Hub;
use serde_json::{json, Map, Value};

use crate::chatgames::Host;
use crate::control::Control;
use crate::rewards::Rewarder;

/// The file the plans are kept in, in the state directory.
pub const FILE: &str = "schedule.json";
/// How often the schedule is asked what is due.
const TICK: Duration = Duration::from_secs(5);
/// How long before an end that failed is tried again, in seconds.
const RETRY_SECS: i64 = 60;

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The schedule, its file, and what it acts through.
pub struct Scheduler {
    schedule: Mutex<Schedule>,
    path: Option<PathBuf>,
    hub: Arc<Hub>,
    control: Option<Control>,
    rewarder: Arc<Rewarder>,
    games: Arc<Host>,
}

impl Scheduler {
    /// The schedule kept at `path`, or an empty one when there is no file
    /// yet. A file that cannot be read stops the filter rather than being
    /// replaced.
    pub fn load(
        path: Option<PathBuf>,
        hub: Arc<Hub>,
        control: Option<Control>,
        rewarder: Arc<Rewarder>,
        games: Arc<Host>,
    ) -> Result<Arc<Scheduler>, String> {
        let schedule = match &path {
            Some(path) => openfilter_proxy::load_value::<Schedule>(path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .unwrap_or_default(),
            None => Schedule::default(),
        };
        Ok(Arc::new(Scheduler {
            schedule: Mutex::new(schedule),
            path,
            hub,
            control,
            rewarder,
            games,
        }))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Schedule> {
        self.schedule.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, schedule: &Schedule) {
        if let Some(path) = &self.path {
            if let Err(e) = openfilter_proxy::save_value(path, Some(schedule)) {
                tracing::error!(error = %e, "the schedule could not be written to disk; a restart will not keep it");
            }
        }
    }

    /// Every plan.
    pub fn list(&self) -> Vec<Entry> {
        self.lock().entries().to_vec()
    }

    /// Whether the game server's control API is there to act through.
    pub fn has_control(&self) -> bool {
        self.control.is_some()
    }

    /// Adds a plan for `by`.
    pub fn add(&self, plan: Plan, by: &str) -> Result<Entry, String> {
        let needs_server = matches!(
            plan.action,
            Action::Settings { .. }
                | Action::Notice
                | Action::Handout { .. }
                | Action::ChatGame { .. }
        ) || plan.warn_text.is_some()
            || plan.start_text.is_some()
            || plan.end_text.is_some();
        if needs_server && self.control.is_none() {
            return Err(
                "rules, notices, hand-outs and chat games go through the game server's control API, which is not set up ([control])"
                    .to_string(),
            );
        }
        if let Action::ChatGame { game } = plan.action {
            if !self.games.has(game) {
                return Err(format!("there is no chat game {game}"));
            }
        }
        let entry = {
            let mut schedule = self.lock();
            let entry = schedule.add(plan, by, now_unix())?;
            self.save(&schedule);
            entry
        };
        self.hub.emit(Event::ScheduleChanged {
            by: by.to_string(),
            change: "added",
            id: entry.id,
            name: entry.plan.name.clone(),
        });
        Ok(entry)
    }

    /// Takes a plan out for `by`; a running one is ended first. `None` when
    /// there is no such plan.
    pub async fn remove(&self, id: u64, by: &str) -> Option<Entry> {
        let (entry, end) = {
            let mut schedule = self.lock();
            let removed = schedule.remove(id)?;
            self.save(&schedule);
            removed
        };
        self.hub.emit(Event::ScheduleChanged {
            by: by.to_string(),
            change: "removed",
            id,
            name: entry.plan.name.clone(),
        });
        if let Some(end) = end {
            self.perform(end).await;
        }
        Some(entry)
    }

    /// Ends a running plan now, for `by`.
    pub async fn stop(&self, id: u64, by: &str) -> Result<(), String> {
        let step = {
            let mut schedule = self.lock();
            let step = schedule.stop(id, now_unix())?;
            self.save(&schedule);
            step
        };
        self.hub.emit(Event::ScheduleChanged {
            by: by.to_string(),
            change: "stopped",
            id,
            name: step.entry.plan.name.clone(),
        });
        self.perform(step).await;
        Ok(())
    }

    /// Does what is due now.
    pub async fn tick(&self) {
        let steps = {
            let mut schedule = self.lock();
            let steps = schedule.due(now_unix());
            if !steps.is_empty() {
                self.save(&schedule);
            }
            steps
        };
        for step in steps {
            self.perform(step).await;
        }
    }

    fn note(&self, entry: &Entry, step: &'static str, detail: Option<String>) {
        self.hub.emit(Event::Scheduled {
            id: entry.id,
            name: entry.plan.name.clone(),
            step,
            detail,
        });
    }

    /// The name actions are done under: in the audit trail, the plan's.
    fn by(entry: &Entry) -> String {
        format!("schedule: {}", entry.plan.name)
    }

    async fn perform(&self, step: Step) {
        let entry = &step.entry;
        match step.kind {
            StepKind::Warn { minutes } => {
                let text = entry
                    .plan
                    .warn_text
                    .as_deref()
                    .unwrap_or_default()
                    .replace("{minutes}", &minutes.to_string());
                match self.notice(entry, &text).await {
                    Ok(()) => self.note(entry, "warned", Some(format!("{minutes} minutes"))),
                    Err(why) => self.note(entry, "failed", Some(why)),
                }
            }
            StepKind::Start => match self.start(entry).await {
                Ok(detail) => self.note(entry, "started", detail),
                Err(why) => {
                    if let Some(running) = &entry.running {
                        let mut schedule = self.lock();
                        schedule.abandon(entry.id, running.started_unix, now_unix());
                        self.save(&schedule);
                    }
                    self.note(entry, "failed", Some(why));
                }
            },
            StepKind::End => match self.end(entry, &step.undo).await {
                Ok(()) => self.note(entry, "ended", None),
                Err(why) => {
                    // What it changed is still in force: tried again in a
                    // minute, until the server answers or the plan is
                    // taken out.
                    let again = entry.running.as_ref().is_some_and(|running| {
                        let mut schedule = self.lock();
                        let again = schedule.retry_end(
                            entry.id,
                            running.started_unix,
                            step.undo.clone(),
                            now_unix() + RETRY_SECS,
                        );
                        self.save(&schedule);
                        again
                    });
                    let detail = if again {
                        format!("{why}; trying again in a minute")
                    } else {
                        format!("{why}; what it changed was not put back")
                    };
                    self.note(entry, "failed", Some(detail));
                }
            },
            StepKind::Missed => self.note(entry, "missed", None),
            StepKind::Conflict { with } => self.note(entry, "conflict", Some(with)),
        }
    }

    async fn start(&self, entry: &Entry) -> Result<Option<String>, String> {
        let mut detail = None;
        let undo = match &entry.plan.action {
            Action::Settings { set } => {
                let now = self
                    .call(entry, "settings", "GET", "settings", None)
                    .await?;
                let overrides: Vec<&str> = now["overrides"]
                    .as_array()
                    .map(|o| o.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                // What each rule is to go back to: the value it had been
                // changed to, or the server's own. OpenSRO's
                // docs/CONTROL_API.md: `overrides` lists the fields changed
                // from the boot values, and a PATCH with null drops one.
                let mut back = Map::new();
                for key in set.keys() {
                    let value = if overrides.contains(&key.as_str()) {
                        now["settings"][key].clone()
                    } else {
                        Value::Null
                    };
                    back.insert(key.clone(), value);
                }
                self.call(
                    entry,
                    "settings",
                    "PATCH",
                    "settings",
                    Some(Value::Object(set.clone())),
                )
                .await?;
                Value::Object(back)
            }
            Action::Maintenance { kick } => {
                let was_on = self.hub.maintenance().is_some();
                // The notice first, while the players are still there to
                // read it.
                if let Some(text) = &entry.plan.start_text {
                    if let Err(why) = self.notice(entry, text).await {
                        self.note(entry, "failed", Some(why));
                    }
                }
                self.hub
                    .set_maintenance(true, &entry.plan.name, &Self::by(entry), *kick);
                json!({ "was_on": was_on })
            }
            Action::Notice => Value::Null,
            Action::Handout { handout } => {
                let handout = run_handout(entry, handout);
                let done = self.rewarder.hand_out(&handout, &Self::by(entry)).await?;
                detail = Some(handout_detail(&done));
                Value::Null
            }
            Action::ChatGame { game } => {
                self.games.start(*game, &Self::by(entry)).await?;
                Value::Null
            }
        };
        if !matches!(entry.plan.action, Action::Maintenance { .. }) {
            if let Some(text) = &entry.plan.start_text {
                if let Err(why) = self.notice(entry, text).await {
                    // The rules are in force; only the notice failed.
                    self.note(entry, "failed", Some(why));
                }
            }
        }
        if let Some(running) = &entry.running {
            let mut schedule = self.lock();
            schedule.set_undo(entry.id, running.started_unix, undo);
            self.save(&schedule);
        }
        Ok(detail)
    }

    async fn end(&self, entry: &Entry, undo: &Value) -> Result<(), String> {
        match &entry.plan.action {
            Action::Settings { .. } => {
                if undo.as_object().is_some_and(|back| !back.is_empty()) {
                    self.call(entry, "settings", "PATCH", "settings", Some(undo.clone()))
                        .await?;
                }
            }
            Action::Maintenance { .. } => {
                if undo["was_on"] != Value::Bool(true) {
                    self.hub.set_maintenance(false, "", &Self::by(entry), false);
                }
            }
            Action::Notice | Action::Handout { .. } | Action::ChatGame { .. } => {}
        }
        if let Some(text) = &entry.plan.end_text {
            if let Err(why) = self.notice(entry, text).await {
                // What was changed is back; only the notice failed.
                self.note(entry, "failed", Some(why));
            }
        }
        Ok(())
    }

    async fn notice(&self, entry: &Entry, text: &str) -> Result<(), String> {
        self.call(
            entry,
            "notice",
            "POST",
            "notice",
            Some(json!({ "text": text })),
        )
        .await
        .map(|_| ())
    }

    /// One request to the control API. A change is an event under the
    /// plan's name, as an operator's would be.
    async fn call(
        &self,
        entry: &Entry,
        what: &'static str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Result<Value, String> {
        crate::control::request(
            &self.hub,
            self.control.as_ref(),
            &Self::by(entry),
            what,
            method,
            path,
            body,
        )
        .await
    }
}

/// The hand-out for one run of a plan: its id is the plan's and the run's,
/// so a run given twice reaches each player once, and the next run is a new
/// hand-out. Without a reason of its own, the plan's name is the reason.
fn run_handout(entry: &Entry, planned: &Handout) -> Handout {
    let mut handout = planned.clone();
    handout.request_id = format!("of-plan-{}-{}", entry.id, entry.next_unix.unwrap_or(0));
    handout.dry_run = false;
    if handout.reason.trim().is_empty() {
        handout.reason = entry.plan.name.chars().take(256).collect();
    }
    handout
}

/// What a hand-out did, in a line for the schedule's event.
fn handout_detail(done: &Value) -> String {
    let more = |key: &str, says: &str| match done[key].as_u64() {
        Some(n) if n > 0 => format!(", {n} {says}"),
        _ => String::new(),
    };
    format!(
        "{} given to {}{}{}",
        done["what"].as_str().unwrap_or_default(),
        done["given"],
        more("already", "had it already"),
        more("failures", "could not get it"),
    )
}

/// Asks the schedule what is due every few seconds until `until` completes.
pub async fn run(scheduler: Arc<Scheduler>, until: impl std::future::Future<Output = ()>) {
    tokio::pin!(until);
    let mut every = tokio::time::interval(TICK);
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            () = &mut until => return,
            _ = every.tick() => scheduler.tick().await,
        }
    }
}
