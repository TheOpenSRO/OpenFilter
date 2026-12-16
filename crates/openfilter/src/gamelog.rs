//! Writes and searches the game log (`openfilter_core::gamelog`): the
//! events it keeps, appended one JSON object a line to a file a UTC day in
//! `gamelog/` in the state directory, the same objects `/api/v1/events`
//! lists. Days older than `[log] game_days` are deleted when the day turns
//! and at start.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use openfilter_core::gamelog::{self, Cursor, Query};
use openfilter_proxy::Stamped;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

/// The folder the days are kept in, in the state directory.
pub const DIR: &str = "gamelog";
/// The most of the log one search reads, in bytes: past it the search
/// answers what it found and where to go on.
const SCAN_MAX: u64 = 256 * 1024 * 1024;

struct Day {
    name: String,
    file: File,
    written: u64,
    full: bool,
}

/// The game log's folder and the day being written.
pub struct GameLog {
    dir: Option<PathBuf>,
    days: u32,
    max_bytes: u64,
    today: Mutex<Option<Day>>,
}

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// The days in `dir`, by name, newest first.
fn day_files(dir: &Path) -> Vec<String> {
    let mut days: Vec<String> = fs::read_dir(dir)
        .map(|entries| {
            entries
                .filter_map(Result::ok)
                .filter_map(|e| {
                    let name = e.file_name().into_string().ok()?;
                    let day = name.strip_suffix(".jsonl")?;
                    gamelog::day_start(day).map(|_| day.to_string())
                })
                .collect()
        })
        .unwrap_or_default();
    days.sort_unstable_by(|a, b| b.cmp(a));
    days
}

impl GameLog {
    /// A log in `dir` keeping `days` days of at most `max_mb` each; `None`
    /// or 0 days keeps nothing.
    pub fn new(dir: Option<PathBuf>, days: u32, max_mb: u64) -> Arc<GameLog> {
        let log = GameLog {
            dir: dir.filter(|_| days > 0),
            days,
            max_bytes: max_mb.saturating_mul(1024 * 1024),
            today: Mutex::new(None),
        };
        log.prune(now_unix());
        Arc::new(log)
    }

    /// Whether the log is kept.
    pub fn on(&self) -> bool {
        self.dir.is_some()
    }

    fn lock(&self) -> MutexGuard<'_, Option<Day>> {
        self.today.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Deletes the days older than the log keeps.
    fn prune(&self, now: i64) {
        let Some(dir) = &self.dir else { return };
        let oldest = gamelog::day(now - i64::from(self.days.saturating_sub(1)) * 86_400);
        for day in day_files(dir) {
            if day < oldest {
                let path = dir.join(format!("{day}.jsonl"));
                match fs::remove_file(&path) {
                    Ok(()) => tracing::info!(day = %day, "an old day of the game log was deleted"),
                    Err(e) => {
                        tracing::warn!(day = %day, error = %e, "an old day of the game log could not be deleted")
                    }
                }
            }
        }
    }

    /// Keeps one event, when it is one the log keeps.
    pub fn handle(&self, stamped: &Stamped) {
        let Some(dir) = &self.dir else { return };
        let Ok(value) = serde_json::to_value(stamped) else {
            return;
        };
        if !gamelog::kept(value["type"].as_str().unwrap_or_default()) {
            return;
        }
        let line = value.to_string();
        let name = gamelog::day(stamped.unix as i64);
        let mut today = self.lock();
        if today.as_ref().is_none_or(|d| d.name != name) {
            *today = None;
            if let Err(e) = fs::create_dir_all(dir) {
                tracing::warn!(error = %e, "the game log's folder could not be made");
                return;
            }
            let path = dir.join(format!("{name}.jsonl"));
            match OpenOptions::new().create(true).append(true).open(&path) {
                Ok(file) => {
                    let written = file.metadata().map_or(0, |m| m.len());
                    *today = Some(Day {
                        name,
                        file,
                        written,
                        full: false,
                    });
                }
                Err(e) => {
                    tracing::warn!(error = %e, "the game log could not be opened");
                    return;
                }
            }
            drop(today);
            self.prune(stamped.unix as i64);
            today = self.lock();
        }
        let Some(day) = today.as_mut() else { return };
        let len = line.len() as u64 + 1;
        if day.written + len > self.max_bytes {
            if !day.full {
                day.full = true;
                tracing::warn!(
                    day = %day.name,
                    "the game log holds [log] game_day_max_mb for today; the rest of the day is not kept"
                );
            }
            return;
        }
        match writeln!(day.file, "{line}") {
            Ok(()) => day.written += len,
            Err(e) => tracing::warn!(error = %e, "an event could not be written to the game log"),
        }
    }

