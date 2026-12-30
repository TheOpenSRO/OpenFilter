//! OpenFilter's runtime.
//!
//! `openfilter-core` decides; this crate owns the sockets. A [`Hub`] holds
//! what every connection shares (the policy, the gate, the session list, the
//! counters, the events), and [`serve`] runs one listener: it admits each
//! connection through the gate, opens the server's side when the first frame
//! is to be forwarded, and moves frames both ways as the session's guard
//! decides.
//!
//! Another filter builds on this crate by adding its own
//! [`openfilter_core::inspect::InspectorFactory`] to the hub before serving
//! ([`Hub::add_inspector`]); everything else (the gate, the limits, the API
//! of the `openfilter` program) then applies to its rules too.

mod history;
mod hub;
#[cfg(unix)]
mod link;
mod listener;
pub mod proxyproto;
mod session;
mod stats;
mod store;
mod top;
mod upstream;

pub use history::Sample;
pub use hub::{AccountInfo, AuditEntry, ChatEntry, Hub, SessionInfo, Stamped};
pub use listener::{serve, ListenerConfig, Mode};
pub use stats::{OpcodeCount, StatsSnapshot};
pub use store::{load_value, save_value};
pub use top::Troubled;
pub use upstream::UNIX_PREFIX;

pub use openfilter_core as core;
