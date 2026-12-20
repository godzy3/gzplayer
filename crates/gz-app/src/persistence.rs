//! 設定と状態の保存を一つのスレッドに集める。

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::settings::{AppState, Settings};

const QUIET: Duration = Duration::from_secs(3);

enum Request {
    Settings(Settings),
    State(AppState),
    Position(u64),
    Finish(AppState),
}

pub struct Persistence {
    requests: mpsc::Sender<Request>,
    errors: mpsc::Receiver<()>,
    worker: Option<JoinHandle<()>>,
}

impl Persistence {
    pub fn spawn(dir: PathBuf, wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<Self> {
        let (requests, incoming) = mpsc::channel();
        let (report, errors) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("gz-settings".into())
            .spawn(move || {
                let report_error = || {
                    let _ = report.send(());
                    wake();
                };
                let mut pending: Option<(Instant, AppState)> = None;
                loop {
                    // 位置の更新が続いても、期限に達したスナップショットは保存する。
                    if pending
                        .as_ref()
                        .is_some_and(|(when, _)| *when <= Instant::now())
                        && let Some((_, state)) = pending.take()
                        && state.save(&dir).is_err()
                    {
                        report_error();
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
                                report_error();
                            }
                        }
                        Request::State(state) => pending = Some((Instant::now() + QUIET, state)),
                        Request::Position(ms) => {
                            if let Some((_, state)) = &mut pending {
                                state.position_ms = ms;
                            }
                        }
                        Request::Finish(state) => {
                            if let Err(error) = state.save(&dir) {
                                eprintln!("状態を保存できません: {error}");
                                report_error();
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

    pub fn had_error(&self) -> bool {
        let mut errors = self.errors.try_iter();
        let failed = errors.next().is_some();
        errors.for_each(drop);
        failed
    }

    pub fn finish(&mut self, state: AppState) {
        let _ = self.requests.send(Request::Finish(state));
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
