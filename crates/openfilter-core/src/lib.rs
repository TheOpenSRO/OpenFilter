//! OpenFilter's engine.
//!
//! Everything that decides is here, and nothing here does I/O: no sockets, no
//! clock, no threads. Time is an argument (`now_ms`, a monotonic count of
//! milliseconds, and `now_unix`, wall-clock seconds for what outlives a
//! restart), so a recorded session replays to the same decisions and every
//! rule is tested without a network.
//!
//! - [`gate::Gatekeeper`] decides whether a connection is let in: address
//!   lists, bans, the connection limits and the connect rate.
//! - [`guard::SessionGuard`] decides what happens to each frame of one
//!   connection: size and rate limits, opcode rules, the pre-login rules, the
//!   questions the filter answers itself, strikes.
//! - [`accounts::Accounts`] decides whether a login is sent on to the server:
//!   account bans, the addresses an account may use, logins per account and
//!   per address, wrong passwords.
//! - [`inspect::Inspector`] is the seam for rules that are not built in:
//!   another filter's logic plugs in here and gets every frame.
//! - [`automation::Automations`] decides when a rule (when this happens,
//!   do that) fires, and for whom.
//! - [`reward::Earnings`] counts who has played long enough for silk per
//!   hour.
//! - [`records::Records`] remembers each account's addresses, PCs and
//!   characters, and finds the accounts that share them.
//! - [`schedule::Schedule`] decides when planned operations are due: rules
//!   changed for a while, maintenance at a set time, notices.
//! - [`ingame`] builds the menu and the windows the filter shows inside the
//!   game, as documents the game server's UI hook draws.
//! - [`opensro`] holds the few OpenSRO messages the filter reads or writes,
//!   each taken from OpenSRO's own code and named there.
//!
//! The program that owns the sockets is `openfilter-proxy`.

pub mod accounts;
pub mod automation;
pub mod bucket;
pub mod chat;
pub mod chatgame;
pub mod event;
pub mod gamelog;
pub mod gate;
pub mod gm;
pub mod guard;
pub mod ingame;
pub mod inspect;
pub mod net;
pub mod opensro;
pub mod policy;
pub mod ranking;
pub mod records;
pub mod reward;
pub mod schedule;

pub use openfilter_wire as wire;
