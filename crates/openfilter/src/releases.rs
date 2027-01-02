//! Releases of the game for the launcher (OpenLauncher).
//!
//! The operator hands files in through the panel, or puts them into a folder
//! on this machine; every file is cut into pieces once and then deleted. What
//! is being prepared starts as the release players have, so only what changes
//! is handed in again. Publishing writes the file lists, signs the release and
//! puts it in place of the one before; pieces nobody needs are deleted after a
//! time of grace. Old releases are not kept.
//!
//! The format and everything about it is OpenLauncher's (`docs/FORMAT.md`
//! there). The files below `<dir>/host` are all a launcher needs: the filter
//! serves them itself ([`host`]), or any web server does.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use openlauncher_engine::host::{Input, Store};
use openlauncher_engine::trust;
use openlauncher_format::design::Design;
use openlauncher_format::{
    check_path, Envelope, File, Hash, Kind, News, NewsItem, Release, Version, FORMAT,
};
use serde::{Deserialize, Serialize};

use crate::config::ReleasesSection;

pub mod design;
pub mod host;
mod programs;
pub mod start_window;

/// Files of every system go here.
pub const SHARED: &str = "all";
/// The systems a launcher runs on, as OpenLauncher names them.
pub const SYSTEMS: [&str; 3] = ["windows-x86_64", "linux-x86_64", "macos-universal"];
/// The most bytes one request of an upload carries. Small enough for a proxy
/// or tunnel in front of the panel that limits a request's size.
pub const CHUNK: usize = 16 * 1024 * 1024;
/// Uploads open at once.
const MAX_UPLOADS: usize = 32;
/// An upload nobody has added to for this long is dropped: the browser it came
/// from is gone.
const UPLOAD_IDLE: Duration = Duration::from_secs(15 * 60);
/// The most bytes of a signing key.
const MAX_KEY: usize = 64 * 1024;

/// The files of one system, or of all.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Group {
    /// The program the launcher starts; empty for the files of all systems.
    #[serde(default)]
    pub start: String,
    /// Each file by its path.
    #[serde(default)]
    pub files: BTreeMap<String, File>,
}

/// What players have.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Published {
    version: String,
    number: u64,
    at: u64,
    name: String,
    groups: BTreeMap<String, Group>,
    #[serde(default)]
    design: Option<Design>,
}

/// Everything remembered, in `<dir>/releases.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Work {
    /// The server's name, as players read it.
    name: String,
    /// Whether the patch number rises by itself.
    next_patch: bool,
    groups: BTreeMap<String, Group>,
    published: Option<Published>,
    design: Option<Design>,
    start_window: Option<start_window::StartWindow>,
    notices: Vec<NewsItem>,
    notices_at: Option<u64>,
    /// The design has been given one bar in place of the usual two.
    one_bar: bool,
}

/// The signing key, in `<dir>/key.json`.
#[derive(Clone, Serialize, Deserialize)]
struct Key {
    private: String,
    /// Kept only when the operator asked for it.
    #[serde(default)]
    passphrase: Option<String>,
}

struct Upload {
    group: String,
    path: String,
    kind: Kind,
    size: u64,
    have: u64,
    file: PathBuf,
    touched: Instant,
    /// A part is being written, or the whole is being taken in.
    busy: bool,
    /// How taking it in ended.
    result: Option<Result<(), Refused>>,
}

/// What is going on, for the panel.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Task {
    /// The file, or what is done with the release.
    pub what: String,
    /// Files done.
    pub done: usize,
    /// Files in all.
    pub of: usize,
}

/// One file, as the panel shows it.
#[derive(Debug, Serialize)]
pub struct FileView {
    /// Its path in the game's folder.
    pub path: String,
    /// Its size in bytes.
    pub size: u64,
    /// What a launcher does with it.
    pub kind: Kind,
    /// `new`, `changed`, or nothing when players have it like this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<&'static str>,
}

/// One group of files, as the panel shows it.
#[derive(Debug, Serialize)]
pub struct GroupView {
    /// `all` or a system.
    pub group: String,
    /// The program the launcher starts.
    pub start: String,
    /// The files.
    pub files: Vec<FileView>,
    /// Files players have and the next release does not.
    pub removed: Vec<String>,
}

