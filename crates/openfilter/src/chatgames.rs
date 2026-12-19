//! Plays the chat games (`openfilter_core::chatgame`): the games operators
//! made are kept in `chatgames.json` in the state directory, one is played
//! at a time, and what it asks for is done here. Notices and prizes go to the
//! game server's control API; each prize under a `request_id` made from the
//! play and the winner, so a prize is given once however often it is asked.
//!
//! A game being played is not kept across a restart: it ends with the
//! filter.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use openfilter_core::accounts::account_key;
use openfilter_core::chatgame::{Do, Entry, Game, Games, Play, Said, Winner};
use openfilter_core::event::Event;
use openfilter_proxy::{ChatEntry, Hub};
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

use crate::control::{Control, ControlError};

/// The file the games are kept in, in the state directory.
pub const FILE: &str = "chatgames.json";

fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn trouble(e: &ControlError) -> String {
    match e {
        ControlError::Token(_) => "the control token could not be read".to_string(),
        ControlError::Unreachable(why) | ControlError::Answer(why) => why.clone(),
    }
}

/// The games, the one being played, and what they act through.
pub struct Host {
    games: Mutex<Games>,
    play: Mutex<Option<(Play, u32)>>,
    path: Option<PathBuf>,
    hub: Arc<Hub>,
    control: Option<Control>,
}

impl Host {
    /// The games kept at `path`, or none when there is no file yet. A file
    /// that cannot be read stops the filter rather than being replaced.
    pub fn load(
        path: Option<PathBuf>,
        hub: Arc<Hub>,
        control: Option<Control>,
    ) -> Result<Arc<Host>, String> {
        let games = match &path {
            Some(path) => openfilter_proxy::load_value::<Games>(path)
                .map_err(|e| format!("{}: {e}", path.display()))?
                .unwrap_or_default(),
            None => Games::default(),
        };
        Ok(Arc::new(Host {
            games: Mutex::new(games),
            play: Mutex::new(None),
            path,
            hub,
            control,
        }))
    }

