//! The events file: every event appended as one line of JSON, so what the
//! filter did can be read back after it has left the in-memory history.
//!
//! The file is the same objects `/api/v1/events` lists. When it would pass
//! its size limit it is renamed to `<name>.1`, replacing the one before, and
//! a new file is started: at most twice the limit is ever kept.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use serde::Serialize;
use tokio::sync::broadcast::error::{RecvError, TryRecvError};
use tokio::sync::{broadcast, watch};

/// An events file open for appending.
pub struct EventFile {
    path: PathBuf,
    max_bytes: u64,
    file: File,
    written: u64,
}

fn rotated(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(".1");
    PathBuf::from(name)
}

fn open(path: &Path) -> io::Result<(File, u64)> {
    let file = OpenOptions::new().create(true).append(true).open(path)?;
    let written = file.metadata()?.len();
    Ok((file, written))
}

impl EventFile {
    /// Opens `path` for appending, creating it and its folder if needed.
    pub fn open(path: &Path, max_bytes: u64) -> io::Result<EventFile> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                fs::create_dir_all(dir)?;
            }
        }
        let (file, written) = open(path)?;
        Ok(EventFile {
            path: path.to_path_buf(),
            max_bytes,
            file,
            written,
        })
    }

    /// Appends one line. A file that would pass its limit is rotated first.
    pub fn append(&mut self, line: &str) -> io::Result<()> {
        let len = line.len() as u64 + 1;
        if self.written > 0 && self.written + len > self.max_bytes {
            fs::rename(&self.path, rotated(&self.path))?;
            let (file, written) = open(&self.path)?;
            self.file = file;
            self.written = written;
        }
        // One write a line, so a reader never sees half of one.
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        self.file.write_all(&bytes)?;
        self.written += len;
        Ok(())
    }
}

async fn stopped(shutdown: &mut watch::Receiver<bool>) {
    while !*shutdown.borrow() {
        if shutdown.changed().await.is_err() {
            return;
        }
    }
}

/// Writes every event `events` delivers to `file`. When `shutdown` turns
/// true it writes what has already been delivered and returns, so the
/// events of the filter's own stopping are in the file too. An error is
/// logged once and writing goes on at the next event: a full disk must not
/// stop the filter.
pub async fn run<T: Serialize + Clone>(
    mut events: broadcast::Receiver<T>,
    mut file: EventFile,
    mut shutdown: watch::Receiver<bool>,
) {
    let mut failing = false;
    let mut stopping = false;
    loop {
        let next = if stopping {
            match events.try_recv() {
                Ok(stamped) => Ok(stamped),
                Err(TryRecvError::Lagged(missed)) => Err(RecvError::Lagged(missed)),
                Err(TryRecvError::Empty | TryRecvError::Closed) => return,
            }
        } else {
            tokio::select! {
                got = events.recv() => got,
                _ = stopped(&mut shutdown) => {
                    stopping = true;
                    continue;
                }
            }
        };
        let line = match next {
            Ok(stamped) => match serde_json::to_string(&stamped) {
                Ok(line) => line,
                Err(_) => continue,
            },
            // The file fell behind a burst: say how many are missing.
            Err(RecvError::Lagged(missed)) => {
                format!("{{\"type\":\"lagged\",\"missed\":{missed}}}")
            }
            Err(RecvError::Closed) => return,
        };
        match file.append(&line) {
            Ok(()) => failing = false,
            Err(e) => {
                if !failing {
                    tracing::error!(file = %file.path.display(), error = %e, "the events file could not be written");
                }
                failing = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openfilter-eventlog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn appends_lines_and_goes_on_where_it_left_off() {
        let dir = temp_dir("append");
        let path = dir.join("state").join("events.jsonl");
        let mut log = EventFile::open(&path, 1_000).unwrap();
        log.append("{\"seq\":1}").unwrap();
        log.append("{\"seq\":2}").unwrap();
        drop(log);
        let mut log = EventFile::open(&path, 1_000).unwrap();
        log.append("{\"seq\":3}").unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "{\"seq\":1}\n{\"seq\":2}\n{\"seq\":3}\n"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn writes_events_as_they_happen_and_the_last_ones_at_the_stop() {
        use openfilter_core::gate::GateConfig;
        use openfilter_core::policy::Policy;
        use openfilter_proxy::Hub;

        let dir = temp_dir("run");
        let path = dir.join("events.jsonl");
        let hub = Hub::new(Policy::default(), GateConfig::default(), None).unwrap();
        let (stop, stopped) = watch::channel(false);
        let file = EventFile::open(&path, 1 << 20).unwrap();
        let task = tokio::spawn(run(hub.subscribe(), file, stopped));

        hub.ban("203.0.113.9".parse().unwrap(), "first", "owner", None);
        for _ in 0..500 {
            if fs::read_to_string(&path).unwrap().contains("first") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        assert!(fs::read_to_string(&path).unwrap().contains("first"));

        // Emitted right before the stop: still written.
        hub.ban_account("Pain", "last", "owner", None);
        stop.send(true).unwrap();
        task.await.unwrap();
        let text = fs::read_to_string(&path).unwrap();
        let lines: Vec<serde_json::Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["type"], "banned");
        assert_eq!(lines[0]["seq"], 1);
        assert_eq!(lines[1]["type"], "account_banned");
        assert_eq!(lines[1]["ban"]["account"], "Pain");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rotates_at_the_limit_and_keeps_one_old_file() {
        let dir = temp_dir("rotate");
        let path = dir.join("events.jsonl");
        // Each line is 10 bytes with its newline: two fit, a third does not.
        let mut log = EventFile::open(&path, 25).unwrap();
        for line in ["aaaaaaaaa", "bbbbbbbbb", "ccccccccc", "ddddddddd"] {
            log.append(line).unwrap();
        }
        assert_eq!(fs::read_to_string(&path).unwrap(), "ccccccccc\nddddddddd\n");
        assert_eq!(
            fs::read_to_string(rotated(&path)).unwrap(),
            "aaaaaaaaa\nbbbbbbbbb\n"
        );
        // The next rotation replaces the old file.
        log.append("eeeeeeeee").unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "eeeeeeeee\n");
        assert_eq!(
            fs::read_to_string(rotated(&path)).unwrap(),
            "ccccccccc\nddddddddd\n"
        );
        // A line longer than the limit is still written, alone.
        log.append(&"x".repeat(100)).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap().len(), 101);
        let _ = fs::remove_dir_all(&dir);
    }
}
