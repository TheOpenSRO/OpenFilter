//! The launcher's look, and launchers made ready for this server.
//!
//! The look is a design in OpenLauncher's format (`docs/DESIGN.md` there),
//! drawn by the panel's editor and by the launcher alike. It goes out with the
//! next release, and into every launcher that is built here: the launcher's
//! program, with the server's addresses, keys and look at its end.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use openlauncher_engine::bundle::{Bundle, Config, MARK};
use openlauncher_format::classic::Links;
use openlauncher_format::design::{is_web_address, Design, MAX_ASSET_BYTES};
use openlauncher_format::{Hash, Kind, Named};
use openlauncher_import::{from_client, own, own_pictures, Look};
use serde::{Deserialize, Serialize};

use super::{lock, now, text, write_whole, Refused, Releases, SYSTEMS};

/// The most bytes of a launcher's program.
pub const MAX_PROGRAM: usize = 64 * 1024 * 1024;

/// What launchers built here are told, in `<dir>/launcher.json`.
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Launcher {
    /// Where the releases are; the ones after the first are mirrors.
    pub addresses: Vec<String>,
    /// Certificate authorities to trust instead of the system's (PEM).
    pub authorities: String,
    /// The launchers' own certificate for mTLS (PEM).
    pub certificate: String,
    /// Its private key (PEM).
    pub key: String,
}

/// A file launchers are built from, or one that was built.
#[derive(Debug, Serialize)]
pub struct Program {
    /// Its name for a player.
    pub name: String,
    /// Its size.
    pub size: u64,
    /// When it was put there.
    pub at: Option<u64>,
}

/// The answer to `GET /releases/design`.
#[derive(Debug, Serialize)]
pub struct DesignView {
    /// The look that is being prepared.
    pub design: Design,
    /// Whether players have it like this.
    pub published: bool,
    /// Where launchers look for releases.
    pub addresses: Vec<String>,
    /// Whether launchers trust authorities of the operator's own.
    pub authorities: bool,
    /// Whether launchers have a certificate to show.
    pub certificate: bool,
    /// What the operator's own icon is known by; nothing for the launcher's own.
    pub icon: Option<Hash>,
    /// The launcher's programs, by system.
    pub programs: BTreeMap<String, Program>,
    /// The version of the programs, when they were fetched and not added by hand.
    pub programs_version: Option<String>,
    /// The launchers built, by system.
    pub built: BTreeMap<String, Program>,
    /// Whether the client's pictures can be taken over.
    pub client: bool,
}

/// A picture or font that came in.
#[derive(Debug, Serialize)]
pub struct Asset {
    /// What a design names it by.
    #[serde(flatten)]
    pub named: Named,
    /// A picture's width and height; nothing for a font.
    pub size_px: Option<[u32; 2]>,
}

/// Where a look comes from.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum From {
    /// The launcher's own pictures.
    Own,
    /// The operator's own client.
    Client,
}

fn is_font(data: &[u8]) -> bool {
    [&b"\0\x01\0\0"[..], b"OTTO", b"true"]
        .iter()
        .any(|m| data.starts_with(m))
}

/// Whether `data` is a program for `system` that reads what is at its end.
fn is_launcher(system: &str, data: &[u8]) -> bool {
    let starts: &[&[u8]] = match system {
        "windows-x86_64" => &[b"MZ"],
        "linux-x86_64" => &[b"\x7fELF"],
        _ => &[b"\xca\xfe\xba\xbe", b"\xcf\xfa\xed\xfe"],
    };
    starts.iter().any(|s| data.starts_with(s)) && data.windows(MARK.len()).any(|w| w == MARK)
}

