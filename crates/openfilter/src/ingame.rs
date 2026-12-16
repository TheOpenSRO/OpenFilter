//! Shows the filter's windows inside the game (`openfilter_core::ingame`)
//! through the game server's UI hook (OpenSRO round 949, its
//! `docs/CONTROL_API.md`, "The UI hook"): keeps the filter's entries in the
//! game's menu, and answers a player's pick or press with a window.
//!
//! Nothing is sent to a client from here. The filter asks the game server,
//! over its control API, and the server draws; a server without the hook
//! answers 404 and nothing is shown.

use std::sync::Arc;

use openfilter_core::event::Event;
use openfilter_core::ingame::{self, Coming, InGame, Show};
use openfilter_proxy::Stamped;
use serde_json::{json, Value};
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::broadcast::Receiver;

use crate::chatgames;
use crate::control::{ui_id, wire_path, Control, ControlError};
use crate::rankings::Ranker;
use crate::schedule::Scheduler;

/// How often the menu the server has is compared with the one wanted, in
/// seconds. The server keeps its menu in memory, so one it lost in a restart
/// is back within this. DECIDED, not measured.
const MENU_EVERY: u64 = 60;

fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// What the windows are built from, and what they are sent through.
pub struct Host {
    config: InGame,
    control: Control,
    ranker: Arc<Ranker>,
    scheduler: Arc<Scheduler>,
    games: Arc<chatgames::Host>,
}

impl Host {
    /// A host for `config`, acting through `control`.
    pub fn new(
        config: InGame,
        control: Control,
        ranker: Arc<Ranker>,
        scheduler: Arc<Scheduler>,
        games: Arc<chatgames::Host>,
    ) -> Arc<Host> {
        Arc::new(Host {
            config,
            control,
            ranker,
            scheduler,
            games,
        })
    }

    /// What is planned or running: the schedule's plans and the chat game
    /// being played.
    fn coming(&self) -> Vec<Coming> {
        let mut coming: Vec<Coming> = self
            .scheduler
            .list()
            .iter()
            .filter_map(|e| {
                let at_unix = e.running.as_ref().map(|r| r.started_unix).or(e.next_unix)?;
                Some(Coming {
                    name: e.plan.name.clone(),
                    at_unix,
                    running: e.running.is_some(),
                    ends_unix: e.running.as_ref().map(|r| r.ends_unix),
                })
            })
            .collect();
        let playing = &self.games.list()["playing"];
        if playing.is_object() && playing["over"] != true {
            if let Some(name) = playing["name"].as_str() {
                coming.push(Coming {
                    name: format!("{name} (a chat game)"),
                    at_unix: 0,
                    running: true,
                    ends_unix: None,
                });
            }
        }
        coming
    }

    fn window(&self, show: Show, character: &str) -> Value {
        match show {
            Show::Status => {
                let coming = self.coming();
                self.ranker
                    .read(|r| ingame::status_window(&r.uniques(), &coming, now_unix()))
            }
            Show::Rankings => self.ranker.read(|r| ingame::rankings_window(r, character)),
        }
    }

    /// Answers a player's pick or press, when it asks for one of the
    /// filter's windows.
    pub async fn handle(&self, event: &Event) {
        let Event::Ui {
            kind,
            character,
            entry,
            window,
            button,
            ..
        } = event
        else {
            return;
        };
        let show = match kind.as_str() {
            "ui_menu" => entry.as_deref().and_then(|e| self.config.picked(e)),
            "ui_action" => match (window, button) {
                (Some(window), Some(button)) => self.config.pressed(window, button),
                _ => None,
            },
            _ => None,
        };
        let Some(show) = show else { return };
        // A name that could not be one segment of a path is nobody's.
        if character.contains('/') || !ui_id(show.window()) {
            return;
        }
        let document = self.window(show, character).to_string();
        let path = wire_path(&format!("players/{character}/ui/windows/{}", show.window()));
        match self
            .control
            .call("PUT", &path, Some(document.as_bytes()))
            .await
        {
            Ok(answer) if (200..300).contains(&answer.status) => {}
            // The player left, or its client cannot show windows: nothing
            // to tell anyone.
            Ok(answer) if answer.status == 409 => {}
            Ok(answer) => {
                tracing::warn!(
                    status = answer.status,
                    window = show.window(),
                    why = crate::api::control_message(&answer.body).unwrap_or_default(),
                    "the game server did not take a window"
                );
            }
            Err(e) => tracing::warn!(error = ?trouble(&e), "a window could not be sent"),
        }
    }

    /// Puts the filter's entries in the game's menu when the server's menu
    /// is not already that. `Err` says why it could not, for the log.
    pub async fn keep_menu(&self) -> Result<(), String> {
        let answer = self
            .control
            .call("GET", "ui/menu", None)
            .await
            .map_err(|e| trouble(&e))?;
        // A server before round 949 has no such route: nothing to keep.
        if answer.status == 404 {
            return Ok(());
        }
        if answer.status != 200 {
            return Err(format!("the game server answered {}", answer.status));
        }
        let has: Value = serde_json::from_slice(&answer.body)
            .map_err(|_| "the menu's answer is not JSON".to_string())?;
        let has = has["entries"].as_array().cloned().unwrap_or_default();
        let Some(want) = self.config.menu(&has) else {
            return Ok(());
        };
        let body = json!({ "entries": want }).to_string();
        let answer = self
            .control
            .call("PUT", "ui/menu", Some(body.as_bytes()))
            .await
            .map_err(|e| trouble(&e))?;
        if (200..300).contains(&answer.status) {
            Ok(())
        } else {
            Err(crate::api::control_message(&answer.body)
                .unwrap_or_else(|| format!("the game server answered {}", answer.status)))
        }
    }
}

fn trouble(e: &ControlError) -> String {
    match e {
        ControlError::Token(_) => "the control token could not be read".to_string(),
        ControlError::Unreachable(why) | ControlError::Answer(why) => why.clone(),
    }
}

/// Keeps the menu and answers the players until `until` completes. With
/// `[ingame]` off it only takes the filter's own entries out of a menu that
/// still has them, once, and ends.
pub async fn run(
    host: Arc<Host>,
    mut events: Receiver<Stamped>,
    until: impl std::future::Future<Output = ()>,
) {
    if !host.config.enabled {
        let _ = host.keep_menu().await;
        return;
    }
    tokio::pin!(until);
    let mut every = tokio::time::interval(std::time::Duration::from_secs(MENU_EVERY));
    every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    // The last trouble said, so the log says it once.
    let mut said = String::new();
    loop {
        tokio::select! {
            () = &mut until => break,
            _ = every.tick() => match host.keep_menu().await {
                Ok(()) => said.clear(),
                Err(why) if why != said => {
                    tracing::warn!(why = %why, "the game's menu could not be kept");
                    said = why;
                }
                Err(_) => {}
            },
            got = events.recv() => match got {
                Ok(stamped) => host.handle(&stamped.event).await,
                Err(RecvError::Lagged(missed)) => {
                    tracing::warn!(missed, "the in-game windows fell behind; some presses were not answered");
                }
                Err(RecvError::Closed) => break,
            },
        }
    }
}