/// A file that is coming in, as the panel shows it.
#[derive(Debug, Serialize)]
pub struct UploadView {
    /// Its name for the API.
    pub id: String,
    /// Where it goes.
    pub path: String,
    /// Bytes here.
    pub have: u64,
    /// Bytes in all.
    pub size: u64,
}

/// The answer to `GET /releases`.
#[derive(Debug, Serialize)]
pub struct View {
    /// The server's name, as players read it.
    pub name: String,
    /// Whether the patch number rises by itself.
    pub next_patch: bool,
    /// The version players have.
    pub version: Option<String>,
    /// When it was published.
    pub published: Option<u64>,
    /// The version the next release gets when none is given.
    pub next_version: String,
    /// Whether the next release differs from what players have.
    pub changed: bool,
    /// Whether the launcher's look does.
    pub design_changed: bool,
    /// What the players of each system would download, at most: the pieces
    /// that are not in the release they have.
    pub download: BTreeMap<String, u64>,
    /// The files.
    pub groups: Vec<GroupView>,
    /// What is going on.
    pub task: Option<Task>,
    /// Files that are coming in, from any browser.
    pub uploads: Vec<UploadView>,
    /// The folder on this machine from which files can be taken in.
    pub incoming: String,
    /// Why the last files from there were not all taken in.
    pub incoming_error: Option<String>,
}

/// What the panel may know about the signing key.
#[derive(Debug, Serialize)]
pub struct KeyView {
    /// The fingerprint; nothing without a key.
    pub fingerprint: Option<String>,
    /// The public half, armored.
    pub public: Option<String>,
    /// Whether the passphrase is kept on this machine.
    pub remembers: bool,
    /// Whether releases may go out unsigned.
    pub allow_unsigned: bool,
}

/// What is refused, in words for the operator.
pub type Refused = String;