/// Whether the file `from`, to be called `path`, is OpenLauncher, under any name.
pub(super) fn holds_a_launcher(group: &str, path: &str, from: &Path) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let may_be = match group {
        "windows-x86_64" => name.to_lowercase().ends_with(".exe"),
        "linux-x86_64" => !name.contains('.') || name.ends_with(".x86_64"),
        MAC => path.contains(".app/Contents/MacOS/"),
        _ => false,
    };
    let small = || std::fs::metadata(from).is_ok_and(|m| m.len() <= MAX_LAUNCHER);
    may_be && small() && std::fs::read(from).is_ok_and(|data| is_launcher(group, &data))
}

/// No launcher is larger, with all its pictures.
const MAX_LAUNCHER: u64 = 128 << 20;

/// The system whose launchers are folders.
const MAC: &str = "macos-universal";

/// Of a launcher's files, the one that is run.
pub(super) fn is_the_program(path: &str) -> bool {
    !path.contains(".app/") || path.contains(".app/Contents/MacOS/")
}

/// What a browser saves a launcher as. A folder comes packed.
fn download_name(name: String) -> String {
    match name.strip_suffix(".app") {
        Some(name) => format!("{name}.zip"),
        None => name,
    }
}

fn zipped(files: &[(String, Vec<u8>)]) -> zip::result::ZipResult<Vec<u8>> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (path, data) in files {
        let mode = if is_the_program(path) { 0o755 } else { 0o644 };
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .unix_permissions(mode);
        zip.start_file(path.as_str(), options)?;
        zip.write_all(data)?;
    }
    Ok(zip.finish()?.into_inner())
}

fn about(path: &Path, name: String) -> Option<Program> {
    let m = std::fs::metadata(path).ok()?;
    let at = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    Some(Program {
        name,
        size: m.len(),
        at: at.map(|d| d.as_secs()),
    })
}

impl Releases {
    fn assets(&self) -> PathBuf {
        self.dir.join("design")
    }

    /// The name of the launcher's file for players.
    fn launcher_name(&self, system: &str) -> String {
        let name: String = lock(&self.work)
            .name
            .chars()
            .filter(|c| c.is_alphanumeric() || " -_".contains(*c))
            .collect();
        let end = match system {
            "windows-x86_64" => ".exe",
            MAC => ".app",
            _ => "",
        };
        format!("{} Launcher{end}", name.trim())
            .trim_start()
            .to_owned()
    }

