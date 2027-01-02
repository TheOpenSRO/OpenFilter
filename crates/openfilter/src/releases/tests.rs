use super::*;
use openlauncher_engine::install::{Install, Progress, Settings};
use openlauncher_engine::source::Folder;

/// Made for OpenLauncher's tests; signs nothing else.
const SECRET: &str = include_str!("../../testdata/launcher-test-key.asc");
const WORD: &str = "only for tests";
const LINUX: &str = "linux-x86_64";

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn dir(name: &str) -> Dir {
    let d = std::env::temp_dir().join(format!("openfilter-releases-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    Dir(d)
}

fn section(d: &Dir, more: &str) -> ReleasesSection {
    toml::from_str(&format!(
        "dir = {:?}\ngrace_minutes = 0\n{more}",
        d.0.join("releases")
    ))
    .unwrap()
}

fn open(d: &Dir, more: &str) -> Arc<Releases> {
    Arc::new(Releases::open(&section(d, more)).unwrap())
}

fn upload(r: &Arc<Releases>, group: &str, path: &str, data: &[u8]) {
    let id = r.begin(group, path, data.len() as u64, None).unwrap();
    let half = data.len() / 2;
    r.part(&id, 0, &data[..half]).unwrap();
    // The same part again, as after an answer that got lost.
    assert_eq!(r.part(&id, 0, &data[..half]).unwrap(), half as u64);
    r.part(&id, half as u64, &data[half..]).unwrap();
    let work = r.finish(&id).unwrap();
    assert!(r.finish(&id).is_err() && !r.ended(&id).unwrap());
    assert!(r
        .publish(None, None)
        .unwrap_err()
        .contains("still coming in"));
    work();
    assert!(r.ended(&id).unwrap() && r.ended(&id).is_err());
}

fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut x = seed | 1;
    std::iter::repeat_with(|| {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        x as u8
    })
    .take(len)
    .collect()
}

/// A player's launcher. How much it downloaded.
fn play(d: &Dir, r: &Releases) -> u64 {
    let settings = Settings {
        keys: r.key_view().unwrap().public.into_iter().collect(),
        allow_unsigned: false,
        system: LINUX.into(),
        parallel: 2,
        patience: std::time::Duration::ZERO,
    };
    let source = Folder(d.0.join("releases/host"));
    let mut install = Install::open(d.0.join("game")).unwrap();
    let offer = install.ask(&source, &settings).unwrap();
    install
        .update(&source, &offer, &settings, false, &Progress::default())
        .unwrap()
        .downloaded
}

#[test]
fn a_release_reaches_a_player_and_the_next_one_brings_only_what_changed() {
    let d = dir("whole");
    let r = open(&d, "");
    let (archive, first, second) = (noise(1, 3_000_000), noise(3, 200_000), noise(5, 200_000));
    upload(&r, SHARED, "pk2/Data.pk2", &archive);
    upload(&r, LINUX, "Game.x86_64", &first);
    upload(&r, LINUX, "setting/own.txt", b"a: 1");
    assert_eq!(
        r.publish(None, None).unwrap_err(),
        "the server has no name yet"
    );
    r.settings(Some("Jade Road"), None).unwrap();
    assert_eq!(
        r.publish(None, None).unwrap_err(),
        "there is no signing key yet"
    );
    assert!(r.set_key(SECRET, "wrong", true).is_err());
    r.set_key(SECRET, WORD, false).unwrap();
    assert_eq!(
        r.publish(None, None).unwrap_err(),
        "the key's passphrase is needed"
    );
    assert_eq!(r.publish(None, Some(WORD)).unwrap(), "1.0.0");
    assert!(play(&d, &r) > 3_000_000);
    let game = |p: &str| std::fs::read(d.0.join("game").join(p)).unwrap();
    assert_eq!(
        (
            game("pk2/Data.pk2"),
            game("Game.x86_64"),
            game("setting/own.txt")
        ),
        (archive.clone(), first, b"a: 1".to_vec())
    );
    assert!(!r.view().changed);

    // Only the program is handed in again, after a restart of the filter.
    drop(r);
    let r = open(&d, "");
    upload(&r, LINUX, "Game.x86_64", &second);
    let view = r.view();
    assert!(
        view.changed && view.next_version == "1.0.1" && view.download[LINUX] == 200_000,
        "{view:?}"
    );
    assert!(r
        .publish(Some("1.0.0"), Some(WORD))
        .unwrap_err()
        .contains("higher"));
    assert_eq!(r.publish(None, Some(WORD)).unwrap(), "1.0.1");
    let got = play(&d, &r);
    assert!(got < 300_000, "{got}");
    assert_eq!(
        (game("pk2/Data.pk2"), game("Game.x86_64")),
        (archive, second)
    );

    // Nothing of the first release is left but what both share.
    let objects = std::fs::read_dir(d.0.join("releases/host/v1/objects")).unwrap();
    let stored: u64 = objects
        .flat_map(|s| std::fs::read_dir(s.unwrap().path()).unwrap())
        .map(|f| f.unwrap().metadata().unwrap().len())
        .sum();
    assert!(stored < 3_300_000, "{stored}");
    assert_eq!(
        std::fs::read_dir(d.0.join("releases/uploads"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn what_is_prepared_can_be_changed_and_taken_back() {
    let d = dir("prepare");
    let r = open(&d, "");
    r.settings(Some("A"), None).unwrap();
    r.set_key(SECRET, WORD, true).unwrap();
    upload(&r, LINUX, "Game.x86_64", b"one");
    upload(&r, LINUX, "data/a.bin", b"aa");
    upload(&r, LINUX, "data/b.bin", b"bb");
    r.publish(Some("2.5.9"), None).unwrap();
    assert_eq!(r.remove(LINUX, "data").unwrap(), 2);
    assert!(r.remove(LINUX, "data").is_err());
    let linux = |r: &Releases| {
        r.view()
            .groups
            .into_iter()
            .find(|g| g.group == LINUX)
            .unwrap()
    };
    assert_eq!(linux(&r).removed, ["data/a.bin", "data/b.bin"]);
    r.undo().unwrap();
    assert!(!r.view().changed && linux(&r).files.len() == 3);
    r.set_kind(LINUX, "data/a.bin", Kind::Once).unwrap();
    upload(&r, LINUX, "data/a.bin", b"new");
    assert_eq!(
        linux(&r).files[1].kind,
        Kind::Once,
        "a new version is treated as the old one"
    );
    r.remove(LINUX, "Game.x86_64").unwrap();
    assert!(r
        .publish(None, None)
        .unwrap_err()
        .contains("choose the program"));
    assert!(r.set_start(LINUX, "nothing").is_err());
    r.set_start(LINUX, "data/b.bin").unwrap();
    r.settings(None, Some(false)).unwrap();
    assert_eq!(r.publish(None, None).unwrap_err(), "give the version");
    assert_eq!(r.publish(Some("2.6.0"), None).unwrap(), "2.6.0");
}

/// Building the launcher adds it for macOS too; a server without a game for
/// macOS has nothing to choose there and still has to get its release out.
#[test]
fn a_system_with_only_the_launcher_holds_nothing_back() {
    const MAC: &str = "macos-universal";
    let d = dir("only-launcher");
    let r = open(&d, "");
    r.settings(Some("Test"), None).unwrap();
    r.set_key(SECRET, WORD, true).unwrap();
    let path = "My Launcher.app/Contents/Info.plist";
    upload(&r, MAC, path, b"launcher");
    r.set_kind(MAC, path, Kind::Launcher).unwrap();
    assert!(r.publish(None, None).unwrap_err().contains("no system"));
    upload(&r, LINUX, "TrueSRO.x86_64", b"game");
    r.publish(None, None).unwrap();
    assert!(play(&d, &r) > 0);
    // A game for macOS that came later needs its program as ever.
    upload(&r, MAC, "pack.pk3", b"pack");
    assert!(r
        .publish(None, None)
        .unwrap_err()
        .contains("choose the program"));
}

#[test]
fn a_folder_on_this_machine_is_taken_in() {
    let d = dir("incoming");
    let r = open(&d, "");
    let put = |path: &str, data: &[u8]| {
        let p = d.0.join("releases/incoming").join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, data).unwrap();
    };
    put("all/pk2/Map.pk2", b"map");
    put("windows-x86_64/Game.exe", b"exe");
    put("elsewhere/x", b"left alone");
    let (count, work) = r.take_incoming().unwrap();
    assert!(count == 2 && r.take_incoming().is_err() && r.view().task.is_some());
    work();
    let view = r.view();
    assert_eq!(
        (
            view.groups[0].files[0].path.as_str(),
            view.groups[1].start.as_str()
        ),
        ("pk2/Map.pk2", "Game.exe")
    );
    assert!(view.task.is_none() && !d.0.join("releases/incoming/all/pk2/Map.pk2").exists());
    put("all/con.txt", b"a name Windows keeps for itself");
    r.take_incoming().unwrap().1();
    let view = r.view();
    assert!(view.task.is_none() && view.incoming_error.unwrap().contains("con.txt"));
}

#[test]
fn nothing_strange_gets_in() {
    let d = dir("strange");
    let r = open(&d, "");
    for path in [
        "../x",
        "/x",
        "a/../../x",
        "a\\b",
        "",
        "a//b",
        ".openlauncher/state",
    ] {
        assert!(r.begin(SHARED, path, 1, None).is_err(), "{path}");
    }
    assert!(r.begin("plan9", "x", 1, None).is_err());
    upload(&r, SHARED, "pk2/Data.pk2", b"data");
    assert!(r
        .begin(SHARED, "PK2/data.pk2", 1, None)
        .unwrap_err()
        .contains("tell them apart"));
    let id = r.begin(SHARED, "x", 4, None).unwrap();
    assert!(r.part(&id, 1, b"a").is_err() && r.part(&id, 0, b"abcde").is_err());
    assert!(r.part(&id, u64::MAX, b"abc").is_err());
    r.part(&id, 0, b"ab").unwrap();
    assert!(r.finish(&id).err().unwrap().contains("2 of 4"));
    r.cancel(&id);
    assert!(r.part(&id, 2, b"cd").is_err());
    assert_eq!(
        std::fs::read_dir(d.0.join("releases/uploads"))
            .unwrap()
            .count(),
        0
    );
}

#[test]
fn the_private_key_stays_here() {
    let d = dir("key");
    let r = open(&d, "");
    assert!(r.key_view().unwrap().fingerprint.is_none());
    r.set_key(SECRET, WORD, true).unwrap();
    let shown = serde_json::to_string(&r.key_view().unwrap()).unwrap();
    assert!(!shown.contains("PRIVATE") && !shown.contains(WORD) && shown.contains("PUBLIC"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(d.0.join("releases/key.json"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    assert!(!d.0.join("releases/host/key.json").exists());
    r.forget_key().unwrap();
    assert!(r.key_view().unwrap().fingerprint.is_none());
}

#[test]
fn notices_go_out_without_a_release() {
    let d = dir("notices");
    let r = open(&d, "allow_unsigned = true");
    let item = |t: &str| NewsItem {
        title: t.into(),
        date: "2026-12-31".into(),
        text: "<b>Hello</b>".into(),
    };
    r.set_notices(vec![item("New"), item("Old")], None).unwrap();
    let settings = Settings {
        keys: vec![],
        allow_unsigned: true,
        system: LINUX.into(),
        parallel: 1,
        patience: std::time::Duration::ZERO,
    };
    let news =
        openlauncher_engine::install::news(&Folder(d.0.join("releases/host")), &settings).unwrap();
    assert_eq!(news.items, r.notices().0);
    assert!(r.set_notices(vec![item("x"); 101], None).is_err());
    assert_eq!(r.notices().0.len(), 2);
}

fn program(system: &str) -> Vec<u8> {
    let start: &[u8] = if system == LINUX { b"\x7fELF" } else { b"MZ" };
    [
        start,
        &noise(9, 10_000),
        openlauncher_engine::bundle::MARK,
        b"rest",
    ]
    .concat()
}

/// A small program for macOS, without a signature.
fn tiny() -> Vec<u8> {
    let segment = |name: &[u8], from: u64, size: u64, sections: u32| {
        let mut s = [0; 72];
        s[..4].copy_from_slice(&0x19_u32.to_le_bytes());
        s[4..8].copy_from_slice(&(72 + 80 * sections).to_le_bytes());
        s[8..8 + name.len()].copy_from_slice(name);
        s[40..48].copy_from_slice(&from.to_le_bytes());
        s[48..56].copy_from_slice(&size.to_le_bytes());
        s[64..68].copy_from_slice(&sections.to_le_bytes());
        s.to_vec()
    };
    let mut section = [0; 80];
    section[48..52].copy_from_slice(&4096_u32.to_le_bytes());
    let commands = [
        segment(b"__TEXT", 0, 0x4000, 1),
        section.to_vec(),
        segment(b"__LINKEDIT", 0x4000, 101, 0),
    ]
    .concat();
    let mut out = [
        0xfeed_facf_u32,
        0x0100_000c,
        0,
        2,
        2,
        commands.len() as u32,
        0,
        0,
    ]
    .map(u32::to_le_bytes)
    .concat();
    out.extend(commands);
    out.resize(4096, 0);
    out.resize(0x4000 + 101, 7);
    out
}

#[test]
fn a_launcher_for_macos_is_a_signed_folder() {
    let d = dir("mac");
    let mac = "macos-universal";
    let r = open(&d, "");
    r.settings(Some("Jade & Road"), None).unwrap();
    r.set_key(SECRET, WORD, true).unwrap();
    r.set_launcher(Some(vec!["https://patch.example.org".into()]), None, None)
        .unwrap();
    let mut program = tiny();
    program[5000..5016].copy_from_slice(openlauncher_engine::bundle::MARK);
    r.set_program(mac, &program).unwrap();
    assert_eq!(r.build().unwrap(), [mac]);
    let group = || {
        let view = r.view();
        view.groups.into_iter().find(|g| g.group == mac).unwrap()
    };
    let paths: Vec<_> = group().files.into_iter().map(|f| f.path).collect();
    let app = "Jade  Road Launcher.app/Contents/";
    let named = |p| format!("{app}{p}");
    assert_eq!(
        paths,
        [
            "Info.plist",
            "MacOS/launcher",
            "Resources/icon.icns",
            "_CodeSignature/CodeResources"
        ]
        .map(named)
    );
    // The game is still to come, and only the program is one.
    assert_eq!(group().start, "");
    let files = lock(&r.work).groups[mac].files.clone();
    assert!(files.values().all(|f| f.kind == Kind::Launcher));
    let programs: Vec<_> = files.values().filter(|f| f.exec).map(|f| &f.path).collect();
    assert_eq!(programs, [&named("MacOS/launcher")]);

    let (name, data) = r.built(mac).unwrap();
    assert_eq!(name, "Jade  Road Launcher.zip");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(data)).unwrap();
    assert_eq!(zip.len(), 4);
    let path = d.0.join("launcher");
    let mut inside = zip.by_name(&named("MacOS/launcher")).unwrap();
    assert_eq!(inside.unix_mode().unwrap() & 0o777, 0o755);
    std::io::copy(&mut inside, &mut std::fs::File::create(&path).unwrap()).unwrap();
    let bundle = openlauncher_engine::bundle::Bundle::read(&path).unwrap();
    assert_eq!(bundle.unwrap().config.name, "Jade & Road");

    // Under a new name the old one goes as a whole.
    r.settings(Some("Jade"), None).unwrap();
    r.build().unwrap();
    assert!(group().files.len() == 4);
    assert!(group()
        .files
        .iter()
        .all(|f| f.path.starts_with("Jade Launcher.app/")));
}

#[test]
fn programs_come_from_a_signed_list_only() {
    use std::io::{BufRead, BufReader, Write};
    let d = dir("programs");
    let files: Arc<std::sync::Mutex<HashMap<String, Vec<u8>>>> = Arc::default();
    let web = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", web.local_addr().unwrap());
    let served = files.clone();
    std::thread::spawn(move || {
        for stream in web.incoming() {
            let mut stream = stream.unwrap();
            let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
            let first = lines.next().unwrap().unwrap();
            while !lines.next().unwrap().unwrap().is_empty() {}
            let path = first.split(' ').nth(1).unwrap().trim_start_matches('/');
            let (code, body) = match lock(&served).get(path) {
                Some(b) => ("200 OK", b.clone()),
                None => ("404 Not Found", Vec::new()),
            };
            let len = body.len();
            let head =
                format!("HTTP/1.1 {code}\r\nContent-Length: {len}\r\nConnection: close\r\n\r\n");
            let _ = stream
                .write_all(head.as_bytes())
                .and_then(|()| stream.write_all(&body));
        }
    });
    let (public, _) = openlauncher_engine::trust::public_key(SECRET).unwrap();
    std::fs::create_dir_all(&d.0).unwrap();
    std::fs::write(d.0.join("keys.asc"), public).unwrap();
    let keys = d.0.join("keys.asc");
    let more = format!("programs_url = \"{url}/\"\nprograms_keys = {keys:?}");
    let r = open(&d, &more);
    let release = |version: &str, program: &[u8]| {
        let name = "openlauncher-linux-x86_64";
        let list = format!("# release: v{version}\n{}  {name}\n", Hash::of(program));
        let signature = openlauncher_engine::trust::sign(list.as_bytes(), SECRET, WORD).unwrap();
        let all = [
            (name, program.to_vec()),
            ("SHA3-384SUMS", list.into_bytes()),
            ("SHA3-384SUMS.asc", signature.into_bytes()),
        ];
        *lock(&files) = all.map(|(n, d)| (n.to_owned(), d)).into();
    };
    assert!(r.fetch_programs().unwrap_err().contains("404"));
    release("1.2.0", &program(LINUX));
    assert_eq!(r.fetch_programs().unwrap(), "1.2.0");
    let view = r.design(None).unwrap();
    assert_eq!(view.programs_version.as_deref(), Some("1.2.0"));
    assert_eq!(view.programs.len(), 1);

    // Another program, another list, an older release, somebody else's signature.
    let other = [&program(LINUX)[..], b"!"].concat();
    lock(&files).insert("openlauncher-linux-x86_64".into(), other.clone());
    assert!(r.fetch_programs().unwrap_err().contains("signed list"));
    release("1.3.0", &other);
    let list = lock(&files)["SHA3-384SUMS"].clone();
    lock(&files).insert("SHA3-384SUMS".into(), [&list[..], b"\n"].concat());
    assert!(r.fetch_programs().is_err());
    release("1.1.0", &other);
    assert!(r.fetch_programs().unwrap_err().contains("1.2.0 is here"));
    release("1.3.0", &other);
    assert!(open(&d, &format!("programs_url = \"{url}\""))
        .fetch_programs()
        .is_err());
    assert_eq!(
        r.design(None).unwrap().programs_version.as_deref(),
        Some("1.2.0")
    );
    assert_eq!(r.fetch_programs().unwrap(), "1.3.0");
    // One added by hand is no longer a release's.
    r.add_program(LINUX, &program(LINUX)).unwrap();
    assert_eq!(r.design(None).unwrap().programs_version, None);
}

#[test]
fn a_look_goes_out_and_into_the_launchers_built_here() {
    let d = dir("design");
    let r = open(&d, "");
    r.settings(Some("Jade: Road"), None).unwrap();
    r.set_key(SECRET, WORD, true).unwrap();
    upload(&r, LINUX, "Game.x86_64", b"one");
    r.publish(None, None).unwrap();
    // Before anything is changed it is the launcher's own look.
    let view = r.design(None).unwrap();
    assert!(view.published && !view.client && view.programs.is_empty());
    for f in view.design.pictures.values() {
        assert_eq!(r.asset(&f.hash.to_string()).unwrap().len() as u64, f.size);
    }
    let mut design = view.design;
    design.size[0] = 800.0;
    let mut foreign = design.clone();
    foreign.pictures.insert(
        "none".into(),
        openlauncher_format::Named {
            hash: Hash::of(b"x"),
            size: 1,
        },
    );
    assert!(r
        .set_design(foreign)
        .unwrap_err()
        .contains("none is not here"));
    r.set_design(design.clone()).unwrap();
    assert!(r.view().design_changed && !r.design(None).unwrap().published);
    assert!(r.add_asset(b"no picture").is_err());

    assert!(r.build().unwrap_err().contains("where launchers find"));
    assert!(r
        .set_launcher(Some(vec!["ftp://x".into()]), None, None)
        .is_err());
    assert!(r
        .set_launcher(None, Some("no certificate".into()), None)
        .is_err());
    r.set_launcher(Some(vec!["https://patch.example.org/".into()]), None, None)
        .unwrap();
    assert!(r.build().unwrap_err().contains("program for at least one"));
    assert!(r.set_program(LINUX, b"\x7fELF but not a launcher").is_err());
    assert!(r.set_program(LINUX, &program("windows-x86_64")).is_err());
    r.set_program(LINUX, &program(LINUX)).unwrap();
    assert_eq!(r.build().unwrap(), [LINUX]);
    let (name, data) = r.built(LINUX).unwrap();
    assert_eq!(name, "Jade Road Launcher");
    assert!(data.starts_with(&program(LINUX)));
    let path = d.0.join("launcher");
    std::fs::write(&path, data).unwrap();
    let bundle = openlauncher_engine::bundle::Bundle::read(&path)
        .unwrap()
        .unwrap();
    assert_eq!(
        (bundle.config.name.as_str(), &bundle.config.addresses[..]),
        ("Jade: Road", &["https://patch.example.org".to_owned()][..])
    );
    assert_eq!(bundle.config.keys, [r.key_view().unwrap().public.unwrap()]);
    assert_eq!(bundle.design.as_ref(), Some(&design));
    assert_eq!(
        bundle.assets.len(),
        design
            .pictures
            .values()
            .map(|n| n.hash)
            .collect::<HashSet<_>>()
            .len()
    );

    // An icon of the operator's own goes with it, until the usual one is back.
    assert_eq!((bundle.icon, r.design(None).unwrap().icon), (None, None));
    let own = openlauncher_import::own_pictures();
    let jpeg = own
        .look(
            &openlauncher_format::classic::Places::usual(),
            &openlauncher_format::classic::Links::default(),
        )
        .assets
        .into_values()
        .find(|d| d.starts_with(b"\xff\xd8"))
        .unwrap();
    assert!(r.set_icon(b"no picture").is_err());
    r.set_icon(&jpeg).unwrap();
    assert!(r.icon().starts_with(b"\x89PNG"));
    assert_eq!(r.design(None).unwrap().icon, Some(Hash::of(&r.icon())));
    r.build().unwrap();
    std::fs::write(&path, r.built(LINUX).unwrap().1).unwrap();
    let bundle = openlauncher_engine::bundle::Bundle::read(&path).unwrap();
    assert_eq!(bundle.unwrap().icon, Some(r.icon()));
    r.set_icon(b"").unwrap();
    r.set_icon(b"").unwrap();
    assert_eq!(r.icon(), openlauncher_engine::icon::OWN);

    // It is in the release, as the launcher, and under a new name only once.
    r.settings(Some("Jade"), None).unwrap();
    r.build().unwrap();
    let linux = r
        .view()
        .groups
        .into_iter()
        .find(|g| g.group == LINUX)
        .unwrap();
    let launchers: Vec<_> = linux
        .files
        .iter()
        .filter(|f| f.kind == Kind::Launcher)
        .map(|f| f.path.as_str())
        .collect();
    assert_eq!(
        (launchers, linux.start.as_str()),
        (vec!["Jade Launcher"], "Game.x86_64")
    );
    r.publish(None, None).unwrap();
    assert!(!r.view().design_changed && r.design(None).unwrap().published);
    play(&d, &r);
    assert!(d.0.join("game/Jade Launcher").is_file());
    let release = r.store.current().unwrap().unwrap();
    let source = Folder(d.0.join("releases/host"));
    let sent = openlauncher_engine::source::object(&source, &release.design.unwrap())
        .unwrap()
        .0;
    assert_eq!(Design::parse(&sent).unwrap(), design);
    for f in design.pictures.values() {
        openlauncher_engine::source::object(&source, f).unwrap();
    }
}

#[test]
fn the_start_window_is_written_into_the_release() {
    let d = dir("start");
    let r = open(&d, "");
    upload(&r, LINUX, "Game.x86_64", b"one");
    upload(&r, LINUX, "setting/config.yaml", b"servers:\n  A: a\n");
    let own = r.design(None).unwrap().design;
    let picture = *own.pictures.values().next().unwrap();
    let window = |n: usize| start_window::StartWindow {
        size: [500, 200],
        seconds: 3,
        pictures: vec![picture; n],
    };
    assert!(r.set_start_window(window(21)).is_err());
    r.set_start_window(window(3)).unwrap();
    r.set_start_window(window(1)).unwrap();
    assert_eq!(r.start_window(), window(1));
    let all: Vec<_> = r.view().groups.into_iter().flat_map(|g| g.files).collect();
    let paths: Vec<_> = all.iter().map(|f| f.path.as_str()).collect();
    assert!(
        paths.len() == 3 && paths[0].starts_with("setting/start_window/01."),
        "{paths:?}"
    );
    assert!(all.iter().all(|f| f.kind == Kind::Managed));
    let file = lock(&r.work).groups[LINUX].files["setting/config.yaml"].clone();
    let text = std::io::read_to_string(r.store.open(&file)).unwrap();
    assert_eq!(
        text,
        "servers:\n  A: a\n\nstartWindow:\n  width: 500\n  height: 200\n  seconds: 3\n"
    );
}

/// The game's folder as it is downloaded, with what a server adds to it.
#[test]
fn the_games_own_folder_can_be_handed_in() {
    let d = dir("folder");
    let r = open(&d, "");
    let windows = SYSTEMS[0];
    upload(&r, windows, "TrueSRO Launcher.exe", b"launcher");
    upload(&r, windows, "TrueSRO.exe", b"game");
    upload(&r, LINUX, "TrueSRO Launcher", b"launcher");
    upload(&r, LINUX, "TrueSRO.x86_64", b"game");
    let mac = "macos-universal";
    let inside = "Launcher/TrueSRO Launcher.app/Contents/MacOS/launcher";
    upload(&r, mac, inside, b"launcher");
    upload(&r, mac, "TrueSRO.app/Contents/MacOS/TrueSRO", b"game");
    upload(&r, SHARED, "plugins/hello.wasm", b"plugin");
    upload(&r, SHARED, "setting/bot/profile.toml", b"[loot]\n");
    upload(&r, SHARED, "setting/video.txt", b"1");
    let groups = r.view().groups;
    for g in groups.iter().filter(|g| g.group != SHARED) {
        let launchers = g.files.iter().filter(|f| f.path.contains("Launcher"));
        assert!(
            launchers.clone().count() == 1 && launchers.clone().all(|f| f.kind == Kind::Launcher)
        );
        assert!(
            g.start.contains("TrueSRO") && !g.start.contains("Launcher"),
            "{}",
            g.start
        );
    }
    let kind = |path: &str| {
        let mut all = groups.iter().flat_map(|g| &g.files);
        all.find(|f| f.path == path).unwrap().kind
    };
    // The server's bot profile and plugins are kept as the server has them.
    assert_eq!(kind("plugins/hello.wasm"), Kind::Managed);
    assert_eq!(kind("setting/bot/profile.toml"), Kind::Managed);
    assert_eq!(kind("setting/video.txt"), Kind::Once);
}

/// A launcher is known by what it is, and a system has one.
#[test]
fn a_launcher_can_be_handed_in() {
    let d = dir("handed");
    let r = open(&d, "");
    let windows = SYSTEMS[0];
    let program = [b"MZ....".as_slice(), openlauncher_engine::bundle::MARK].concat();
    let file = |path: &str| {
        let all = r.view().groups.into_iter().flat_map(|g| g.files);
        all.filter(|f| f.path == path).map(|f| f.kind).next()
    };
    upload(&r, windows, "Game.exe", b"MZ game");
    upload(&r, windows, "Play.exe", &program);
    assert_eq!(file("Play.exe"), Some(Kind::Launcher));
    assert_eq!(file("Game.exe"), Some(Kind::Managed));
    // A newer one takes its place; one with another name is refused, and that is said.
    upload(
        &r,
        windows,
        "Play.exe",
        &[program.as_slice(), b"new"].concat(),
    );
    let from = d.0.join("plain");
    std::fs::write(&from, &program).unwrap();
    let give = |group: &str, path: &str| r.take(group, path, Kind::Managed, &from);
    let why = give(windows, "TrueSRO Launcher.exe").unwrap_err();
    assert!(why.contains("Play.exe"), "{why}");
    assert!(give(SHARED, "TrueSRO Launcher.exe").is_err());
    assert_eq!(file("TrueSRO Launcher.exe"), None);
    // An app counts as one, whatever it is called and whichever file comes first.
    let mac = [
        b"\xca\xfe\xba\xbe".as_slice(),
        openlauncher_engine::bundle::MARK,
    ]
    .concat();
    upload(
        &r,
        "macos-universal",
        "My.app/Contents/Info.plist",
        b"plist",
    );
    upload(
        &r,
        "macos-universal",
        "My.app/Contents/MacOS/launcher",
        &mac,
    );
    upload(
        &r,
        "macos-universal",
        "My.app/Contents/Resources/icon.icns",
        b"icon",
    );
    for name in ["Info.plist", "MacOS/launcher", "Resources/icon.icns"] {
        let path = format!("My.app/Contents/{name}");
        assert_eq!(file(&path), Some(Kind::Launcher), "{path}");
    }
}

/// A design from before gets one bar, once.
#[test]
fn the_usual_two_bars_become_one() {
    let d = dir("bars");
    let bars = |r: &Arc<Releases>| {
        let design = lock(&r.work).design.clone().unwrap();
        let is_bar = |e: &&openlauncher_format::design::Element| {
            matches!(e.what, openlauncher_format::design::What::Progress { .. })
        };
        design.elements.iter().filter(is_bar).count()
    };
    let old: Design = serde_json::from_value(serde_json::json!({
        "format": 1, "size": [758.0, 473.0], "pictures": {}, "fonts": {}, "elements": [
            {"id": "progress all", "at": [7.0, 439.0, 742.0, 9.0], "when": "working", "type": "progress", "of": "all"},
            {"id": "progress step", "at": [7.0, 457.0, 742.0, 9.0], "when": "working", "type": "progress", "of": "step"},
        ]
    }))
    .unwrap();
    let r = open(&d, "");
    r.change(|w| {
        (w.design, w.one_bar) = (Some(old.clone()), false);
        Ok(())
    })
    .unwrap();
    drop(r);
    let r = open(&d, "");
    assert_eq!(bars(&r), 1);
    r.change(|w| {
        w.design = Some(old);
        Ok(())
    })
    .unwrap();
    drop(r);
    assert_eq!(bars(&open(&d, "")), 2, "an operator's own choice stays");
}
