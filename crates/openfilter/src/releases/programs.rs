//! OpenLauncher's own programs, which this server's launchers are built from,
//! from its releases. The list of their hashes is signed: whoever can change
//! what the web address gives cannot bring another program to players.

use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;
use std::time::Duration;

use openlauncher_engine::trust;
use openlauncher_format::{Hash, Version};

use super::{text, write_whole, Refused, Releases, SYSTEMS};

/// The key OpenLauncher's releases are signed with.
const KEY: &str = include_str!("../../keys/truesro.asc");
const LIST: &str = "SHA3-384SUMS";
const MAX_LIST: u64 = 64 * 1024;
pub(super) const MAX_PROGRAM: u64 = 64 * 1024 * 1024;

/// Where programs come from, and who signs them.
pub(super) struct Programs {
    pub url: String,
    pub keys: Vec<String>,
}

impl Programs {
    /// From the configuration; `keys` is a file with other keys.
    pub fn new(url: &str, keys: Option<&std::path::Path>) -> Result<Self, Refused> {
        let keys = match keys {
            Some(path) => {
                std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?
            }
            None => KEY.to_owned(),
        };
        Ok(Self {
            url: url.trim_end_matches('/').to_owned(),
            keys: vec![keys],
        })
    }

    fn get(&self, name: &str, max: u64) -> Result<Vec<u8>, Refused> {
        let url = format!("{}/{name}", self.url);
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(120))
            .build();
        let answer = agent.get(&url).call().map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("{url} answered {code}"),
            ureq::Error::Transport(t) => format!("{url}: {t}"),
        })?;
        let mut data = Vec::new();
        let mut body = answer.into_reader().take(max + 1);
        body.read_to_end(&mut data)
            .map_err(|e| format!("{url}: {e}"))?;
        if data.len() as u64 > max {
            return Err(format!("{url} is too large"));
        }
        Ok(data)
    }
}

/// A release's list of files.
struct List {
    version: String,
    /// By name.
    files: HashMap<String, Hash>,
}

fn read(list: &str) -> Result<List, Refused> {
    let bad = || format!("{LIST} is not as it should be");
    let mut lines = list.lines();
    let version = lines
        .next()
        .and_then(|l| l.strip_prefix("# release: v"))
        .ok_or_else(bad)?;
    Version::parse(version).map_err(text)?;
    let mut files = HashMap::new();
    for line in lines {
        let (hash, name) = line.split_once("  ").ok_or_else(bad)?;
        files.insert(name.to_owned(), Hash::parse(hash).map_err(text)?);
    }
    Ok(List {
        version: version.to_owned(),
        files,
    })
}

/// What a system's program is called in a release.
fn name_of(system: &str) -> String {
    let end = if system.starts_with("windows") {
        ".exe"
    } else {
        ""
    };
    format!("openlauncher-{system}{end}")
}

impl Releases {
    /// The version of the programs that were fetched.
    pub(super) fn programs_version(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("programs").join("version")).ok()
    }

    /// Takes a system's program from the operator, who may build it alone.
    pub fn add_program(&self, system: &str, data: &[u8]) -> Result<(), Refused> {
        self.set_program(system, data)?;
        let _ = std::fs::remove_file(self.dir.join("programs").join("version"));
        Ok(())
    }

    /// Fetches the newest programs for all systems. Their version.
    pub fn fetch_programs(self: &Arc<Self>) -> Result<String, Refused> {
        if self.programs.url.is_empty() {
            return Err("programs_url is empty in [releases]".into());
        }
        let list = self.programs.get(LIST, MAX_LIST)?;
        let signature = self.programs.get(&format!("{LIST}.asc"), MAX_LIST)?;
        trust::verify(
            &list,
            &String::from_utf8_lossy(&signature),
            &self.programs.keys,
        )
        .map_err(text)?;
        let list = String::from_utf8(list).map_err(text)?;
        let List { version, files } = read(&list)?;
        // An old list with its good signature would bring old mistakes back.
        if let Some(have) = self.programs_version() {
            if Version::parse(&version).map_err(text)? < Version::parse(&have).map_err(text)? {
                return Err(format!("there is only {version}, and {have} is here"));
            }
        }
        let mut got = Vec::new();
        for system in SYSTEMS {
            let name = name_of(system);
            let Some(hash) = files.get(&name) else {
                continue;
            };
            let data = self.programs.get(&name, MAX_PROGRAM)?;
            if Hash::of(&data) != *hash {
                return Err(format!("{name} is not what the signed list says"));
            }
            got.push((system, data));
        }
        if got.is_empty() {
            return Err(format!("{LIST} names no program"));
        }
        for (system, data) in got {
            self.set_program(system, &data)?;
        }
        let path = self.dir.join("programs").join("version");
        write_whole(&path, version.as_bytes(), false)?;
        Ok(version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_list_is_read() {
        let hash = Hash::of(b"x");
        let list = format!("# release: v1.2.3\n{hash}  openlauncher-linux-x86_64\n");
        let List { version, files } = read(&list).unwrap();
        assert_eq!(version, "1.2.3");
        assert_eq!(files, HashMap::from([(name_of("linux-x86_64"), hash)]));
        for bad in ["", "# release: 1.2.3\n", "# release: v1.2\n"] {
            assert!(read(bad).is_err(), "{bad}");
        }
        assert!(read(&list.replace("  ", " ")).is_err());
        assert!(read(&list.replace(&hash.to_string()[..3], "xyz")).is_err());
    }

    #[test]
    fn the_key_here_is_a_key() {
        let error = trust::verify(b"x", "", &Programs::new("", None).unwrap().keys).unwrap_err();
        assert!(error.to_string().contains("not signed"), "{error}");
    }
}
