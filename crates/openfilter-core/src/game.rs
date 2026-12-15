//! Game rules the filter can apply by itself: the ones a request answers on
//! its own face. A request to use a skill names the skill, and a
//! request to join a job names the job, so the filter can refuse either by
//! number without knowing anything about the character.
//!
//! What it cannot do is any rule that needs the server's knowledge: which
//! item is in a slot, who is wearing a job suit, what level a character is.
//! Those are the server's to enforce (`docs/OPENSRO_INTEGRATION.md`).
//!
//! A refused request is dropped: it does not reach the server, and the
//! filter does not answer in the server's place, so the client is told
//! nothing.
//!
//! Learning a skill is deliberately not judged, though the request names the
//! skill as plainly: OpenSRO's client matches each answer to a learn request
//! in the order it asked, so a request that vanished would make the next
//! answer name the wrong skill (reported by OpenSRO's maintainers from the
//! client's code). A blocked skill can be learned and not used.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// A job, by the number OpenSRO's job join carries (`KindTrader`,
/// `KindThief`, `KindHunter` in `server/internal/jobs/jobs.go`; the engine's
/// own words for them are in `docs/protocol/jobs.md`, "Three job kinds").
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobKind {
    /// 1.
    Trader,
    /// 2. The engine calls it "Robber".
    Thief,
    /// 3.
    Hunter,
}

impl JobKind {
    /// The job of a kind byte; `None` for a number the server refuses too.
    pub fn of(kind: u8) -> Option<JobKind> {
        match kind {
            1 => Some(JobKind::Trader),
            2 => Some(JobKind::Thief),
            3 => Some(JobKind::Hunter),
            _ => None,
        }
    }

    /// The job's name in configuration and events.
    pub fn as_str(&self) -> &'static str {
        match self {
            JobKind::Trader => "trader",
            JobKind::Thief => "thief",
            JobKind::Hunter => "hunter",
        }
    }
}

/// A request the game rules can judge, read from a frame by
/// [`crate::opensro::game_request`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameRequest {
    /// Use the skill of this id.
    UseSkill(i64),
    /// Join this job; `None` for a kind byte that names no job.
    JoinJob(Option<JobKind>),
}

impl GameRequest {
    /// The request's name in events.
    pub fn action(&self) -> &'static str {
        match self {
            GameRequest::UseSkill(_) => "use_skill",
            GameRequest::JoinJob(_) => "join_job",
        }
    }

    /// What it asks for, as events show it: the skill's id, or the job's
    /// name.
    pub fn subject(&self) -> String {
        match self {
            GameRequest::UseSkill(id) => id.to_string(),
            GameRequest::JoinJob(Some(job)) => job.as_str().to_string(),
            GameRequest::JoinJob(None) => "unknown".to_string(),
        }
    }
}

/// The most skills a block list may hold.
pub const BLOCKED_SKILLS_MAX: usize = 2000;

/// The game rules an operator sets.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameConfig {
    /// Skills nobody may use, by id.
    pub blocked_skills: Vec<i64>,
    /// Jobs nobody may join.
    pub blocked_jobs: Vec<JobKind>,
}

impl GameConfig {
    /// Why these rules cannot be used (`Ok` when they can).
    pub fn validate(&self) -> Result<(), String> {
        if self.blocked_skills.len() > BLOCKED_SKILLS_MAX {
            return Err(format!(
                "blocked_skills: at most {BLOCKED_SKILLS_MAX} entries"
            ));
        }
        if let Some(id) = self.blocked_skills.iter().find(|id| **id <= 0) {
            return Err(format!("blocked_skills: {id} is not a skill's id"));
        }
        Ok(())
    }
}

/// The rules, ready to be asked.
#[derive(Clone, Debug, Default)]
pub struct GameRules {
    cfg: GameConfig,
    skills: HashSet<i64>,
}

impl GameRules {
    /// The rules of `cfg`.
    pub fn new(cfg: GameConfig) -> Self {
        GameRules {
            skills: cfg.blocked_skills.iter().copied().collect(),
            cfg,
        }
    }

    /// The rules in force.
    pub fn config(&self) -> &GameConfig {
        &self.cfg
    }

    /// Why the request does not go on to the server (`skill_blocked`,
    /// `job_blocked`); `None` when it does.
    pub fn refuses(&self, request: &GameRequest) -> Option<&'static str> {
        match request {
            GameRequest::UseSkill(id) => self.skills.contains(id).then_some("skill_blocked"),
            GameRequest::JoinJob(Some(job)) => {
                self.cfg.blocked_jobs.contains(job).then_some("job_blocked")
            }
            // Not a job: the server refuses it itself.
            GameRequest::JoinJob(None) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_the_skills_and_jobs_named_and_nothing_else() {
        let rules = GameRules::new(GameConfig {
            blocked_skills: vec![1201, 77],
            blocked_jobs: vec![JobKind::Thief],
        });
        assert_eq!(
            rules.refuses(&GameRequest::UseSkill(1201)),
            Some("skill_blocked")
        );
        assert_eq!(
            rules.refuses(&GameRequest::UseSkill(77)),
            Some("skill_blocked")
        );
        assert_eq!(rules.refuses(&GameRequest::UseSkill(1202)), None);
        assert_eq!(
            rules.refuses(&GameRequest::JoinJob(Some(JobKind::Thief))),
            Some("job_blocked")
        );
        assert_eq!(
            rules.refuses(&GameRequest::JoinJob(Some(JobKind::Trader))),
            None
        );
        assert_eq!(rules.refuses(&GameRequest::JoinJob(None)), None);
        // With no rules, nothing is refused.
        let none = GameRules::default();
        assert_eq!(none.refuses(&GameRequest::UseSkill(1201)), None);
        assert_eq!(
            none.refuses(&GameRequest::JoinJob(Some(JobKind::Thief))),
            None
        );
    }

    #[test]
    fn names_requests_for_events() {
        assert_eq!(GameRequest::UseSkill(5).action(), "use_skill");
        assert_eq!(GameRequest::UseSkill(5).subject(), "5");
        assert_eq!(
            GameRequest::JoinJob(Some(JobKind::Hunter)).subject(),
            "hunter"
        );
        assert_eq!(GameRequest::JoinJob(None).subject(), "unknown");
        assert_eq!(JobKind::of(1), Some(JobKind::Trader));
        assert_eq!(JobKind::of(2), Some(JobKind::Thief));
        assert_eq!(JobKind::of(3), Some(JobKind::Hunter));
        assert_eq!(JobKind::of(0), None);
        assert_eq!(JobKind::of(4), None);
    }

    #[test]
    fn refuses_lists_that_could_not_mean_what_they_say() {
        let skills = |ids: Vec<i64>| {
            GameConfig {
                blocked_skills: ids,
                ..GameConfig::default()
            }
            .validate()
        };
        assert!(skills(vec![1, 2, 3]).is_ok());
        assert!(skills(vec![0]).is_err());
        assert!(skills(vec![-4]).is_err());
        assert!(skills(vec![1; BLOCKED_SKILLS_MAX + 1]).is_err());
    }
}
