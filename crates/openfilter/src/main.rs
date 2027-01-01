//! `openfilter`: the filter as a program.
//!
//! It stands between players and an TrueSRO game server, lets in who the
//! operator's rules let in, forwards what the rules allow, and offers a REST
//! API and a web panel to watch and steer it. The server runs without it;
//! see `docs/TRUESRO_INTEGRATION.md`.

mod alerts;
mod api;
mod assets;
mod automations;
mod chatgames;
mod config;
mod control;
mod edit;
mod eventlog;
mod gamelog;
mod ingame;
mod packs;
mod rankings;
mod releases;
mod rewards;
mod schedule;
mod serverenv;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use openfilter_proxy::{serve, Hub};
use tokio::net::TcpListener;
use tokio::sync::watch;
use tokio::task::JoinSet;

use crate::config::Config;

const USAGE: &str = "\
openfilter: the filter for TrueSRO game servers

USAGE:
  openfilter run        [-c FILE]            run the filter
  openfilter check      [-c FILE]            check the configuration and say what it means
  openfilter server-env [-c FILE] [-o FILE]  write the [server] table as an environment file
  openfilter token      [NAME]               make an API token and the lines to configure it
  openfilter version

FILE defaults to openfilter.toml in the current folder.
";

/// How often bans are swept and written.
const HOUSEKEEPING: Duration = Duration::from_secs(5);
/// How long open HTTP requests are waited for when stopping.
const STOP_GRACE: Duration = Duration::from_secs(10);

struct Args {
    config: PathBuf,
    output: Option<PathBuf>,
    rest: Vec<String>,
}

fn parse_args(args: &[String]) -> Result<Args, String> {
    let mut parsed = Args {
        config: PathBuf::from("openfilter.toml"),
        output: None,
        rest: Vec::new(),
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-c" | "--config" => {
                parsed.config = PathBuf::from(it.next().ok_or("-c needs a file")?);
            }
            "-o" | "--output" => {
                parsed.output = Some(PathBuf::from(it.next().ok_or("-o needs a file")?));
            }
            flag if flag.starts_with('-') => return Err(format!("unknown option {flag}")),
            other => parsed.rest.push(other.to_string()),
        }
    }
    Ok(parsed)
}

