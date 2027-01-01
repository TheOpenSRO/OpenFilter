//! What the per-session guard enforces: one immutable [`Policy`], shared by
//! every connection and replaced whole when the operator reloads.

use std::collections::HashMap;

use openfilter_wire::{HEADER_SIZE, MAX_PAYLOAD};
use serde::{Deserialize, Serialize};

use crate::bucket::Rate;
use crate::truesro::{OP_CLIENT_PACKS_REQUEST, OP_FRONT_END_THEME_REQUEST};

/// What is done with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    /// Send it on to the server.
    Forward,
    /// Discard it; the connection stays open.
    Drop,
    /// Discard it and end the connection.
    Disconnect,
}

/// What is done about a broken limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Penalty {
    /// Discard the frame; the connection stays open.
    Drop,
    /// Discard the frame and end the connection.
    Disconnect,
}

/// The rule for one opcode.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OpcodeRule {
    /// What is done with the opcode's frames.
    pub action: Action,
    /// How often the opcode may be sent, per connection.
    pub rate: Option<Rate>,
    /// What is done with a frame past `rate`.
    pub on_rate: Penalty,
    /// The smallest payload the opcode carries, in bytes.
    pub min_payload: usize,
    /// The largest payload the opcode carries, in bytes.
    pub max_payload: usize,
    /// What is done with a frame outside `min_payload..=max_payload`.
    pub on_size: Penalty,
    /// How many strikes one violation of this rule counts.
    pub strikes: u32,
}

impl Default for OpcodeRule {
    fn default() -> Self {
        OpcodeRule {
            action: Action::Forward,
            rate: None,
            on_rate: Penalty::Drop,
            min_payload: 0,
            max_payload: MAX_PAYLOAD,
            on_size: Penalty::Disconnect,
            strikes: 1,
        }
    }
}

/// Strikes: violations are counted per connection, and a connection that
/// collects `limit` of them within `window_ms` is ended and its address
/// banned, or its account when others are logged in from that address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StrikePolicy {
    /// Strikes that end the connection.
    pub limit: u32,
    /// How long a strike counts, in milliseconds.
    pub window_ms: u64,
    /// How long the ban lasts, in seconds (0: no ban, the connection
    /// is only ended).
    pub ban_secs: u64,
}

/// Everything the guard enforces on one connection.
#[derive(Clone, Debug, PartialEq)]
pub struct Policy {
    /// The largest payload any frame may carry.
    pub max_payload: usize,
    /// Frames a connection may send, all opcodes together.
    pub session_frames: Option<Rate>,
    /// Bytes a connection may send (headers included).
    pub session_bytes: Option<Rate>,
    /// What is done with a frame past either session limit.
    pub on_session_rate: Penalty,
    /// The per-opcode rules.
    pub rules: HashMap<u16, OpcodeRule>,
    /// What is done with an opcode that has no rule.
    pub unlisted: Action,
    /// The opcodes a connection may send before the server has accepted its
    /// login (`None`: any). Anything else ends the connection.
    pub pre_auth_opcodes: Option<Vec<u16>>,
    /// The most frames a connection may send before its login is accepted.
    pub pre_auth_max_frames: Option<u32>,
    /// How long a connection may stay open without an accepted login, in
    /// milliseconds. The guard reports it; the proxy keeps the timer.
    pub pre_auth_timeout_ms: Option<u64>,
    /// How long a connection may send nothing, in milliseconds. Kept by the
    /// proxy.
    pub idle_timeout_ms: Option<u64>,
    /// End a connection whose login payload is not the shape TrueSRO's server
    /// reads (two strings and nothing more). Off: it is forwarded and the
    /// server refuses it itself.
    pub strict_login: bool,
    /// The strike rule (`None`: violations are not counted).
    pub strikes: Option<StrikePolicy>,
    /// The front-end theme payload the filter answers `0x0005` with itself
    /// (`None`: the question goes to the server).
    pub edge_theme: Option<Vec<u8>>,
    /// The pack manifest payload the filter answers `0x0009` with itself
    /// (`None`: the question goes to the server).
    pub edge_packs: Option<Vec<u8>>,
}

impl Default for Policy {
    /// Everything forwarded, nothing limited: the filter as a plain relay.
    fn default() -> Self {
        Policy {
            max_payload: MAX_PAYLOAD,
            session_frames: None,
            session_bytes: None,
            on_session_rate: Penalty::Drop,
            rules: HashMap::new(),
            unlisted: Action::Forward,
            pre_auth_opcodes: None,
            pre_auth_max_frames: None,
            pre_auth_timeout_ms: None,
            idle_timeout_ms: None,
            strict_login: false,
            strikes: None,
            edge_theme: None,
            edge_packs: None,
        }
    }
}