    fn launcher(&self) -> Result<Launcher, Refused> {
        let path = self.dir.join("launcher.json");
        match std::fs::read(&path) {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|_| format!("{} is damaged", path.display()))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Launcher::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// Sets what launchers built from now on are told. What is not given stays.
    pub fn set_launcher(
        &self,
        addresses: Option<Vec<String>>,
        authorities: Option<String>,
        certificate: Option<(String, String)>,
    ) -> Result<(), Refused> {
        let mut all = self.launcher()?;
        if let Some(addresses) = addresses {
            let addresses: Vec<String> = addresses
                .iter()
                .map(|a| a.trim().trim_end_matches('/').to_owned())
                .filter(|a| !a.is_empty())
                .collect();
            if addresses.len() > 10
                || addresses
                    .iter()
                    .any(|a| !is_web_address(a) || a.contains(['?', '#']))
            {
                return Err(
                    "an address begins with https:// or http://, and there are at most 10".into(),
                );
            }
            all.addresses = addresses;
        }
        for pem in [
            authorities.as_deref(),
            certificate.as_ref().map(|c| c.0.as_str()),
        ]
        .into_iter()
        .flatten()
        {
            if !pem.is_empty() && !pem.contains("-----BEGIN CERTIFICATE-----") {
                return Err("this is not a certificate in PEM form".into());
            }
        }
        if let Some(authorities) = authorities {
            all.authorities = authorities;
        }
        if let Some((certificate, key)) = certificate {
            if certificate.is_empty() != key.is_empty()
                || !key.is_empty() && !key.contains("PRIVATE KEY-----")
            {
                return Err("the launchers' certificate and its private key go together".into());
            }
            (all.certificate, all.key) = (certificate, key);
        }
        write_whole(
            &self.dir.join("launcher.json"),
            &serde_json::to_vec(&all).map_err(text)?,
            true,
        )
    }

    fn own_icon(&self) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join("icon.png")).ok()
    }

    /// The icon of launchers built from now on (PNG).
    pub fn icon(&self) -> Vec<u8> {
        self.own_icon()
            .unwrap_or_else(|| openlauncher_engine::icon::OWN.to_vec())
    }

    /// Takes a picture as the icon of launchers built from now on; nothing
    /// for the launcher's own again.
    pub fn set_icon(&self, data: &[u8]) -> Result<(), Refused> {
        let path = self.dir.join("icon.png");
        if data.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(text(e)),
                _ => Ok(()),
            };
        }
        let icon = openlauncher_import::icon(data)
            .map_err(|_| "this is no picture that can be an icon: PNG, JPEG, WebP and BMP can")?;
        write_whole(&path, &icon, false)
    }

    fn keep(&self, look: &Look) -> Result<(), Refused> {
        for data in look.assets.values() {
            self.keep_asset(data)?;
        }
        Ok(())
    }

    fn keep_asset(&self, data: &[u8]) -> Result<Named, Refused> {
        let named = Named {
            hash: Hash::of(data),
            size: data.len() as u64,
        };
        let path = self.assets().join(named.hash.to_string());
        if !path.is_file() {
            std::fs::create_dir_all(self.assets()).map_err(text)?;
            write_whole(&path, data, false)?;
        }
        Ok(named)
    }

    /// A picture or font of a design.
    pub fn asset(&self, hash: &str) -> Result<Vec<u8>, Refused> {
        let hash = Hash::parse(hash).map_err(text)?;
        std::fs::read(self.assets().join(hash.to_string()))
            .map_err(|_| "there is no such picture or font".into())
    }

    /// The look, and what there is to build launchers with.
    pub fn design(&self, assets: Option<&Path>) -> Result<DesignView, Refused> {
        let (draft, published) = {
            let work = lock(&self.work);
            let published = work
                .published
                .as_ref()
                .is_some_and(|p| p.design == work.design);
            (work.design.clone(), published)
        };
        let design = match draft {
            Some(d) => d,
            None => {
                let look = own(&Links::default());
                self.keep(&look)?;
                look.design
            }
        };
        let launcher = self.launcher()?;
        let of = |folder: &str| {
            SYSTEMS
                .iter()
                .filter_map(|s| {
                    Some((
                        (*s).to_owned(),
                        about(&self.dir.join(folder).join(s), self.launcher_name(s))?,
                    ))
                })
                .collect()
        };
        Ok(DesignView {
            design,
            published,
            addresses: launcher.addresses,
            authorities: !launcher.authorities.is_empty(),
            certificate: !launcher.certificate.is_empty(),
            icon: self.own_icon().map(|i| Hash::of(&i)),
            programs: of("programs"),
            built: of("launchers"),
            programs_version: self.programs_version(),
            client: self.media(assets).is_some(),
        })
    }

    /// Keeps a look for the next release and the launchers built from now on.
    pub fn set_design(&self, design: Design) -> Result<(), Refused> {
        design.check().map_err(text)?;
        for (name, file) in design.pictures.iter().chain(&design.fonts) {
            let there = std::fs::metadata(self.assets().join(file.hash.to_string()));
            if there.map(|m| m.len()).ok() != Some(file.size) {
                return Err(format!("the picture or font {name} is not here"));
            }
        }
        self.change(|w| {
            w.design = Some(design);
            Ok(())
        })
    }

    /// Takes in a picture or a font. Pictures of other kinds become PNG.
    pub fn add_asset(&self, data: &[u8]) -> Result<Asset, Refused> {
        let (data, size_px) = if is_font(data) {
            (data.to_vec(), None)
        } else {
            let (data, size) = openlauncher_import::picture(data).map_err(|_| {
                "this is no picture or font that can be used: PNG, JPEG, WebP, BMP, TTF and OTF can"
            })?;
            (data, Some(size))
        };
        if data.len() as u64 > MAX_ASSET_BYTES {
            return Err("this file is too large for a launcher".into());
        }
        Ok(Asset {
            named: self.keep_asset(&data)?,
            size_px,
        })
    }

    /// The client's archive that has its launcher's pictures: among the files
    /// of the release, or in the folder of `[assets]`.
    fn media(&self, assets: Option<&Path>) -> Option<Media> {
        let is = |p: &str| p.to_lowercase().rsplit('/').next() == Some("media.pk2");
        let work = lock(&self.work);
        let file = work
            .groups
            .values()
            .flat_map(|g| g.files.values())
            .find(|f| is(&f.path));
        if let Some(f) = file {
            return Some(Media::Pieces(Box::new(f.clone())));
        }
        let here = std::fs::read_dir(assets?).ok()?.flatten().map(|e| e.path());
        here.into_iter()
            .find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(is))
            .map(Media::File)
    }

    /// Begins again from the launcher's own look or the client's. The links of
    /// the look before are kept where the new one has the same buttons.
    pub fn take_look(
        &self,
        from: From,
        assets: Option<&Path>,
        links: &Links,
    ) -> Result<(), Refused> {
        let look = match from {
            From::Own => own(links),
            From::Client => {
                let media = self.media(assets).ok_or(
                    "there is no Media.pk2 among the release's files or in the [assets] folder",
                )?;
                match media {
                    Media::File(path) => {
                        let file = std::fs::File::open(path).map_err(text)?;
                        from_client(file, own_pictures(), links)?
                    }
                    Media::Pieces(file) => {
                        from_client(self.store.open(&file), own_pictures(), links)?
                    }
                }
            }
        };
        self.keep(&look)?;
        self.set_design(look.design)
    }

    /// Takes the launcher's program for a system, which launchers are built
    /// from.
    pub fn set_program(&self, system: &str, data: &[u8]) -> Result<(), Refused> {
        if !SYSTEMS.contains(&system) {
            return Err(format!("there is no system {system:?}"));
        }
        if !is_launcher(system, data) {
            return Err(format!("this is not OpenLauncher's program for {system}"));
        }
        let dir = self.dir.join("programs");
        std::fs::create_dir_all(&dir).map_err(text)?;
        write_whole(&dir.join(system), data, false)
    }

    /// Builds the launchers of all systems there are programs for, and puts
    /// them into the next release, so that launchers keep themselves up to
    /// date. The systems.
    pub fn build(self: &Arc<Self>) -> Result<Vec<String>, Refused> {
        let name = lock(&self.work).name.clone();
        if name.is_empty() {
            return Err("the server has no name yet".into());
        }
        let launcher = self.launcher()?;
        if launcher.addresses.is_empty() {
            return Err("say first where launchers find the releases".into());
        }
        let key = self.key_view()?.public;
        if key.is_none() && !self.allow_unsigned {
            return Err("there is no signing key yet".into());
        }
        let design = lock(&self.work).design.clone();
        let mut assets = BTreeMap::new();
        for file in design
            .iter()
            .flat_map(|d| d.pictures.values().chain(d.fonts.values()))
        {
            assets.insert(file.hash, self.asset(&file.hash.to_string())?);
        }
        let bundle = Bundle {
            config: Config {
                name,
                addresses: launcher.addresses,
                allow_unsigned: key.is_none(),
                keys: key.into_iter().collect(),
                authorities: launcher.authorities,
                certificate: launcher.certificate,
                key: launcher.key,
                parallel: 0,
                ..Config::default()
            },
            design,
            assets,
            icon: self.own_icon(),
        };
        let dir = self.dir.join("launchers");
        std::fs::create_dir_all(&dir).map_err(text)?;
        let mut built = Vec::new();
        for system in SYSTEMS {
            let mut program = Vec::new();
            match std::fs::File::open(self.dir.join("programs").join(system)) {
                Ok(mut f) => f.read_to_end(&mut program).map_err(text)?,
                Err(_) => continue,
            };
            let path = dir.join(system);
            let name = self.launcher_name(system);
            let files = if system == MAC {
                let app = name.trim_end_matches(".app");
                let files = bundle.app(&program, app).map_err(text)?;
                let named = |(path, data)| (format!("{name}/{path}"), data);
                files.into_iter().map(named).collect()
            } else {
                vec![(name, bundle.attach(&program).map_err(text)?)]
            };
            match files.as_slice() {
                [(_, one)] => write_whole(&path, one, false)?,
                all => write_whole(&path, &zipped(all).map_err(text)?, false)?,
            }
            self.take_launcher(system, &files)?;
            built.push(system.to_owned());
        }
        if built.is_empty() {
            return Err("add the launcher's program for at least one system first".into());
        }
        Ok(built)
    }

    /// Puts a built launcher into the next release, in place of one with
    /// another name.
    fn take_launcher(&self, system: &str, files: &[(String, Vec<u8>)]) -> Result<(), Refused> {
        let temporary = self.dir.join("uploads").join(format!("launcher-{system}"));
        for (path, data) in files {
            std::fs::write(&temporary, data).map_err(text)?;
            let result = self.take(system, path, Kind::Launcher, &temporary);
            let _ = std::fs::remove_file(&temporary);
            result?;
        }
        self.change(|w| {
            if let Some(g) = w.groups.get_mut(system) {
                let built = |p: &String| files.iter().any(|(path, _)| path == p);
                g.files.retain(|p, f| f.kind != Kind::Launcher || built(p));
                for (p, f) in g.files.iter_mut().filter(|(p, _)| built(p)) {
                    (f.kind, f.exec) = (Kind::Launcher, is_the_program(p));
                }
            }
            Ok(())
        })
    }

    /// A launcher that was built, with its name for players.
    pub fn built(&self, system: &str) -> Result<(String, Vec<u8>), Refused> {
        if !SYSTEMS.contains(&system) {
            return Err(format!("there is no system {system:?}"));
        }
        let data = std::fs::read(self.dir.join("launchers").join(system))
            .map_err(|_| "it is not built yet")?;
        Ok((download_name(self.launcher_name(system)), data))
    }

    /// Puts the look into the store for a release. What to name there.
    pub(super) fn pack_design(&self, design: &Design) -> Result<Named, Refused> {
        for file in design.pictures.values().chain(design.fonts.values()) {
            self.store
                .add(&self.asset(&file.hash.to_string())?)
                .map_err(text)?;
        }
        self.store
            .add(&serde_json::to_vec(design).map_err(text)?)
            .map_err(text)
    }

    /// Deletes pictures and fonts that no look uses and that are a day old.
    pub(super) fn tidy_assets(&self) -> Result<(), Refused> {
        let mut used = std::collections::HashSet::new();
        {
            let work = lock(&self.work);
            let designs = [
                work.design.as_ref(),
                work.published.as_ref().and_then(|p| p.design.as_ref()),
            ];
            for d in designs.into_iter().flatten() {
                used.extend(
                    d.pictures
                        .values()
                        .chain(d.fonts.values())
                        .map(|f| f.hash.to_string()),
                );
            }
        }
        let Ok(files) = std::fs::read_dir(self.assets()) else {
            return Ok(());
        };
        for file in files.flatten() {
            let old = about(&file.path(), String::new())
                .and_then(|p| p.at)
                .is_some_and(|at| at + 86_400 < now());
            if old && !used.contains(&*file.file_name().to_string_lossy()) {
                std::fs::remove_file(file.path()).map_err(text)?;
            }
        }
        Ok(())
    }
}

/// Where a client's archive is.
enum Media {
    Pieces(Box<openlauncher_format::File>),
    File(PathBuf),
}
