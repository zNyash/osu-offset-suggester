//! Background thread that owns everything osu!-related: finding the game,
//! attaching to it, and polling the tracker. It talks to the TUI only
//! through channels, so a slow attach never freezes the interface.

use std::{
    sync::mpsc::{Receiver, RecvTimeoutError, Sender},
    thread,
    time::{Duration, Instant},
};

use crate::{
    game::{Beatmap, GameSource},
    nyosu_game::NyosuGame,
    tracker::{Event, Tracker},
};

/// Messages from the TUI to the worker.
pub enum Command {
    Configure(WorkerConfig),
    Quit,
}

#[derive(Clone, Copy, Debug)]
pub struct WorkerConfig {
    pub poll_interval: Duration,
    pub count_autopilot: bool,
}

/// Messages from the worker to the TUI.
pub enum Update {
    Connection(Connection),
    /// Current global offset in osu!.
    GlobalOffset(i32),
    /// The beatmap currently selected or playing in osu!.
    Beatmap(Option<Beatmap>),
    Play(Event),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Connection {
    WaitingForOsu,
    Connected,
    /// Attach failed; retrying.
    Failed(String),
}

/// How often to look for osu! when it is not running.
const SEARCH_INTERVAL: Duration = Duration::from_secs(2);
/// How often to check that osu! is still alive and re-read the global offset.
const SLOW_CHECK_INTERVAL: Duration = Duration::from_secs(1);

pub fn spawn(config: WorkerConfig, commands: Receiver<Command>, updates: Sender<Update>) {
    thread::spawn(move || {
        Worker {
            config,
            commands,
            updates,
        }
        .run()
    });
}

struct Worker {
    config: WorkerConfig,
    commands: Receiver<Command>,
    updates: Sender<Update>,
}

impl Worker {
    fn run(mut self) {
        loop {
            match NyosuGame::find() {
                Ok(Some(game)) => {
                    self.send(Update::Connection(Connection::Connected));
                    if !self.watch(game) {
                        return;
                    }
                    self.send(Update::Connection(Connection::WaitingForOsu));
                }
                Ok(None) => self.send(Update::Connection(Connection::WaitingForOsu)),
                // Usually osu! is still starting up; try again shortly.
                Err(error) => {
                    self.send(Update::Connection(Connection::Failed(format!("{error:#}"))));
                }
            }
            if !self.wait(SEARCH_INTERVAL) {
                return;
            }
        }
    }

    /// Poll one osu! session. Returns `false` when the app is quitting.
    fn watch(&mut self, mut game: NyosuGame) -> bool {
        let mut tracker = Tracker::default();
        let mut last_slow_check: Option<Instant> = None;
        let mut last_offset = None;
        let mut last_beatmap: Option<Beatmap> = None;

        loop {
            if last_slow_check.is_none_or(|at| at.elapsed() >= SLOW_CHECK_INTERVAL) {
                last_slow_check = Some(Instant::now());
                if game.is_closed() {
                    self.send(Update::Beatmap(None));
                    return true; // osu! closed: go back to searching
                }
                // The slowest read, so never in the middle of a play.
                if !tracker.is_tracking()
                    && let Ok(offset) = game.global_offset()
                    && last_offset != Some(offset)
                {
                    last_offset = Some(offset);
                    self.send(Update::GlobalOffset(offset));
                }
                // Also catches local offset changes made in osu!.
                let beatmap = game.beatmap().ok();
                if beatmap != last_beatmap {
                    last_beatmap = beatmap.clone();
                    self.send(Update::Beatmap(beatmap));
                }
            }

            for event in tracker.poll(&mut game, self.config.count_autopilot) {
                self.send(Update::Play(event));
            }

            if !self.wait(self.config.poll_interval) {
                return false;
            }
        }
    }

    /// Sleep for `duration`, waking early for commands. Returns `false` on quit.
    fn wait(&mut self, duration: Duration) -> bool {
        let deadline = Instant::now() + duration;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.commands.recv_timeout(remaining) {
                Ok(Command::Configure(config)) => self.config = config,
                Ok(Command::Quit) | Err(RecvTimeoutError::Disconnected) => return false,
                Err(RecvTimeoutError::Timeout) => return true,
            }
        }
    }

    fn send(&self, update: Update) {
        // The TUI only goes away when quitting; nothing to do if it's gone.
        let _ = self.updates.send(update);
    }
}
