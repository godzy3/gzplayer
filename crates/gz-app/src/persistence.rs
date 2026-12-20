//! 設定と状態の保存を一つのスレッドに集める。

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gz_library::user_playlists::UserPlaylists;

use crate::settings::{AppState, Settings};

const QUIET: Duration = Duration::from_secs(3);

enum Request {
    Settings(Settings),
    State(AppState),
    Position(u64),
    Playlists(UserPlaylists),
    Finish(AppState),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SaveError {
    SettingsOrState,
    Playlists,
}

pub struct Persistence {
    requests: mpsc::Sender<Request>,
    errors: mpsc::Receiver<SaveError>,
    worker: Option<JoinHandle<()>>,
}

impl Persistence {
    pub fn spawn(dir: PathBuf, wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<Self> {
        let (requests, incoming) = mpsc::channel();
        let (report, errors) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("gz-settings".into())
            .spawn(move || {
                let report_error = |error| {
                    let _ = report.send(error);
                    wake();
                };
                let mut pending: Option<(Instant, AppState)> = None;
                // 保存に失敗した最新の変更は、終了時にもう一度書き込む。
                let mut unsaved_playlists: Option<UserPlaylists> = None;
                loop {
                    // 位置の更新が続いても、期限に達したスナップショットは保存する。
                    if pending
                        .as_ref()
                        .is_some_and(|(when, _)| *when <= Instant::now())
                        && let Some((_, state)) = pending.take()
                        && state.save(&dir).is_err()
                    {
                        report_error(SaveError::SettingsOrState);
                    }

                    let request = match &pending {
                        Some((when, _)) => match incoming
                            .recv_timeout(when.saturating_duration_since(Instant::now()))
                        {
                            Ok(request) => request,
                            Err(mpsc::RecvTimeoutError::Timeout) => continue,
                            Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        },
                        None => match incoming.recv() {
                            Ok(request) => request,
                            Err(_) => break,
                        },
                    };
                    match request {
                        Request::Settings(settings) => {
                            if settings.save(&dir).is_err() {
                                report_error(SaveError::SettingsOrState);
                            }
                        }
                        Request::State(state) => pending = Some((Instant::now() + QUIET, state)),
                        Request::Position(ms) => {
                            if let Some((_, state)) = &mut pending {
                                state.position_ms = ms;
                            }
                        }
                        Request::Playlists(playlists) => {
                            unsaved_playlists = if playlists.save(&dir).is_err() {
                                report_error(SaveError::Playlists);
                                Some(playlists)
                            } else {
                                None
                            };
                        }
                        Request::Finish(state) => {
                            if let Some(playlists) = unsaved_playlists.take()
                                && let Err(error) = playlists.save(&dir)
                            {
                                eprintln!("プレイリストを保存できません: {error}");
                                report_error(SaveError::Playlists);
                            }
                            if let Err(error) = state.save(&dir) {
                                eprintln!("状態を保存できません: {error}");
                                report_error(SaveError::SettingsOrState);
                            }
                            break;
                        }
                    }
                }
            })?;
        Ok(Self {
            requests,
            errors,
            worker: Some(worker),
        })
    }

    pub fn save_settings(&self, settings: &Settings) {
        let _ = self.requests.send(Request::Settings(settings.clone()));
    }

    pub fn schedule(&self, state: AppState) {
        let _ = self.requests.send(Request::State(state));
    }

    pub fn update_position(&self, position_ms: u64) {
        let _ = self.requests.send(Request::Position(position_ms));
    }

    pub fn save_playlists(&self, playlists: &UserPlaylists) -> bool {
        self.requests
            .send(Request::Playlists(playlists.clone()))
            .is_ok()
    }

    pub fn take_error(&self) -> Option<SaveError> {
        self.errors
            .try_iter()
            .max_by_key(|error| *error == SaveError::Playlists)
    }

    pub fn finish(&mut self, state: AppState) {
        let _ = self.requests.send(Request::Finish(state));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