impl Policy {
    /// Why this policy cannot be enforced as written (`Ok` when it can). A
    /// policy that would silently do something else than it says is refused:
    /// a byte limit no frame fits under, a rule that can never match.
    pub fn validate(&self) -> Result<(), String> {
        if self.max_payload > MAX_PAYLOAD {
            return Err(format!(
                "max_payload {} is more than a frame carries ({MAX_PAYLOAD})",
                self.max_payload
            ));
        }
        if let Some(rate) = &self.session_frames {
            rate.validate()
                .map_err(|e| format!("session frames: {e}"))?;
        }
        if let Some(rate) = &self.session_bytes {
            rate.validate().map_err(|e| format!("session bytes: {e}"))?;
            let largest = HEADER_SIZE + self.max_payload;
            if (rate.burst as usize) < largest {
                return Err(format!(
                    "session bytes: a burst of {} is less than the largest frame allowed ({largest} bytes), which could then never be sent",
                    rate.burst
                ));
            }
        }
        for (opcode, rule) in &self.rules {
            let op = format!("opcode 0x{opcode:04x}");
            if let Some(rate) = &rule.rate {
                rate.validate().map_err(|e| format!("{op}: rate: {e}"))?;
            }
            if rule.max_payload > MAX_PAYLOAD {
                return Err(format!(
                    "{op}: max_payload {} is more than a frame carries ({MAX_PAYLOAD})",
                    rule.max_payload
                ));
            }
            if rule.min_payload > rule.max_payload {
                return Err(format!(
                    "{op}: min_payload {} is above max_payload {}",
                    rule.min_payload, rule.max_payload
                ));
            }
        }
        if let Some(strikes) = &self.strikes {
            if strikes.limit == 0 {
                return Err("strikes: limit must be at least 1".to_string());
            }
            if strikes.window_ms == 0 {
                return Err("strikes: the window must be above 0".to_string());
            }
        }
        if self.pre_auth_max_frames == Some(0) {
            return Err(
                "pre-login: max_frames 0 would end every connection at its first frame".to_string(),
            );
        }
        if self.pre_auth_timeout_ms == Some(0) || self.idle_timeout_ms == Some(0) {
            return Err("a timeout must be above 0 (leave it out to turn it off)".to_string());
        }
        // A question the filter answers itself must be one a connection is
        // allowed to ask, or the answer could never be given.
        for (payload, opcode, what) in [
            (&self.edge_theme, OP_FRONT_END_THEME_REQUEST, "theme"),
            (&self.edge_packs, OP_CLIENT_PACKS_REQUEST, "packs"),
        ] {
            let Some(payload) = payload else { continue };
            if payload.len() > MAX_PAYLOAD {
                return Err(format!(
                    "the {what} answer is {} bytes, more than one frame",
                    payload.len()
                ));
            }
            if let Some(allowed) = &self.pre_auth_opcodes {
                if !allowed.contains(&opcode) {
                    return Err(format!(
                        "the filter answers the {what} question (0x{opcode:04x}) but the pre-login opcode list does not allow it"
                    ));
                }
            }
            if self.rules.get(&opcode).map(|r| r.action) == Some(Action::Disconnect)
                || self.rules.get(&opcode).map(|r| r.action) == Some(Action::Drop)
            {
                return Err(format!(
                    "the filter answers the {what} question (0x{opcode:04x}) but that opcode's rule blocks it"
                ));
            }
        }
        Ok(())
    }

    /// The rule for `opcode`, if it has one.
    pub fn rule(&self, opcode: u16) -> Option<&OpcodeRule> {
        self.rules.get(&opcode)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_policy_is_valid() {
        assert_eq!(Policy::default().validate(), Ok(()));
    }

    #[test]
    fn refuses_a_byte_limit_no_frame_fits_under() {
        let p = Policy {
            session_bytes: Some(Rate {
                burst: 1000,
                per_second: 1000.0,
            }),
            ..Policy::default()
        };
        assert!(p.validate().is_err());
        // With a smaller frame limit the same byte limit is fine.
        let p = Policy {
            max_payload: 994,
            ..p
        };
        assert_eq!(p.validate(), Ok(()));
    }

    #[test]
    fn refuses_rules_that_cannot_hold() {
        let with_rule = |rule: OpcodeRule| Policy {
            rules: HashMap::from([(0x7021, rule)]),
            ..Policy::default()
        };
        assert!(with_rule(OpcodeRule {
            min_payload: 10,
            max_payload: 5,
            ..OpcodeRule::default()
        })
        .validate()
        .is_err());
        assert!(with_rule(OpcodeRule {
            max_payload: MAX_PAYLOAD + 1,
            ..OpcodeRule::default()
        })
        .validate()
        .is_err());
        assert!(with_rule(OpcodeRule {
            rate: Some(Rate {
                burst: 0,
                per_second: 1.0
            }),
            ..OpcodeRule::default()
        })
        .validate()
        .is_err());
        assert!(with_rule(OpcodeRule::default()).validate().is_ok());
    }

    #[test]
    fn refuses_zero_limits() {
        for p in [
            Policy {
                pre_auth_max_frames: Some(0),
                ..Policy::default()
            },
            Policy {
                pre_auth_timeout_ms: Some(0),
                ..Policy::default()
            },
            Policy {
                idle_timeout_ms: Some(0),
                ..Policy::default()
            },
            Policy {
                strikes: Some(StrikePolicy {
                    limit: 0,
                    window_ms: 1,
                    ban_secs: 0,
                }),
                ..Policy::default()
            },
            Policy {
                max_payload: MAX_PAYLOAD + 1,
                ..Policy::default()
            },
        ] {
            assert!(p.validate().is_err(), "{p:?}");
        }
    }

    #[test]
    fn an_answered_question_must_be_askable() {
        let p = Policy {
            edge_theme: Some(vec![0, 0]),
            pre_auth_opcodes: Some(vec![0x0001]),
            ..Policy::default()
        };
        assert!(p.validate().is_err());
        let p = Policy {
            pre_auth_opcodes: Some(vec![0x0001, 0x0005]),
            ..p
        };
        assert_eq!(p.validate(), Ok(()));
        let blocked = Policy {
            rules: HashMap::from([(
                0x0005,
                OpcodeRule {
                    action: Action::Drop,
                    ..OpcodeRule::default()
                },
            )]),
            ..p
        };
        assert!(blocked.validate().is_err());
    }
}
