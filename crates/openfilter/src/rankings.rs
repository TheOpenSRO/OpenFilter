//! Keeps the rankings (`openfilter_core::ranking`): every game event the
//! filter records is counted, and the counts are written to `rankings.json`
//! in the state directory once a minute when they have changed, and when the
//! filter stops.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use openfilter_core::event::Event;
use openfilter_core::ranking::{Board, Rankings, Tally};
use openfilter_proxy::{Hub, Stamped};
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

/// The file the counts are kept in, in the state directory.
pub const FILE: &str = "rankings.json";

/// The counts, and their file.
pub struct Ranker {
    counts: Mutex<Rankings>,
    path: Option<PathBuf>,
    dirty: AtomicBool,
    hub: Arc<Hub>,
}

impl Ranker {
    /// The counts kept at `path`, or none when there is no file yet. A file
    /// that cannot be read stops the filter rather than being replaced.
    pub fn load(path: Option<PathBuf>, hub: Arc<Hub>) -> Result<Arc<Ranker>, String> {
        let counts = match &path {
            Some(path) => openfilter_proxy::load_value::<Rankings>(path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .unwrap_or_default(),
            None => Rankings::default(),
        };
        Ok(Arc::new(Ranker {
            counts: Mutex::new(counts),
            path,
            dirty: AtomicBool::new(false),
            hub,
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Rankings> {
        self.counts.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Counts one event, when it is one of the game's.
    pub fn handle(&self, stamped: &Stamped) {
        if let Event::Game {
            kind, code, fields, ..
        } = &stamped.event
        {
            if self.lock().count(kind, code, fields, stamped.unix) {
                self.dirty.store(true, Ordering::Release);
            }
        }
    }

    /// Writes the counts when they have changed.
    pub fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        if !self.dirty.swap(false, Ordering::AcqRel) {
            return;
        }
        let counts = self.lock().clone();
        if let Err(e) = openfilter_proxy::save_value(path, Some(&counts)) {
            tracing::warn!(error = %e, "the rankings could not be written to disk");
            self.dirty.store(true, Ordering::Release);
        }
    }

    /// Starts the counts over, for `by`, now.
    pub fn reset(&self, by: &str, now: u64) {
        let characters = {
            let mut counts = self.lock();
            let had = counts.len() as u64;
            counts.reset(now);
            had
        };
        self.dirty.store(true, Ordering::Release);
        self.save();
        self.hub.emit(Event::RankingsReset {
            by: by.to_string(),
            characters,
        });
    }

    /// One board, as `GET /rankings` answers it.
    pub fn board(&self, board: Board, limit: usize) -> Value {
        let counts = self.lock();
        let rows: Vec<Value> = counts
            .top(board, limit)
            .into_iter()
            .enumerate()
            .map(|(i, t)| row(i + 1, t))
            .collect();
        json!({
            "board": board.as_str(),
            "boards": Board::ALL.map(Board::as_str),
            "since_unix": counts.since_unix,
            "characters": counts.len(),
            "dropped": counts.dropped,
            "rows": rows,
        })
    }

    /// Reads the counts as they are now.
    pub fn read<R>(&self, with: impl FnOnce(&Rankings) -> R) -> R {
        with(&self.lock())
    }

    /// The unique monsters, as `GET /uniques` answers them.
    pub fn uniques(&self) -> Value {
        let counts = self.lock();
        json!({ "uniques": counts.uniques(), "history":counts.history().collect::<Vec<_>>() })
    }

    /// One character's tally and its place on each board, or `None` when it
    /// has none.
    pub fn character(&self, name: &str) -> Option<Value> {
        let counts = self.lock();
        let tally = counts.get(name)?;
        let places: serde_json::Map<String, Value> = Board::ALL
            .into_iter()
            .filter_map(|b| {
                counts
                    .place(b, name)
                    .map(|p| (b.as_str().to_string(), json!(p)))
            })
            .collect();
        Some(json!({
            "since_unix": counts.since_unix,
            "tally": tally,
            "places": places,
        }))
    }
}

fn row(place: usize, t: &Tally) -> Value {
    let mut v = json!(t);
    v["place"] = json!(place);
    v
}

/// Counts every event until `until` completes, and writes the counts once a
/// minute and at the end.
pub async fn run(
    ranker: Arc<Ranker>,
    mut events: Receiver<Stamped>,
    until: impl std::future::Future<Output = ()>,
) {
    tokio::pin!(until);
    let mut every = tokio::time::interval(std::time::Duration::from_secs(60));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            () = &mut until => break,
            _ = every.tick() => ranker.save(),
            got = events.recv() => match got {
                Ok(stamped) => ranker.handle(&stamped),
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "the rankings fell behind; some game events were not counted");
                }
                Err(RecvError::Closed) => break,
            },
        }
    }
    ranker.save();
}