fn main() -> ExitCode {
    let all: Vec<String> = std::env::args().skip(1).collect();
    let Some(command) = all.first().map(String::as_str) else {
        eprint!("{USAGE}");
        return ExitCode::from(2);
    };
    let args = match parse_args(&all[1..]) {
        Ok(args) => args,
        Err(e) => {
            eprintln!("openfilter: {e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let result = match command {
        "run" => run(&args.config),
        "check" => check(&args.config),
        "server-env" => server_env(&args.config, args.output.as_deref()),
        "token" => token(args.rest.first().map(String::as_str)),
        "version" | "--version" | "-V" => {
            println!("openfilter {}", api::VERSION);
            Ok(())
        }
        "help" | "--help" | "-h" => {
            print!("{USAGE}");
            Ok(())
        }
        other => {
            eprintln!("openfilter: unknown command {other}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("openfilter: {e}");
            ExitCode::FAILURE
        }
    }
}

/// Everything read from the file and the pack folder, checked.
struct Loaded {
    config: Config,
    warnings: Vec<String>,
    packs: Vec<packs::PackFile>,
    packs_answer: Option<Vec<u8>>,
}

fn load(path: &Path) -> Result<Loaded, String> {
    let config = Config::load(path).map_err(|e| e.0)?;
    let warnings = config.validate().map_err(|e| e.0)?;
    // A certificate that cannot be used is told before anything starts.
    if let Some(section) = &config.releases {
        releases::host::tls(section).map_err(|e| format!("[releases]: {e}"))?;
    }
    let (packs, packs_answer) = match &config.packs {
        Some(section) => {
            let files = packs::scan(&section.dir)?;
            let manifest = packs::manifest(&files, section)?;
            let answer = manifest.encode().map_err(|e| format!("[packs]: {e}"))?;
            (files, Some(answer))
        }
        None => (Vec::new(), None),
    };
    // With the packs known, the whole policy must still hold.
    config.policy(packs_answer.clone()).map_err(|e| e.0)?;
    Ok(Loaded {
        config,
        warnings,
        packs,
        packs_answer,
    })
}

fn check(path: &Path) -> Result<(), String> {
    let loaded = load(path)?;
    let c = &loaded.config;
    println!("{}: ok", path.display());
    for l in &c.listeners {
        println!(
            "  listener {}: {} -> {} ({:?})",
            l.name, l.bind, l.upstream, l.mode
        );
    }
    match c.admin.listen {
        Some(addr) => println!(
            "  API and panel: http://{addr}/ ({} token(s), {} allowed address range(s))",
            c.admin.tokens.len(),
            c.admin.allow.len()
        ),
        None => println!("  API and panel: off ([admin] listen is not set)"),
    }
    if c.theme.is_some() {
        println!("  theme: answered by the filter");
    }
    if c.packs.is_some() {
        println!("  packs: {} named to every client", loaded.packs.len());
        for p in &loaded.packs {
            println!(
                "    {}  {} bytes  sha256 {}",
                p.name,
                p.size,
                p.sha256_hex()
            );
        }
    }
    if let Some(r) = &c.releases {
        match r.address() {
            Some(addr) => println!(
                "  releases: {} for launchers at {addr}{}",
                if r.certificate.is_some() {
                    "HTTPS"
                } else {
                    "HTTP"
                },
                if r.client_authorities.is_some() {
                    ", with a certificate only"
                } else {
                    ""
                }
            ),
            None => println!(
                "  releases: {} is served elsewhere",
                r.dir.join("host").display()
            ),
        }
    }
    println!("  opcode rules: {}", c.opcodes.len());
    for w in &loaded.warnings {
        println!("warning: {w}");
    }
    Ok(())
}

fn server_env(path: &Path, output: Option<&Path>) -> Result<(), String> {
    let config = Config::load(path).map_err(|e| e.0)?;
    let Some(server) = &config.server else {
        return Err(format!("{}: there is no [server] table", path.display()));
    };
    let vars = serverenv::render(server).map_err(|e| e.0)?;
    let text = serverenv::env_file(&vars);
    match output {
        Some(out) => {
            std::fs::write(out, text).map_err(|e| format!("{}: {e}", out.display()))?;
            eprintln!(
                "wrote {} setting(s) to {}; the game server reads them when it next starts",
                vars.len(),
                out.display()
            );
        }
        None => print!("{text}"),
    }
    Ok(())
}

fn token(name: Option<&str>) -> Result<(), String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| format!("the system gave no random bytes: {e}"))?;
    let token = format!("of_{}", packs::hex(&bytes));
    let name = name.unwrap_or("owner");
    println!("Token (shown once; keep it like a password):\n");
    println!("  {token}\n");
    println!("Add this to the filter's configuration, then restart it:\n");
    println!("[[admin.token]]");
    println!("name = \"{name}\"");
    println!("sha256 = \"{}\"", api::token_hash_hex(&token));
    println!("role = \"admin\"    # or \"read\", or \"site\" for a website");
    Ok(())
}

fn run(path: &Path) -> Result<(), String> {
    let loaded = load(path)?;
    let level = match loaded.config.log.level.as_str() {
        "error" => tracing::Level::ERROR,
        "warn" => tracing::Level::WARN,
        "debug" => tracing::Level::DEBUG,
        "trace" => tracing::Level::TRACE,
        _ => tracing::Level::INFO,
    };
    tracing_subscriber::fmt()
        .with_max_level(level)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stderr()))
        .with_writer(std::io::stderr)
        .init();
    for w in &loaded.warnings {
        tracing::warn!("{w}");
    }
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("the runtime could not start: {e}"))?;
    runtime.block_on(run_async(path.to_path_buf(), loaded))
}

async fn wait_for_stop() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

async fn until_stopped(mut shutdown: watch::Receiver<bool>) {
    while !*shutdown.borrow() {
        if shutdown.changed().await.is_err() {
            return;
        }
    }
}