/// The releases.
pub struct Releases {
    dir: PathBuf,
    store: Store,
    grace: u64,
    allow_unsigned: bool,
    programs: programs::Programs,
    work: Mutex<Work>,
    uploads: Mutex<HashMap<String, Upload>>,
    task: Mutex<Option<Task>>,
    incoming_error: Mutex<Option<String>>,
    /// Held while pieces are written or deleted: tidying up must not delete
    /// what a file coming in has in common with an older one.
    store_lock: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn text(e: impl std::fmt::Display) -> Refused {
    e.to_string()
}

/// Writes a whole file or none of it; `secret` for the owner's eyes only.
fn write_whole(path: &Path, data: &[u8], secret: bool) -> Result<(), Refused> {
    let new = path.with_extension("new");
    let go = || {
        let _ = std::fs::remove_file(&new);
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if secret {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = secret;
        let mut file = options.open(&new)?;
        file.write_all(data)?;
        file.sync_all()?;
        std::fs::rename(&new, path)
    };
    go().map_err(|e: std::io::Error| format!("{}: {e}", path.display()))
}

fn drop_idle(uploads: &mut HashMap<String, Upload>) {
    uploads.retain(|_, u| {
        let keep = u.busy || u.touched.elapsed() < UPLOAD_IDLE;
        if !keep {
            let _ = std::fs::remove_file(&u.file);
        }
        keep
    });
}

/// Whether a file has to be marked as a program on Linux and macOS. A browser
/// does not say; this goes by the name.
fn is_program(group: &str, path: &str, start: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path == start
        || group != "windows-x86_64"
            && (path.contains(".app/Contents/MacOS/")
                || [".sh", ".so", ".dylib", ".x86_64", ".AppImage"]
                    .iter()
                    .any(|end| name.ends_with(end))
                || group != SHARED && !name.contains('.'))
}

/// Settings belong to the player once they are there, but for those that are
/// the server's.
fn usual_kind(path: &str) -> Kind {
    let servers = path == "setting/config.yaml"
        || path.starts_with("setting/start_window/")
        || path.starts_with("setting/bot/");
    if path.starts_with("setting/") && !servers {
        Kind::Once
    } else {
        Kind::Managed
    }
}

/// The launcher that comes with TrueSRO, by its name.
fn is_the_games_launcher(path: &str) -> bool {
    let path = path.strip_prefix("Launcher/").unwrap_or(path);
    ["TrueSRO Launcher", "OpenSRO Launcher"].iter().any(|name| {
        path.strip_prefix(name)
            .is_some_and(|rest| matches!(rest, "" | ".exe") || rest.starts_with(".app/"))
    })
}

/// The launcher a file belongs to: itself, or the app it is in.
fn launcher_of(path: &str) -> &str {
    path.find(".app/").map_or(path, |at| &path[..at + 4])
}

fn known(group: &str) -> Result<(), Refused> {
    if group == SHARED || SYSTEMS.contains(&group) {
        Ok(())
    } else {
        Err(format!("there is no system {group:?}"))
    }
}

/// The files of a system: its own, and those of all that it has no own one of.
fn files_of(groups: &BTreeMap<String, Group>, system: &str) -> Vec<File> {
    let own = groups.get(system);
    let shared = groups
        .get(SHARED)
        .into_iter()
        .flat_map(|g| g.files.values());
    let mut out: Vec<File> = shared
        .filter(|f| own.is_none_or(|g| !g.files.contains_key(&f.path)))
        .cloned()
        .collect();
    out.extend(own.into_iter().flat_map(|g| g.files.values().cloned()));
    out
}

fn pieces(groups: &BTreeMap<String, Group>) -> HashSet<Hash> {
    groups
        .values()
        .flat_map(|g| g.files.values())
        .flat_map(|f| f.pieces.iter().map(|p| p.hash))
        .collect()
}

impl Releases {
    /// Opens the folder, which need not exist yet.
    pub fn open(section: &ReleasesSection) -> Result<Self, Refused> {
        let dir = section.dir.clone();
        for sub in ["host", "incoming"] {
            let d = dir.join(sub);
            std::fs::create_dir_all(&d).map_err(|e| format!("{}: {e}", d.display()))?;
        }
        // Parts of uploads that were under way when the filter stopped.
        let parts = dir.join("uploads");
        if parts.is_dir() {
            std::fs::remove_dir_all(&parts).map_err(|e| format!("{}: {e}", parts.display()))?;
        }
        std::fs::create_dir_all(&parts).map_err(|e| format!("{}: {e}", parts.display()))?;
        let path = dir.join("releases.json");
        let work = match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map_err(|e| format!("{} is damaged: {e}", path.display()))?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Work {
                next_patch: true,
                ..Work::default()
            },
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let mut work: Work = work;
        // Once: whoever gives the launcher two bars after this keeps them.
        if !work.one_bar {
            work.one_bar = true;
            if let Some(d) = &mut work.design {
                openlauncher_format::classic::one_bar(d);
            }
        }
        Ok(Self {
            store: Store::new(dir.join("host")),
            dir,
            grace: u64::from(section.grace_minutes) * 60,
            allow_unsigned: section.allow_unsigned,
            programs: programs::Programs::new(
                &section.programs_url,
                section.programs_keys.as_deref(),
            )?,
            work: Mutex::new(work),
            uploads: Mutex::new(HashMap::new()),
            task: Mutex::new(None),
            incoming_error: Mutex::new(None),
            store_lock: Mutex::new(()),
        })
    }

    /// Changes what is remembered: on disk first, then here.
    fn change<T>(&self, f: impl FnOnce(&mut Work) -> Result<T, Refused>) -> Result<T, Refused> {
        let mut work = lock(&self.work);
        let mut next = work.clone();
        let out = f(&mut next)?;
        if next != *work {
            let bytes = serde_json::to_vec(&next).map_err(text)?;
            write_whole(&self.dir.join("releases.json"), &bytes, false)?;
            *work = next;
        }
        Ok(out)
    }

    /// What the panel shows.
    pub fn view(&self) -> View {
        let work = lock(&self.work).clone();
        let none = BTreeMap::new();
        let before = work.published.as_ref().map_or(&none, |p| &p.groups);
        let groups = std::iter::once(SHARED)
            .chain(SYSTEMS)
            .map(|name| {
                let group = work.groups.get(name).cloned().unwrap_or_default();
                let old = before.get(name).cloned().unwrap_or_default();
                GroupView {
                    removed: old
                        .files
                        .keys()
                        .filter(|p| !group.files.contains_key(*p))
                        .cloned()
                        .collect(),
                    files: group
                        .files
                        .values()
                        .map(|f| FileView {
                            path: f.path.clone(),
                            size: f.size(),
                            kind: f.kind,
                            state: match old.files.get(&f.path) {
                                None => Some("new"),
                                Some(o) if o != f => Some("changed"),
                                Some(_) => None,
                            },
                        })
                        .collect(),
                    start: group.start,
                    group: name.into(),
                }
            })
            .collect();
        let download = SYSTEMS
            .iter()
            .filter(|s| work.groups.get(**s).is_some_and(|g| !g.start.is_empty()))
            .map(|s| {
                let mut have: HashSet<Hash> = files_of(before, s)
                    .iter()
                    .flat_map(|f| f.pieces.iter().map(|p| p.hash))
                    .collect();
                let new = files_of(&work.groups, s);
                let new = new.iter().flat_map(|f| &f.pieces);
                let bytes = new
                    .filter(|p| have.insert(p.hash))
                    .map(|p| u64::from(p.len));
                ((*s).to_owned(), bytes.sum())
            })
            .collect();
        View {
            next_version: next_version(&work),
            changed: work.published.as_ref().is_none_or(|p| {
                p.groups != work.groups || p.name != work.name || p.design != work.design
            }),
            design_changed: work
                .published
                .as_ref()
                .is_some_and(|p| p.design != work.design),
            version: work.published.as_ref().map(|p| p.version.clone()),
            published: work.published.as_ref().map(|p| p.at),
            name: work.name,
            next_patch: work.next_patch,
            download,
            groups,
            task: lock(&self.task).clone(),
            uploads: lock(&self.uploads)
                .iter()
                .filter(|(_, u)| u.result.is_none())
                .map(|(id, u)| UploadView {
                    id: id.clone(),
                    path: u.path.clone(),
                    have: u.have,
                    size: u.size,
                })
                .collect(),
            incoming: self.dir.join("incoming").display().to_string(),
            incoming_error: lock(&self.incoming_error).clone(),
        }
    }

    /// Sets the server's name and whether the patch number rises by itself.
    pub fn settings(&self, name: Option<&str>, next_patch: Option<bool>) -> Result<(), Refused> {
        self.change(|w| {
            if let Some(name) = name {
                let name = name.trim();
                // The game's login screen shows up to 40.
                if name.is_empty()
                    || name.chars().count() > 40
                    || name.chars().any(char::is_control)
                {
                    return Err("the name has 1 to 40 characters".into());
                }
                w.name = name.into();
            }
            w.next_patch = next_patch.unwrap_or(w.next_patch);
            Ok(())
        })
    }

    /// Names the program a system's launcher starts.
    pub fn set_start(&self, group: &str, path: &str) -> Result<(), Refused> {
        if !SYSTEMS.contains(&group) {
            return Err(format!("there is no system {group:?}"));
        }
        self.change(|w| {
            let g = w.groups.entry(group.into()).or_default();
            let Some(file) = g.files.get_mut(path) else {
                return Err(format!("{path} is not one of the system's own files"));
            };
            file.exec = true;
            g.start = path.into();
            Ok(())
        })
    }

    /// Changes what a launcher does with a file.
    pub fn set_kind(&self, group: &str, path: &str, kind: Kind) -> Result<(), Refused> {
        self.change(|w| {
            let file = w.groups.get_mut(group).and_then(|g| g.files.get_mut(path));
            file.ok_or("there is no such file")?.kind = kind;
            Ok(())
        })
    }

    /// Takes a file, or a folder with all in it, out of the next release.
    /// How many files that were.
    pub fn remove(&self, group: &str, path: &str) -> Result<usize, Refused> {
        self.change(|w| {
            let g = w.groups.get_mut(group).ok_or("there is no such file")?;
            let (had, folder) = (g.files.len(), format!("{}/", path.trim_end_matches('/')));
            g.files.retain(|p, _| p != path && !p.starts_with(&folder));
            if had == g.files.len() {
                return Err("there is no such file".into());
            }
            if !g.start.is_empty() && !g.files.contains_key(&g.start) {
                g.start.clear();
            }
            Ok(had - g.files.len())
        })
    }

    /// Goes back to what players have.
    pub fn undo(&self) -> Result<(), Refused> {
        self.change(|w| {
            w.groups = w
                .published
                .as_ref()
                .map(|p| p.groups.clone())
                .unwrap_or_default();
            w.design = w.published.as_ref().and_then(|p| p.design.clone());
            Ok(())
        })
    }

    /// Begins an upload: the name for its parts.
    pub fn begin(
        &self,
        group: &str,
        path: &str,
        size: u64,
        kind: Option<Kind>,
    ) -> Result<String, Refused> {
        self.may_add(group, path)?;
        let mut uploads = lock(&self.uploads);
        drop_idle(&mut uploads);
        if uploads.values().filter(|u| u.result.is_none()).count() >= MAX_UPLOADS {
            return Err("too many uploads are open".into());
        }
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(text)?;
        let id = crate::packs::hex(&bytes);
        let file = self.dir.join("uploads").join(&id);
        std::fs::File::create(&file).map_err(|e| format!("{}: {e}", file.display()))?;
        let upload = Upload {
            group: group.into(),
            path: path.into(),
            kind: kind.unwrap_or_else(|| usual_kind(path)),
            size,
            have: 0,
            file,
            touched: Instant::now(),
            busy: false,
            result: None,
        };
        uploads.insert(id.clone(), upload);
        Ok(id)
    }

    /// Whether a file of this name may come in.
    fn may_add(&self, group: &str, path: &str) -> Result<(), Refused> {
        known(group)?;
        check_path(path).map_err(text)?;
        let work = lock(&self.work);
        let like = |f: &&String| f.as_str() != path && f.to_lowercase() == path.to_lowercase();
        match work
            .groups
            .get(group)
            .and_then(|g| g.files.keys().find(like))
        {
            Some(other) => Err(format!(
                "{path}: there is already {other}, and Windows does not tell them apart"
            )),
            None => Ok(()),
        }
    }

    /// Writes one part at `offset`. How many bytes there are now. A part that
    /// was there before is taken as read: its answer may have got lost.
    pub fn part(&self, id: &str, offset: u64, data: &[u8]) -> Result<u64, Refused> {
        let (file, have, size) = {
            let mut uploads = lock(&self.uploads);
            let u = uploads.get_mut(id).ok_or("there is no such upload")?;
            if u.result.is_some() {
                return Err("this upload is over".into());
            }
            let end = offset.saturating_add(data.len() as u64);
            if end <= u.have {
                return Ok(u.have);
            }
            if u.busy || offset != u.have {
                return Err(format!("the next part begins at {}", u.have));
            }
            if end > u.size {
                return Err("this is more than the file's size".into());
            }
            u.busy = true;
            (u.file.clone(), u.have, u.size)
        };
        let wrote = || {
            let mut f = std::fs::OpenOptions::new().write(true).open(&file)?;
            // What a part that broke off left behind is written over.
            f.set_len(have)?;
            std::io::Seek::seek(&mut f, std::io::SeekFrom::End(0))?;
            f.write_all(data)
        };
        let result = wrote();
        let mut uploads = lock(&self.uploads);
        let u = uploads.get_mut(id).ok_or("there is no such upload")?;
        (u.busy, u.touched) = (false, Instant::now());
        result.map_err(|e| format!("writing the upload: {e}"))?;
        u.have = have + data.len() as u64;
        debug_assert!(u.have <= size);
        Ok(u.have)
    }

    /// Begins to take a complete upload into the next release. What comes back
    /// does that, which is slow for a large file; [`Releases::ended`] tells
    /// how it went.
    pub fn finish(self: &Arc<Self>, id: &str) -> Result<impl FnOnce() + Send + 'static, Refused> {
        let (group, path, kind, file) = {
            let mut uploads = lock(&self.uploads);
            let u = uploads.get_mut(id).ok_or("there is no such upload")?;
            if u.busy || u.result.is_some() {
                return Err("this file is being taken in already".into());
            }
            if u.have != u.size {
                return Err(format!("only {} of {} bytes are here", u.have, u.size));
            }
            u.busy = true;
            (u.group.clone(), u.path.clone(), u.kind, u.file.clone())
        };
        let (this, id) = (Arc::clone(self), id.to_owned());
        Ok(move || {
            let result = this.take(&group, &path, kind, &file);
            let _ = std::fs::remove_file(&file);
            if let Some(u) = lock(&this.uploads).get_mut(&id) {
                (u.busy, u.touched, u.result) = (false, Instant::now(), Some(result));
            }
        })
    }

    /// Whether a finished upload is in the next release now, or why not. Once
    /// that is told, the upload is forgotten.
    pub fn ended(&self, id: &str) -> Result<bool, Refused> {
        let mut uploads = lock(&self.uploads);
        let u = uploads.get(id).ok_or("there is no such upload")?;
        if u.result.is_none() {
            return Ok(false);
        }
        match uploads.remove(id).and_then(|u| u.result) {
            Some(Err(e)) => Err(e),
            _ => Ok(true),
        }
    }

    /// Gives an upload up.
    pub fn cancel(&self, id: &str) {
        let mut uploads = lock(&self.uploads);
        if uploads.get(id).is_some_and(|u| !u.busy) {
            if let Some(u) = uploads.remove(id) {
                let _ = std::fs::remove_file(u.file);
            }
        }
    }

    /// Cuts a file up and puts it into the next release.
    fn take(&self, group: &str, path: &str, kind: Kind, from: &Path) -> Result<(), Refused> {
        self.may_add(group, path)?;
        let launcher = kind == Kind::Launcher
            || is_the_games_launcher(path)
            || design::holds_a_launcher(group, path, from);
        if launcher && kind != Kind::Launcher {
            if group == SHARED {
                return Err("a launcher is for one system: add it there".into());
            }
            let work = lock(&self.work);
            let other = work.groups.get(group).and_then(|g| {
                let mut all = g.files.iter().filter(|(_, f)| f.kind == Kind::Launcher);
                all.find(|(p, _)| launcher_of(p) != launcher_of(path))
            });
            if let Some((other, _)) = other {
                return Err(format!(
                    "left out, because the release has a launcher already: {}. Remove that one to use this",
                    launcher_of(other)
                ));
            }
        }
        let _store = lock(&self.store_lock);
        let input = Input {
            path: path.into(),
            from: from.into(),
            kind,
            exec: false,
        };
        let mut file = self.store.add_file(&input).map_err(text)?;
        self.change(|w| {
            let g = w.groups.entry(group.into()).or_default();
            if let Some(old) = g.files.get(path) {
                // A new version of a file is treated as the old one was.
                file.kind = old.kind;
            }
            if launcher {
                file.kind = Kind::Launcher;
            }
            // The first program of a system is most likely the game.
            if g.start.is_empty()
                && group != SHARED
                && !launcher
                && looks_like_the_game(group, path)
            {
                g.start = path.into();
            }
            file.exec =
                is_program(group, path, &g.start) || launcher && design::is_the_program(path);
            g.files.insert(path.into(), file);
            // An app is one launcher with all its files, whichever came first.
            let app = launcher_of(path);
            if path.contains(".app/") {
                let mut all: Vec<_> = g
                    .files
                    .iter_mut()
                    .filter(|(p, _)| launcher_of(p) == app)
                    .collect();
                if all.iter().any(|(_, f)| f.kind == Kind::Launcher) {
                    all.iter_mut().for_each(|(_, f)| f.kind = Kind::Launcher);
                }
            }
            Ok(())
        })
    }

    /// Finds what lies in `incoming/<group>`. What comes back takes it in and
    /// deletes it there, which is slow for large files; the view's `task` tells
    /// how far it is, and `incoming_error` what went wrong.
    pub fn take_incoming(
        self: &Arc<Self>,
    ) -> Result<(usize, impl FnOnce() + Send + 'static), Refused> {
        let root = self.dir.join("incoming");
        let mut found = Vec::new();
        for group in std::iter::once(SHARED).chain(SYSTEMS) {
            let dir = root.join(group);
            if dir.is_dir() {
                walk(&dir, &dir, group, &mut found)?;
            }
        }
        if found.is_empty() {
            return Err(format!("there are no files in {}", root.display()));
        }
        let mut task = lock(&self.task);
        if task.is_some() {
            return Err("files are being taken in already".into());
        }
        *task = Some(Task {
            what: String::new(),
            done: 0,
            of: found.len(),
        });
        *lock(&self.incoming_error) = None;
        let this = Arc::clone(self);
        let count = found.len();
        Ok((count, move || {
            for (done, (group, path, from)) in found.iter().enumerate() {
                *lock(&this.task) = Some(Task {
                    what: path.clone(),
                    done,
                    of: count,
                });
                let result = this
                    .take(group, path, usual_kind(path), from)
                    .and_then(|()| {
                        std::fs::remove_file(from).map_err(|e| format!("{}: {e}", from.display()))
                    });
                if let Err(e) = result {
                    *lock(&this.incoming_error) = Some(format!("{path}: {e}"));
                    // A launcher that is not wanted keeps nothing else out.
                    if !is_the_games_launcher(path) {
                        break;
                    }
                }
            }
            *lock(&this.task) = None;
        }))
    }

    fn key(&self) -> Result<Option<Key>, Refused> {
        let path = self.dir.join("key.json");
        match std::fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| format!("{} is damaged", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// What the panel may know about the key: never the private half.
    pub fn key_view(&self) -> Result<KeyView, Refused> {
        let key = self.key()?;
        let public = key
            .as_ref()
            .map(|k| trust::public_key(&k.private).map_err(text))
            .transpose()?;
        let (public, fingerprint) = public.unzip();
        Ok(KeyView {
            fingerprint,
            public,
            remembers: key.is_some_and(|k| k.passphrase.is_some()),
            allow_unsigned: self.allow_unsigned,
        })
    }

    /// Keeps a private key, once it has signed something. The passphrase is
    /// kept only with `remember`.
    pub fn set_key(&self, private: &str, passphrase: &str, remember: bool) -> Result<(), Refused> {
        if private.len() > MAX_KEY {
            return Err("this is too long for a key".into());
        }
        trust::sign(b"OpenFilter", private, passphrase).map_err(text)?;
        let key = Key {
            private: private.into(),
            passphrase: (remember || passphrase.is_empty()).then(|| passphrase.into()),
        };
        write_whole(
            &self.dir.join("key.json"),
            &serde_json::to_vec(&key).map_err(text)?,
            true,
        )
    }

    /// Forgets the key.
    pub fn forget_key(&self) -> Result<(), Refused> {
        match std::fs::remove_file(self.dir.join("key.json")) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(text(e)),
            _ => Ok(()),
        }
    }

    fn sign(&self, release: String, passphrase: Option<&str>) -> Result<Envelope, Refused> {
        let signature = match self.key()? {
            Some(key) => {
                let word = passphrase.or(key.passphrase.as_deref());
                let word = word.ok_or("the key's passphrase is needed")?;
                trust::sign(release.as_bytes(), &key.private, word).map_err(text)?
            }
            None if self.allow_unsigned => String::new(),
            None => return Err("there is no signing key yet".into()),
        };
        Ok(Envelope { release, signature })
    }

    /// Publishes the next release in place of the one players have. Its version.
    pub fn publish(
        &self,
        version: Option<&str>,
        passphrase: Option<&str>,
    ) -> Result<String, Refused> {
        // Half of what was handed in must not go out.
        let Ok(_store) = self.store_lock.try_lock() else {
            return Err("files are still being taken in".into());
        };
        drop_idle(&mut lock(&self.uploads));
        if lock(&self.task).is_some() || lock(&self.uploads).values().any(|u| u.result.is_none()) {
            return Err("files are still coming in: wait for them, or cancel them".into());
        }
        let work = lock(&self.work).clone();
        if work.name.is_empty() {
            return Err("the server has no name yet".into());
        }
        let version = match version {
            Some(v) => v.trim().to_owned(),
            None if work.next_patch || work.published.is_none() => next_version(&work),
            None => return Err("give the version".into()),
        };
        let new = Version::parse(&version).map_err(text)?;
        if let Some(p) = &work.published {
            if Version::parse(&p.version).is_ok_and(|old| new <= old) {
                return Err(format!(
                    "players have {} already: the version has to be higher",
                    p.version
                ));
            }
        }
        let mut systems = BTreeMap::new();
        for system in SYSTEMS {
            let Some(group) = work.groups.get(system).filter(|g| !g.files.is_empty()) else {
                continue;
            };
            // Building the launcher puts it into every system, also one the game
            // does not exist for. That is no reason to hold back the others.
            if group.start.is_empty() && group.files.values().all(|f| f.kind == Kind::Launcher) {
                continue;
            }
            if group.start.is_empty() {
                return Err(format!("{system}: choose the program that starts the game"));
            }
            let files = files_of(&work.groups, system);
            let named = self.store.add_list(files, &group.start);
            systems.insert(
                system.to_owned(),
                named.map_err(|e| format!("{system}: {e}"))?,
            );
        }
        if systems.is_empty() {
            return Err("no system has any files yet".into());
        }
        // What launchers were given counts, not what this folder remembers.
        let current = self.store.current().map_err(text)?;
        let release = Release {
            format: FORMAT,
            name: work.name.clone(),
            version: version.clone(),
            number: current.as_ref().map_or(1, |r| r.number + 1),
            published: now(),
            systems,
            design: match &work.design {
                Some(d) => Some(self.pack_design(d)?),
                None => current.and_then(|r| r.design),
            },
        };
        release.check().map_err(text)?;
        let envelope = self.sign(serde_json::to_string(&release).map_err(text)?, passphrase)?;
        self.store.publish(&envelope).map_err(text)?;
        self.change(|w| {
            w.published = Some(Published {
                version: version.clone(),
                number: release.number,
                at: release.published,
                name: work.name,
                groups: work.groups,
                design: work.design,
            });
            Ok(())
        })?;
        self.prune()?;
        Ok(version)
    }

    /// Deletes pieces that neither the release nor the next one needs, when the
    /// time of grace is over.
    fn prune(&self) -> Result<(), Refused> {
        let keep = pieces(&lock(&self.work).groups);
        self.store
            .prune(self.grace, now(), &keep)
            .map(|_| ())
            .map_err(text)
    }

    /// Tidies up; called every now and then.
    pub fn tidy(&self) {
        // Not in the way of a file that is coming in: the next time will do.
        if let Ok(_store) = self.store_lock.try_lock() {
            if let Err(e) = self.prune().and_then(|()| self.tidy_assets()) {
                tracing::warn!("tidying up the releases: {e}");
            }
        }
    }

    /// The notices launchers show, the newest first, and when they went out.
    pub fn notices(&self) -> (Vec<NewsItem>, Option<u64>) {
        let work = lock(&self.work);
        (work.notices.clone(), work.notices_at)
    }

    /// Signs the notices and puts them in place of those before.
    pub fn set_notices(
        &self,
        items: Vec<NewsItem>,
        passphrase: Option<&str>,
    ) -> Result<(), Refused> {
        let news = News {
            format: FORMAT,
            items,
        };
        let json = serde_json::to_string(&news).map_err(text)?;
        News::parse(&json).map_err(text)?;
        let envelope = self.sign(json, passphrase)?;
        self.store.publish_news(&envelope).map_err(text)?;
        self.change(|w| {
            (w.notices, w.notices_at) = (news.items, Some(now()));
            Ok(())
        })
    }
}

fn looks_like_the_game(group: &str, path: &str) -> bool {
    let name = path.to_lowercase();
    match group {
        "windows-x86_64" => name.ends_with(".exe") && !name.contains('/'),
        "macos-universal" => name.contains(".app/contents/macos/"),
        _ => !name.contains('/') && (name.ends_with(".x86_64") || name.ends_with(".appimage")),
    }
}

fn next_version(work: &Work) -> String {
    let last = work
        .published
        .as_ref()
        .and_then(|p| Version::parse(&p.version).ok());
    last.map_or(Version(1, 0, 0), Version::next_patch)
        .to_string()
}

fn walk(
    root: &Path,
    dir: &Path,
    group: &str,
    out: &mut Vec<(String, String, PathBuf)>,
) -> Result<(), Refused> {
    let bad = |e: std::io::Error| format!("{}: {e}", dir.display());
    for entry in std::fs::read_dir(dir).map_err(bad)? {
        let entry = entry.map_err(bad)?;
        let (path, kind) = (entry.path(), entry.file_type().map_err(bad)?);
        if kind.is_dir() {
            walk(root, &path, group, out)?;
        } else if kind.is_file() {
            let below = path.strip_prefix(root).map_err(text)?;
            let parts: Option<Vec<&str>> = below.iter().map(|p| p.to_str()).collect();
            let name = parts
                .ok_or_else(|| format!("{}: the name is not text", path.display()))?
                .join("/");
            out.push((group.into(), name, path));
        } else {
            return Err(format!("{} is not a plain file", path.display()));
        }
    }
    out.sort();
    Ok(())
}

#[cfg(test)]
mod tests;