    fn games(&self) -> MutexGuard<'_, Games> {
        self.games.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn playing(&self) -> MutexGuard<'_, Option<(Play, u32)>> {
        self.play.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, games: &Games) {
        if let Some(path) = &self.path {
            if let Err(e) = openfilter_proxy::save_value(path, Some(games)) {
                tracing::error!(error = %e, "the chat games could not be written to disk; a restart will not keep them");
            }
        }
    }

    fn changed(&self, by: &str, change: &'static str, id: u64, name: &str) {
        self.hub.emit(Event::ChatGameChanged {
            by: by.to_string(),
            change,
            id,
            name: name.to_string(),
        });
    }

    /// Whether game `id` is one there is.
    pub fn has(&self, id: u64) -> bool {
        self.games().get(id).is_some()
    }

    /// The games and the one being played: `{"games": [...], "playing":
    /// {...} | null, "control": bool}`.
    pub fn list(&self) -> Value {
        let games = self.games().entries().to_vec();
        let playing = self.playing().as_ref().map(|(play, _)| play.clone());
        json!({ "games": games, "playing": playing, "control": self.control.is_some() })
    }

    /// Adds a game for `by`.
    pub fn add(&self, game: Game, by: &str) -> Result<Entry, String> {
        let entry = {
            let mut games = self.games();
            let entry = games.add(game, by, now_unix())?;
            self.save(&games);
            entry
        };
        self.changed(by, "added", entry.id, &entry.game.name);
        Ok(entry)
    }

    /// Puts `game` in the place of game `id`, for `by`. `Ok(None)` when
    /// there is no such game. A game being played goes on as it began.
    pub fn replace(&self, id: u64, game: Game, by: &str) -> Result<Option<Entry>, String> {
        let entry = {
            let mut games = self.games();
            let Some(entry) = games.replace(id, game, by)? else {
                return Ok(None);
            };
            self.save(&games);
            entry
        };
        self.changed(by, "changed", id, &entry.game.name);
        Ok(Some(entry))
    }

    /// Takes game `id` out, for `by`. A game being played goes on.
    pub fn remove(&self, id: u64, by: &str) -> Option<Entry> {
        let entry = {
            let mut games = self.games();
            let entry = games.remove(id)?;
            self.save(&games);
            entry
        };
        self.changed(by, "removed", id, &entry.game.name);
        Some(entry)
    }

    /// Starts game `id` for `by`. `Err` when another is being played, there
    /// is no such game, or no control API to play through.
    pub async fn start(&self, id: u64, by: &str) -> Result<Value, String> {
        if self.control.is_none() {
            return Err(
                "chat games are played through the game server's control API, which is not set up ([control])"
                    .to_string(),
            );
        }
        let Some(entry) = self.games().get(id).cloned() else {
            return Err("there is no such game".to_string());
        };
        let mut seed = [0u8; 8];
        getrandom::fill(&mut seed).map_err(|e| format!("no random bytes: {e}"))?;
        let dos = {
            let mut playing = self.playing();
            if let Some((play, _)) = playing.as_ref().filter(|(p, _)| !p.over) {
                return Err(format!("{} is being played: end it first", play.name));
            }
            let (mut play, dos) =
                Play::start(id, &entry.game, by, now_unix(), u64::from_le_bytes(seed));
            // Starting another draw in the same second must invalidate
            // every button from the previous draw and use new prize IDs.
            if let Some((previous, _)) = playing.as_ref() {
                play.run = play.run.max(previous.run.saturating_add(1));
            }
            *playing = Some((play, 0));
            dos
        };
        if !by.starts_with("schedule: ") {
            self.changed(by, "started", id, &entry.game.name);
        }
        self.act(dos).await;
        Ok(self.list()["playing"].clone())
    }

    /// Ends the game being played, for `by`. `Err` when none is.
    pub async fn stop(&self, by: &str) -> Result<(), String> {
        let (dos, id, name) = {
            let mut playing = self.playing();
            let Some((play, _)) = playing.as_mut().filter(|(p, _)| !p.over) else {
                return Err("no game is being played".to_string());
            };
            (play.stop(), play.id, play.name.clone())
        };
        self.changed(by, "stopped", id, &name);
        self.act(dos).await;
        Ok(())
    }

    /// A public snapshot for the current game, using only scheduled game
    /// numbers and start times. Never serialize the operator's game list.
    pub fn register_window(
        &self,
        starts: &[(i64, u64)],
        account: Option<&str>,
        note: &str,
    ) -> Value {
        let games = self.games();
        let upcoming = starts
            .iter()
            .filter_map(|(at, id)| games.get(*id).map(|e| (*at, &e.game)))
            .collect::<Vec<_>>();
        let playing = self.playing();
        openfilter_core::ingame::event_window(
            playing.as_ref().map(|(p, _)| p),
            &upcoming,
            account,
            now_unix().max(0) as u64,
            note,
        )
    }

    /// Name of the live game for the schedule.
    pub fn live_name(&self) -> Option<String> {
        self.playing()
            .as_ref()
            .filter(|(p, _)| !p.over)
            .map(|(p, _)| p.name.clone())
    }

    fn staff(&self, account: &str) -> bool {
        let key = account_key(account);
        self.hub
            .accounts_config()
            .maintenance_accounts
            .iter()
            .any(|m| account_key(m) == key)
    }

    /// A button carries only the draw number. Identity comes from the game
    /// server and the matching connection, never from a form field.
    pub fn enter(&self, run: u64, character: &str, account: Option<&str>) -> &'static str {
        let Some(account) = account else {
            return "Unable to confirm your account.";
        };
        let Some(place) = self.hub.player_place(account, character) else {
            return "Unable to confirm your session. Use the chat entry instead.";
        };
        let said = Said {
            character,
            account,
            place: &place,
            text: "",
            staff: self.staff(account),
        };
        let mut playing = self.playing();
        let Some((play, _)) = playing.as_mut() else {
            return "There is no open draw.";
        };
        match play.register(run, said, now_unix()) {
            Ok(()) => "Entry accepted.",
            Err(why) => why,
        }
    }

    /// A line of the public chat.
    pub async fn heard(&self, line: &ChatEntry) {
        let (Some(character), Some(account)) = (&line.character, &line.account) else {
            return;
        };
        let ip = line.ip.to_string();
        // Staff: a maintenance account. Not the gate's allow list: that
        // also holds places players share, an internet cafe.
        let staff = self.staff(account);
        let said = Said {
            character,
            account,
            place: line.device.as_deref().unwrap_or(&ip),
            text: &line.text,
            staff,
        };
        let dos = match self.playing().as_mut() {
            Some((play, _)) if !play.over => play.heard(said, now_unix()),
            _ => return,
        };
        self.act(dos).await;
    }

    /// What is due now.
    pub async fn tick(&self) {
        let dos = match self.playing().as_mut() {
            Some((play, _)) if !play.over => play.tick(now_unix()),
            _ => return,
        };
        self.act(dos).await;
    }

    async fn act(&self, dos: Vec<Do>) {
        let Some((id, name, kind, run, prize)) = self.playing().as_ref().map(|(play, _)| {
            (
                play.id,
                play.name.clone(),
                play.kind,
                play.run,
                play.game().prize.clone(),
            )
        }) else {
            return;
        };
        let note = |step: &'static str, winner: Option<&Winner>, detail: Option<String>| {
            self.hub.emit(Event::ChatGame {
                id,
                name: name.clone(),
                kind,
                step,
                character: winner.map(|w| w.character.clone()),
                account: winner.map(|w| w.account.clone()),
                detail,
            });
        };
        let Some(control) = &self.control else { return };
        for d in dos {
            match d {
                Do::Notice(text) => {
                    let body = json!({ "text": text }).to_string();
                    if let Err(why) = post(control, "notice", &body).await {
                        note("failed", None, Some(format!("a notice: {why}")));
                    }
                }
                Do::Note {
                    step,
                    winner,
                    detail,
                } => note(step, winner.as_ref(), detail),
                Do::Give(winner) => {
                    let n = {
                        let mut playing = self.playing();
                        match playing.as_mut() {
                            Some((_, given)) => {
                                *given += 1;
                                *given
                            }
                            None => 0,
                        }
                    };
                    let request_id = format!("of-game-{run}-{n}");
                    let (route, body) = match (&prize.silk, &prize.item) {
                        (Some(silk), _) => (
                            "silk",
                            json!({ "account": winner.account, "amount": silk.amount,
                                    "kind": silk.balance.as_str(),
                                    "reason": format!("won {name}"), "request_id": request_id }),
                        ),
                        (_, Some(item)) => {
                            let mut body = json!({ "character": winner.character,
                                "item": item.item.trim(), "count": item.count,
                                "request_id": request_id });
                            if item.plus > 0 {
                                body["plus"] = json!(item.plus);
                            }
                            ("items", body)
                        }
                        _ => continue,
                    };
                    if let Err(why) = post(control, route, &body.to_string()).await {
                        note(
                            "failed",
                            Some(&winner),
                            Some(format!("the prize was not given: {why}")),
                        );
                    }
                }
            }
        }
    }
}

/// One POST to the control API; `Err` says why it was not taken.
async fn post(control: &Control, route: &str, body: &str) -> Result<(), String> {
    match control.call("POST", route, Some(body.as_bytes())).await {
        Ok(answer) if (200..300).contains(&answer.status) => Ok(()),
        Ok(answer) => Err(crate::api::control_message(&answer.body)
            .unwrap_or_else(|| format!("the game server answered {}", answer.status))),
        Err(e) => Err(trouble(&e)),
    }
}

/// Plays until `until` completes: hears the public chat and keeps time.
pub async fn run(
    host: Arc<Host>,
    mut said: Receiver<ChatEntry>,
    until: impl std::future::Future<Output = ()>,
) {
    tokio::pin!(until);
    let mut every = tokio::time::interval(std::time::Duration::from_secs(1));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            () = &mut until => break,
            _ = every.tick() => host.tick().await,
            got = said.recv() => match got {
                Ok(line) => host.heard(&line).await,
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "the chat games fell behind the chat; some lines were not heard");
                }
                Err(RecvError::Closed) => break,
            },
        }
    }
}
