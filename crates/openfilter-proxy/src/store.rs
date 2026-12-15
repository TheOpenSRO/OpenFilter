//! What outlives a restart: the address bans and the account bans, each in
//! one JSON file.

use std::fs;
use std::io;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

/// A file's shape. `version` is there so a later format can be told apart.
/// The address bans and the account bans are each a list of their own kind
/// of ban under the same key.
#[derive(Serialize, Deserialize)]
struct BanFile<B> {
    version: u32,
    bans: Vec<B>,
}

const VERSION: u32 = 1;

/// Reads the bans. A file that does not exist is no bans; a file that cannot
/// be read is an error, so a damaged file is never silently replaced.
pub(crate) fn load_bans<B: DeserializeOwned>(path: &Path) -> io::Result<Vec<B>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let file: BanFile<B> = serde_json::from_str(&text).map_err(|e| {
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
pub(crate) fn save_bans<B: Serialize + Clone>(path: &Path, bans: &[B]) -> io::Result<()> {
    let file = BanFile {
        version: VERSION,
        bans: bans.to_vec(),
    };
    let text = serde_json::to_string_pretty(&file).map_err(io::Error::other)?;
    write_whole(path, &text)
}

/// Writes `text` to a file beside `path`, then renames it onto `path`.
fn write_whole(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        if !dir.as_os_str().is_empty() {
            fs::create_dir_all(dir)?;
        }
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = Path::new(&tmp);
    fs::write(tmp, text)?;
    fs::rename(tmp, path)
}

/// Reads one value kept as JSON. A file that does not exist is `None`; a
/// file that cannot be read is an error.
pub(crate) fn load_value<T: DeserializeOwned>(path: &Path) -> io::Result<Option<T>> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    serde_json::from_str(&text).map(Some).map_err(|e| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {e}", path.display()),
        )
    })
}

/// Keeps one value as JSON (`Some`), or removes its file (`None`).
pub(crate) fn save_value<T: Serialize>(path: &Path, value: Option<&T>) -> io::Result<()> {
    match value {
        Some(value) => {
            let text = serde_json::to_string_pretty(value).map_err(io::Error::other)?;
            write_whole(path, &text)
        }
        None => match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openfilter_core::accounts::AccountBan;
    use openfilter_core::gate::Ban;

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
        assert_eq!(
            load_bans::<Ban>(&dir.join("bans.json")).unwrap(),
            Vec::new()
        );
    }

    #[test]
    fn keeps_and_removes_one_value() {
        let dir = temp_dir("value");
        let path = dir.join("state").join("maintenance.json");
        assert_eq!(load_value::<Vec<u32>>(&path).unwrap(), None);
        // Removing what is not there is not an error.
        save_value::<Vec<u32>>(&path, None).unwrap();
        save_value(&path, Some(&vec![1u32, 2])).unwrap();
        assert_eq!(load_value::<Vec<u32>>(&path).unwrap(), Some(vec![1, 2]));
        save_value::<Vec<u32>>(&path, None).unwrap();
        assert_eq!(load_value::<Vec<u32>>(&path).unwrap(), None);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "{ not json").unwrap();
        assert!(load_value::<Vec<u32>>(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_and_loads_account_bans() {
        let dir = temp_dir("accounts");
        let path = dir.join("account-bans.json");
        let bans = vec![AccountBan {
            account: "Pain".into(),
            reason: "botting".into(),
            by: "owner".into(),
            created_unix: 5,
            expires_unix: None,
        }];
        save_bans(&path, &bans).unwrap();
        assert_eq!(load_bans::<AccountBan>(&path).unwrap(), bans);
        // One kind of file is not read as the other.
        assert!(load_bans::<Ban>(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn saves_and_loads() {
        let dir = temp_dir("roundtrip");
        let path = dir.join("state").join("bans.json");
        let bans = vec![ban("203.0.113.7"), ban("2001:db8::/32")];
        save_bans(&path, &bans).unwrap();
        assert_eq!(load_bans::<Ban>(&path).unwrap(), bans);
        // Saving again replaces it, and leaves no temporary file behind.
        save_bans(&path, &bans[..1]).unwrap();
        assert_eq!(load_bans::<Ban>(&path).unwrap(), bans[..1]);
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
        assert!(load_bans::<Ban>(&path).is_err());
        fs::write(&path, r#"{"version":2,"bans":[]}"#).unwrap();
        assert!(load_bans::<Ban>(&path).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
