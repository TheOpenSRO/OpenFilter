//! What outlives a restart: the bans, in one JSON file.

use std::fs;
use std::io;
use std::path::Path;

use openfilter_core::gate::Ban;
use serde::{Deserialize, Serialize};

/// The file's shape. `version` is there so a later format can be told apart.
#[derive(Serialize, Deserialize)]
struct BanFile {
    version: u32,
    bans: Vec<Ban>,
}

const VERSION: u32 = 1;

/// Reads the bans. A file that does not exist is no bans; a file that cannot
/// be read is an error, so a damaged file is never silently replaced.
pub(crate) fn load_bans(path: &Path) -> io::Result<Vec<Ban>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let file: BanFile = serde_json::from_str(&text).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {e}", path.display()),
        )
    })?;
    if file.version != VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: version {}, this build reads version {VERSION}",
                path.display(),
                file.version
            ),
        ));
    }
    Ok(file.bans)
}

/// Writes the bans: to a file beside `path`, then renamed onto it, so the
/// file is whole or the old one.
pub(crate) fn save_bans(path: &Path, bans: &[Ban]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }
    let file = BanFile {
        version: VERSION,
        bans: bans.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = Path::new(&tmp);
    fs::write(tmp, text)?;
    fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "openfilter-store-{name}-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn ban(target: &str) -> Ban {
        Ban {
            target: target.parse().unwrap(),
            reason: "test \"quoted\"".into(),
            by: "admin".into(),
            created_unix: 5,
            expires_unix: Some(10),
        }
    }

    #[test]
    fn a_missing_file_is_no_bans() {
        let dir = temp_dir("missing");
        assert_eq!(load_bans(&dir.join("bans.json")).unwrap(), Vec::new());
    }

    #[test]
    fn saves_and_loads() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("state").join("bans.json");
        let bans = vec![ban("203.0.113.7"), ban("2001:db8::/32")];
        save_bans(&path, &bans).unwrap();
        assert_eq!(load_bans(&path).unwrap(), bans);
        // Saving again replaces it, and leaves no temporary file behind.
        save_bans(&path, &bans[..1]).unwrap();
        assert_eq!(load_bans(&path).unwrap(), bans[..1]);
        let names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names, ["bans.json"]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_file_is_an_error_not_an_empty_list() {
        let dir = temp_dir("damaged");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bans.json");
        fs::write(&path, "{ not json").unwrap();
        assert!(load_bans(&path).is_err());
        fs::write(&path, r#"{"version":2,"bans":[]}"#).unwrap();
        assert!(load_bans(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