    /// Searches the log, newest first: `{"days": n, "events": [...],
    /// "next": "YYYY-MM-DD:N" | null}`. It reads the files: call it off the
    /// async threads.
    pub fn search(&self, query: &Query, now: i64) -> Value {
        let Some(dir) = &self.dir else {
            return json!({ "days": 0, "events": [], "next": null });
        };
        let limit = query.limit();
        let start = query.start(&gamelog::day(now));
        let mut events = Vec::new();
        let mut next = None;
        let mut scanned = 0u64;
        'days: for day in day_files(dir) {
            if day > start.day {
                continue;
            }
            if !query.reaches(&day) {
                break;
            }
            let Ok(text) = fs::read_to_string(dir.join(format!("{day}.jsonl"))) else {
                continue;
            };
            scanned += text.len() as u64;
            let lines: Vec<&str> = text.lines().collect();
            let end = if day == start.day {
                start.line.min(lines.len())
            } else {
                lines.len()
            };
            for at in (0..end).rev() {
                if let Some(event) = query.answer(lines[at]) {
                    events.push(event);
                    if events.len() == limit {
                        // Lines from `at` on have been looked at.
                        next = Some(Cursor {
                            day: day.clone(),
                            line: at,
                        });
                        break 'days;
                    }
                }
            }
            if scanned >= SCAN_MAX {
                // What was found so far, and on with the day before.
                next = Some(Cursor {
                    day: day.clone(),
                    line: 0,
                });
                break;
            }
        }
        json!({
            "days": self.days,
            "events": events,
            "next": next.map(|c| c.to_string()),
        })
    }
}

/// Keeps every event the log keeps until `until` completes.
pub async fn run(
    log: Arc<GameLog>,
    mut events: Receiver<Stamped>,
    until: impl std::future::Future<Output = ()>,
) {
    if !log.on() {
        return;
    }
    tokio::pin!(until);
    loop {
        tokio::select! {
            () = &mut until => break,
            got = events.recv() => match got {
                Ok(stamped) => log.handle(&stamped),
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "the game log fell behind; some events were not kept");
                }
                Err(RecvError::Closed) => break,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openfilter_core::event::Event;

    fn dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-gamelog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn game(seq: u64, unix: u64, kind: &str, character: &str) -> Stamped {
        let fields =
            serde_json::from_value(json!({"character": character, "to": 10, "from": 9})).unwrap();
        Stamped {
            seq,
            unix,
            event: Event::Game {
                kind: kind.to_string(),
                code: kind.to_string(),
                time: String::new(),
                fields,
            },
        }
    }

    #[test]
    fn keeps_the_games_events_a_file_a_day_and_searches_back_through_them() {
        let dir = dir("search");
        let log = GameLog::new(Some(dir.clone()), 30, 64);
        let day1 = 1_797_206_400u64; // 2026-12-14
        let day2 = day1 + 86_400;
        log.handle(&game(1, day1 + 10, "level_up", "Aria"));
        log.handle(&game(2, day1 + 20, "level_up", "Bram"));
        log.handle(&Stamped {
            seq: 3,
            unix: day1 + 30,
            event: Event::Reloaded { by: "owner".into() },
        });
        log.handle(&game(4, day2 + 5, "plus_reached", "Aria"));
        log.handle(&game(5, day2 + 6, "level_up", "Aria"));
        assert!(dir.join("2026-12-14.jsonl").exists());
        let lines = fs::read_to_string(dir.join("2026-12-14.jsonl")).unwrap();
        assert_eq!(lines.lines().count(), 2, "a reload is not the game's");

        let now = (day2 + 100) as i64;
        let q = |v: Value| serde_json::from_value::<Query>(v).unwrap();
        let all = log.search(&q(json!({})), now);
        let seqs: Vec<u64> = all["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, [5, 4, 2, 1], "newest first, across days");
        assert!(all["next"].is_null());

        let aria = log.search(&q(json!({"character": "aria", "limit": 2})), now);
        assert_eq!(aria["events"].as_array().unwrap().len(), 2);
        let next = aria["next"].as_str().unwrap().to_string();
        assert_eq!(next, "2026-12-15:0");
        let more = log.search(&q(json!({"character": "aria", "before": next})), now);
        let seqs: Vec<u64> = more["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| e["seq"].as_u64().unwrap())
            .collect();
        assert_eq!(seqs, [1], "the page after goes on where it stopped");

        let kind = log.search(&q(json!({"kind": "plus_reached"})), now);
        assert_eq!(kind["events"][0]["seq"], 4);
        let early = log.search(&q(json!({"to": day1 + 15})), now);
        assert_eq!(early["events"].as_array().unwrap().len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn old_days_go_and_a_full_day_stops_taking_more() {
        let dir = dir("prune");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("2020-01-01.jsonl"), "{}\n").unwrap();
        fs::write(dir.join("notes.txt"), "kept").unwrap();
        let log = GameLog::new(Some(dir.clone()), 7, 1);
        assert!(!dir.join("2020-01-01.jsonl").exists());
        assert!(dir.join("notes.txt").exists(), "only the log's own days");

        let today = now_unix() as u64;
        let big = "x".repeat(400 * 1024);
        for seq in 0..4 {
            log.handle(&game(seq, today, "level_up", &big));
        }
        let name = dir.join(format!("{}.jsonl", gamelog::day(today as i64)));
        assert_eq!(fs::read_to_string(name).unwrap().lines().count(), 2);

        let off = GameLog::new(Some(dir.clone()), 0, 64);
        assert!(!off.on());
        assert_eq!(
            off.search(&Query::default(), today as i64)["events"],
            json!([])
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
