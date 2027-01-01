//! The small window the game opens with: its pictures, size and pace.
//!
//! TrueSRO reads the pictures from `setting/start_window`, in the order of
//! their names, and the rest from `startWindow:` in `setting/config.yaml`
//! (`client/scripts/setting/client_config.gd`). Both are files of the release
//! like all others; this only writes them.

use serde::{Deserialize, Serialize};

use super::{lock, text, Refused, Releases, SHARED};
use openlauncher_format::{Hash, Kind, Named};

const FOLDER: &str = "setting/start_window/";
const CONFIG: &str = "setting/config.yaml";
/// What the game takes.
const MAX_PICTURES: usize = 20;
const MAX_PICTURE: u64 = 8 * 1024 * 1024;

/// The start window's settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartWindow {
    /// Width and height in points.
    pub size: [u32; 2],
    /// How long each picture is shown.
    pub seconds: u32,
    /// The pictures in turn; none for the client's own.
    pub pictures: Vec<Named>,
}

impl Default for StartWindow {
    fn default() -> Self {
        Self {
            size: [400, 148],
            seconds: 2,
            pictures: Vec::new(),
        }
    }
}

/// `config.yaml` with these settings in place of those it had.
fn configured(before: &str, w: &StartWindow) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in before.lines() {
        if line.starts_with("startWindow:") {
            inside = true;
        } else if inside && (line.starts_with([' ', '\t']) || line.trim().is_empty()) {
            // A line of the old settings, or the gap after them.
        } else {
            inside = false;
            out += line;
            out.push('\n');
        }
    }
    if !out.is_empty() && !out.ends_with("\n\n") {
        out.push('\n');
    }
    let ([width, height], seconds) = (w.size, w.seconds);
    out + &format!("startWindow:\n  width: {width}\n  height: {height}\n  seconds: {seconds}\n")
}

fn ending(data: &[u8]) -> &'static str {
    match data {
        [0x89, b'P', ..] => "png",
        [0xff, 0xd8, ..] => "jpg",
        _ => "webp",
    }
}

impl Releases {
    /// The start window as it was last set here.
    pub fn start_window(&self) -> StartWindow {
        lock(&self.work).start_window.clone().unwrap_or_default()
    }

    /// Writes the start window's files into the next release.
    pub fn set_start_window(&self, w: StartWindow) -> Result<(), Refused> {
        let ([width, height], seconds) = (w.size, w.seconds);
        if !(200..=1280).contains(&width)
            || !(80..=720).contains(&height)
            || !(1..=60).contains(&seconds)
        {
            return Err("the start window is 200 to 1280 wide and 80 to 720 high, and a picture stays 1 to 60 seconds".into());
        }
        if w.pictures.len() > MAX_PICTURES || w.pictures.iter().any(|p| p.size > MAX_PICTURE) {
            return Err("the game takes 20 pictures of 8 MB each at most".into());
        }
        let pictures: Vec<Vec<u8>> = w
            .pictures
            .iter()
            .map(|p| self.asset(&p.hash.to_string()))
            .collect::<Result<_, _>>()?;
        // The configuration where it is: of one system, of several, or of all.
        let found: Vec<_> = {
            let work = lock(&self.work);
            let all = work
                .groups
                .iter()
                .filter_map(|(n, g)| Some((n.clone(), g.files.get(CONFIG)?.clone())));
            all.collect()
        };
        let name = format!("start-{}", Hash::of(text(now_nanos()).as_bytes()));
        let temporary = self.dir.join("uploads").join(&name[..40]);
        let put = |group: &str, path: &str, data: &[u8]| {
            std::fs::write(&temporary, data).map_err(text)?;
            let result = self.take(group, path, Kind::Managed, &temporary);
            let _ = std::fs::remove_file(&temporary);
            result
        };
        if found.is_empty() {
            put(SHARED, CONFIG, configured("", &w).as_bytes())?;
        }
        for (group, file) in found {
            let before = std::io::read_to_string(self.store.open(&file))
                .map_err(|e| format!("{CONFIG} cannot be read: {e}"))?;
            put(&group, CONFIG, configured(&before, &w).as_bytes())?;
        }
        self.change(|work| {
            for g in work.groups.values_mut() {
                g.files.retain(|p, _| !p.starts_with(FOLDER));
            }
            Ok(())
        })?;
        for (n, data) in pictures.iter().enumerate() {
            put(
                SHARED,
                &format!("{FOLDER}{:02}.{}", n + 1, ending(data)),
                data,
            )?;
        }
        self.change(|work| {
            work.start_window = Some(w);
            Ok(())
        })
    }
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rest_of_the_configuration_stays() {
        let w = StartWindow {
            size: [500, 200],
            seconds: 3,
            pictures: Vec::new(),
        };
        let new = "startWindow:\n  width: 500\n  height: 200\n  seconds: 3\n";
        assert_eq!(configured("", &w), new);
        let before = "# ours\nservers:\n  A:\n    host: a\nstartWindow:\n  width: 1\n\n  seconds: 9\nupdates:\n  verify: true\n";
        let after =
            format!("# ours\nservers:\n  A:\n    host: a\nupdates:\n  verify: true\n\n{new}");
        assert_eq!(configured(before, &w), after);
        assert_eq!(
            configured(&after, &w),
            after,
            "a second time changes nothing"
        );
    }
}