async fn run_async(path: PathBuf, loaded: Loaded) -> Result<(), String> {
    let Loaded {
        config,
        packs: pack_files,
        packs_answer,
        ..
    } = loaded;
    let policy = config.policy(packs_answer.clone()).map_err(|e| e.0)?;
    let gate = config.gate().map_err(|e| e.0)?;
    std::fs::create_dir_all(&config.state.dir)
        .map_err(|e| format!("{}: {e}", config.state.dir.display()))?;
    let bans_path = config.state.dir.join("bans.json");
    let hub = Hub::new(policy, gate, Some(bans_path.clone()))
        .map_err(|e| format!("{}: {e}", bans_path.display()))?;
    hub.set_accounts(config.accounts().map_err(|e| e.0)?);
    hub.set_chat(config.chat().map_err(|e| e.0)?);
    hub.set_gm(config.gm().map_err(|e| e.0)?);
    hub.set_records(config.state.remember());

    let (stop, stopped) = watch::channel(false);
    let mut tasks: JoinSet<()> = JoinSet::new();

    // The events file is opened, and listening, before anything can happen:
    // it outlives the other tasks so that their last events are written.
    let (stop_events, events_stopped) = watch::channel(false);
    let events_task = match &config.log.events_file {
        Some(file) => {
            let max_bytes = config.log.events_max_mb.saturating_mul(1 << 20);
            let log = eventlog::EventFile::open(file, max_bytes)
                .map_err(|e| format!("[log] events_file {}: {e}", file.display()))?;
            tracing::info!(file = %file.display(), "writing events");
            Some(tokio::spawn(eventlog::run(
                hub.subscribe(),
                log,
                events_stopped,
            )))
        }
        None => None,
    };
    let chat_task = match &config.log.chat_file {
        Some(file) => {
            let max_bytes = config.log.events_max_mb.saturating_mul(1 << 20);
            let log = eventlog::EventFile::open(file, max_bytes)
                .map_err(|e| format!("[log] chat_file {}: {e}", file.display()))?;
            tracing::info!(file = %file.display(), "writing the chat log");
            Some(tokio::spawn(eventlog::run(
                hub.subscribe_chat(),
                log,
                stop_events.subscribe(),
            )))
        }
        None => None,
    };

    // Every socket is bound before anything is served: a port that is taken
    // stops the filter instead of leaving it half up.
    let mut game = Vec::new();
    for (bind, listener_config) in config.listeners().map_err(|e| e.0)? {
        let socket = TcpListener::bind(bind)
            .await
            .map_err(|e| format!("listener {}: {bind}: {e}", listener_config.name))?;
        game.push((bind, listener_config, socket));
    }
    let admin_socket = match config.admin.listen {
        Some(addr) => Some((
            addr,
            TcpListener::bind(addr)
                .await
                .map_err(|e| format!("[admin] listen {addr}: {e}"))?,
        )),
        None => None,
    };
    let pack_listen = config.packs.as_ref().and_then(|p| p.listen);
    let pack_socket = match pack_listen {
        Some(addr) => Some((
            addr,
            TcpListener::bind(addr)
                .await
                .map_err(|e| format!("[packs] listen {addr}: {e}"))?,
        )),
        None => None,
    };

    let releases = match &config.releases {
        Some(section) => Some(Arc::new(
            releases::Releases::open(section).map_err(|e| format!("[releases]: {e}"))?,
        )),
        None => None,
    };
    let release_socket = match config.releases.as_ref().and_then(|r| r.address()) {
        Some(addr) => {
            let bind = || {
                let socket = std::net::TcpListener::bind(addr)?;
                socket.set_nonblocking(true)?;
                Ok(socket)
            };
            let socket =
                bind().map_err(|e: std::io::Error| format!("[releases] listen {addr}: {e}"))?;
            Some((addr, socket))
        }
        None => None,
    };

    for (bind, listener_config, socket) in game {
        tracing::info!(
            listener = %listener_config.name,
            bind = %bind,
            upstream = %listener_config.upstream,
            "listening for players"
        );
        tasks.spawn(serve(
            Arc::clone(&hub),
            listener_config,
            socket,
            stopped.clone(),
        ));
    }

    if let (Some((addr, socket)), Some(section)) = (pack_socket, config.packs.as_ref()) {
        let host = packs::PackHost::new(pack_files.clone(), section);
        let router = host.router();
        let until = until_stopped(stopped.clone());
        tracing::info!(bind = %addr, packs = pack_files.len(), "serving client packs");
        tasks.spawn(async move {
            let served = axum::serve(
                socket,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(until)
            .await;
            if let Err(e) = served {
                tracing::error!("the pack listener stopped: {e}");
            }
        });
    }

    if let (Some((addr, socket)), Some(section)) = (release_socket, config.releases.clone()) {
        let host = releases::host::Host::new(section.dir.join("host"), &section);
        let scheme = if section.certificate.is_some() {
            "https"
        } else {
            "http"
        };
        tracing::info!("serving launchers at {scheme}://{addr}/");
        let until = until_stopped(stopped.clone());
        tasks.spawn(async move {
            if let Err(e) = releases::host::serve(socket, host, section, until).await {
                tracing::error!("the launchers' host stopped: {e}");
            }
        });
    }
    if let Some(releases) = releases.clone() {
        let until = until_stopped(stopped.clone());
        tasks.spawn(async move {
            tokio::pin!(until);
            loop {
                tokio::select! {
                    () = &mut until => return,
                    () = tokio::time::sleep(std::time::Duration::from_secs(600)) => {}
                }
                let releases = Arc::clone(&releases);
                let _ = tokio::task::spawn_blocking(move || releases.tidy()).await;
            }
        });
    }

    // Validated at load: a bad [control] never gets this far.
    if let Ok(Some(control)) = config.control() {
        tracing::info!("following the game server's events");
        tasks.spawn(control::follow(
            control,
            Arc::clone(&hub),
            until_stopped(stopped.clone()),
        ));
    }

    let rewarder = rewards::Rewarder::new(
        Arc::clone(&hub),
        config.control().ok().flatten(),
        config.silk_per_hour.clone(),
    );
    tasks.spawn(rewards::run(
        Arc::clone(&rewarder),
        until_stopped(stopped.clone()),
    ));
    let games = chatgames::Host::load(
        Some(config.state.dir.join(chatgames::FILE)),
        Arc::clone(&hub),
        config.control().ok().flatten(),
    )?;
    tasks.spawn(chatgames::run(
        Arc::clone(&games),
        hub.subscribe_said(),
        until_stopped(stopped.clone()),
    ));
    // The schedule runs whether or not the API is served.
    let scheduler = schedule::Scheduler::load(
        Some(config.state.dir.join(schedule::FILE)),
        Arc::clone(&hub),
        config.control().ok().flatten(),
        Arc::clone(&rewarder),
        Arc::clone(&games),
    )?;
    tasks.spawn(schedule::run(
        Arc::clone(&scheduler),
        until_stopped(stopped.clone()),
    ));
    let automator = automations::Automator::load(
        Some(config.state.dir.join(automations::FILE)),
        Arc::clone(&hub),
        config.control().ok().flatten(),
    )?;
    tasks.spawn(automations::run(
        Arc::clone(&automator),
        hub.subscribe(),
        until_stopped(stopped.clone()),
    ));
    let gamelog = gamelog::GameLog::new(
        Some(config.state.dir.join(gamelog::DIR)),
        config.log.game_days,
        config.log.game_day_max_mb,
    );
    tasks.spawn(gamelog::run(
        Arc::clone(&gamelog),
        hub.subscribe(),
        until_stopped(stopped.clone()),
    ));
    let ranker = rankings::Ranker::load(
        Some(config.state.dir.join(rankings::FILE)),
        Arc::clone(&hub),
    )?;
    tasks.spawn(rankings::run(
        Arc::clone(&ranker),
        hub.subscribe(),
        until_stopped(stopped.clone()),
    ));
    // The windows in the game: with [control] only, and a server that has
    // the UI hook.
    if let Some(control) = config.control().ok().flatten() {
        tasks.spawn(ingame::run(
            ingame::Host::load(
                Some(config.state.dir.join(ingame::FILE)),
                config.ingame.clone(),
                control,
                Arc::clone(&ranker),
                Arc::clone(&scheduler),
                Arc::clone(&games),
            )?,
            hub.subscribe(),
            until_stopped(stopped.clone()),
        ));
    }

    // Validated at load, as above.
    for alert in config.alerts().unwrap_or_default() {
        tracing::info!(alert = %alert.name, "posting alerts");
        tasks.spawn(alerts::run(
            alert,
            hub.subscribe(),
            until_stopped(stopped.clone()),
        ));
    }

    if let Some((addr, socket)) = admin_socket {
        let admin = api::Admin::new(
            Arc::clone(&hub),
            path,
            config.clone(),
            packs::listing(&pack_files),
            packs_answer,
            stopped.clone(),
            api::Workers {
                scheduler: Arc::clone(&scheduler),
                automator: Arc::clone(&automator),
                rewarder: Arc::clone(&rewarder),
                ranker: Arc::clone(&ranker),
                gamelog: Arc::clone(&gamelog),
                games: Arc::clone(&games),
                releases: releases.clone(),
            },
        );
        let router = admin.router();
        let until = until_stopped(stopped.clone());
        tracing::info!("API and panel at http://{addr}/");
        tasks.spawn(async move {
            let served = axum::serve(
                socket,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .with_graceful_shutdown(until)
            .await;
            if let Err(e) = served {
                tracing::error!("the API listener stopped: {e}");
            }
        });
    }

    {
        let hub = Arc::clone(&hub);
        let until = until_stopped(stopped.clone());
        tasks.spawn(async move {
            let mut tick = tokio::time::interval(HOUSEKEEPING);
            tokio::pin!(until);
            loop {
                tokio::select! {
                    _ = tick.tick() => hub.housekeeping(),
                    _ = &mut until => return,
                }
            }
        });
    }

    wait_for_stop().await;
    tracing::info!("stopping");
    let _ = stop.send(true);
    let drained = tokio::time::timeout(STOP_GRACE, async {
        while tasks.join_next().await.is_some() {}
    })
    .await;
    if drained.is_err() {
        tracing::warn!("some requests were still open after {STOP_GRACE:?}; ending them");
        tasks.shutdown().await;
    }
    // The bans as they stand now, and the history up to this minute.
    hub.housekeeping();
    hub.save_history(true);
    hub.save_records(true);
    let _ = stop_events.send(true);
    for task in [events_task, chat_task].into_iter().flatten() {
        let _ = task.await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Args, String> {
        parse_args(&list.iter().map(|s| s.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn reads_the_options() {
        let a = args(&[]).unwrap();
        assert_eq!(a.config, PathBuf::from("openfilter.toml"));
        assert!(a.output.is_none());
        let a = args(&["-c", "x.toml", "-o", "server.env", "name"]).unwrap();
        assert_eq!(a.config, PathBuf::from("x.toml"));
        assert_eq!(a.output, Some(PathBuf::from("server.env")));
        assert_eq!(a.rest, ["name"]);
        assert!(args(&["-c"]).is_err());
        assert!(args(&["--frobnicate"]).is_err());
    }

    #[test]
    fn loads_a_folder_of_packs_into_the_policy() {
        let dir = std::env::temp_dir().join(format!("openfilter-main-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("packs")).unwrap();
        std::fs::write(dir.join("packs").join("myserver.pk3"), b"pack bytes").unwrap();
        let path = dir.join("openfilter.toml");
        std::fs::write(
            &path,
            "[[listener]]\nname = \"game\"\nbind = \"127.0.0.1:15779\"\nupstream = \"127.0.0.1:15778\"\n\
             [packs]\ndir = \"packs\"\nlisten = \"127.0.0.1:15780\"\n",
        )
        .unwrap();
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.packs.len(), 1);
        let answer = loaded.packs_answer.clone().unwrap();
        let manifest = openfilter_core::truesro::PackManifest::decode(&answer).unwrap();
        assert!(manifest.required);
        assert_eq!(manifest.http_port, 15780);
        assert_eq!(manifest.packs[0].name, "myserver.pk3");
        assert_eq!(manifest.packs[0].size, 10);
        let policy = loaded.config.policy(loaded.packs_answer).unwrap();
        assert_eq!(policy.edge_packs, Some(answer));

        // A file that is not a pack stops the load.
        std::fs::write(dir.join("packs").join("notes.txt"), b"x").unwrap();
        let refused = load(&path).err().expect("a stray file was accepted");
        assert!(refused.contains("notes.txt"), "{refused}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
