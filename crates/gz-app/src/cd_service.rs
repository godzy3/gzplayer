//! ドライブの監視と、ディスクを待たせないメタデータ照会。

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gz_cd::{CdError, CdText, DiscMetadata, Toc, metadata};
use gz_library::LibraryIndex;

const POLL_INTERVAL: Duration = Duration::from_secs(2);

pub trait Drives: Send + 'static {
    fn list(&self) -> Vec<char>;
    fn present(&self, drive: char) -> bool;
    fn toc(&self, drive: char) -> Result<Toc, CdError>;
    fn text(&self, drive: char) -> Option<CdText>;
}

pub struct OpticalDrives;

impl Drives for OpticalDrives {
    fn list(&self) -> Vec<char> {
        gz_cd::list_drives()
            .into_iter()
            .map(|drive| drive.letter)
            .collect()
    }

    fn present(&self, drive: char) -> bool {
        gz_cd::media_present(drive)
    }

    fn toc(&self, drive: char) -> Result<Toc, CdError> {
        gz_cd::read_toc(drive)
    }

    fn text(&self, drive: char) -> Option<CdText> {
        gz_cd::read_cd_text(drive).ok().flatten()
    }
}

pub struct Disc {
    pub id: String,
    pub toc: Toc,
}

impl Disc {
    pub fn duration(&self, number: u8) -> Option<Duration> {
        self.toc
            .audio_sectors(number)
            .map(|sectors| Duration::from_nanos(u64::from(sectors) * 1_000_000_000 / 75))
    }
}

#[derive(Clone)]
pub enum DriveState {
    Empty,
    Unreadable,
    Audio(Arc<Disc>),
}

pub enum Event {
    Drive(char, Option<DriveState>),
    Scanned,
    Metadata(char, Arc<Disc>, Vec<DiscMetadata>),
    SaveFailed,
}

enum Request {
    Result(char, Weak<Disc>, Vec<DiscMetadata>),
    Remember(Toc, DiscMetadata),
    LookUpAgain(char),
    Stop,
}

struct Job {
    drive: char,
    disc: Weak<Disc>,
    text: Option<CdText>,
}

pub struct CdService {
    requests: mpsc::Sender<Request>,
    library: Arc<Mutex<Option<Arc<LibraryIndex>>>>,
    events: mpsc::Receiver<Event>,
    worker: Option<JoinHandle<()>>,
}

impl CdService {
    pub fn spawn(
        drives: impl Drives,
        dir: Option<PathBuf>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> io::Result<Self> {
        Self::start(drives, dir, wake, POLL_INTERVAL)
    }

    pub(crate) fn start(
        drives: impl Drives,
        dir: Option<PathBuf>,
        wake: Arc<dyn Fn() + Send + Sync>,
        interval: Duration,
    ) -> io::Result<Self> {
        let (requests, incoming) = mpsc::channel();
        let (events, results) = mpsc::channel();
        let report = move |event| {
            if events.send(event).is_ok() {
                wake();
            }
        };
        let reply = requests.clone();
        let library = Arc::new(Mutex::new(None));
        let current_library = Arc::clone(&library);
        let worker = thread::Builder::new()
            .name("gz-cd-drive".into())
            .spawn(move || {
                let (jobs, pending) = mpsc::channel();
                // 通信が長引いても終了を待たせないよう、このスレッドの終わりは待たない。
                if let Some(dir) = dir.clone() {
                    let _ = thread::Builder::new()
                        .name("gz-cd-metadata".into())
                        .spawn(move || {
                            while let Ok(job) = pending.recv() {
                                let Job { drive, disc, text } = job;
                                if let Some(current) = disc.upgrade() {
                                    let index =
                                        current_library.lock().ok().and_then(|index| index.clone());
                                    let candidates =
                                        lookup(&current.toc, text.as_ref(), index.as_deref(), &dir);
                                    if reply
                                        .send(Request::Result(drive, disc, candidates))
                                        .is_err()
                                    {
                                        break;
                                    }
                                }
                            }
                        });
                } else {
                    // 照会できないことを送信の失敗で知らせる。
                    drop(pending);
                }
                let mut states = BTreeMap::new();
                let mut next = Instant::now();
                let mut initial = true;
                loop {
                    if Instant::now() >= next {
                        scan(&drives, &mut states, &jobs, &report);
                        if initial {
                            report(Event::Scanned);
                            initial = false;
                        }
                        next = Instant::now() + interval;
                    }
                    match incoming.recv_timeout(next.saturating_duration_since(Instant::now())) {
                        Ok(Request::Remember(toc, choice)) => {
                            if dir.as_ref().is_some_and(|dir| {
                                metadata::remember_choice(&toc, &choice, dir).is_err()
                            }) {
                                report(Event::SaveFailed);
                            }
                        }
                        Ok(Request::LookUpAgain(drive)) => {
                            if let Some(DriveState::Audio(disc)) = states.get(&drive)
                                && jobs
                                    .send(Job {
                                        drive,
                                        disc: Arc::downgrade(disc),
                                        text: None,
                                    })
                                    .is_err()
                            {
                                report(Event::Metadata(drive, Arc::clone(disc), Vec::new()));
                            }
                        }
                        Ok(Request::Result(drive, disc, candidates)) => {
                            if let Some(DriveState::Audio(current)) = states.get(&drive)
                                && disc.ptr_eq(&Arc::downgrade(current))
                            {
                                report(Event::Metadata(drive, Arc::clone(current), candidates));
                            }
                        }
                        Ok(Request::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                    }
                }
            })?;
        Ok(Self {
            requests,
            library,
            events: results,
            worker: Some(worker),
        })
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    pub fn set_library(&self, index: Arc<LibraryIndex>) {
        if let Ok(mut current) = self.library.lock() {
            *current = Some(index);
        }
    }

    /// 曲名が見つからなかった CD を、もう一度調べる。
    pub fn look_up_again(&self, drive: char) {
        let _ = self.requests.send(Request::LookUpAgain(drive));
    }

    pub fn remember(&self, disc: &Disc, choice: DiscMetadata) {
        let _ = self
            .requests
            .send(Request::Remember(disc.toc.clone(), choice));
    }
}

impl Drop for CdService {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn lookup(
    toc: &Toc,
    text: Option<&CdText>,
    index: Option<&LibraryIndex>,
    dir: &Path,
) -> Vec<DiscMetadata> {
    let tracks = index.map(|index| {
        index
            .albums()
            .iter()
            .flat_map(|album| &album.track_ids)
            .filter_map(|&id| Some((id, index.track(id)?)))
            .collect()
    });
    let library = index
        .zip(tracks.as_ref())
        .map(|(index, tracks)| (index.albums(), tracks));
    metadata::lookup(toc, text, library, dir).candidates
}

fn scan(
    drives: &impl Drives,
    states: &mut BTreeMap<char, DriveState>,
    jobs: &mpsc::Sender<Job>,
    report: &impl Fn(Event),
) {
    let letters = drives.list();
    states.retain(|drive, _| {
        let connected = letters.contains(drive);
        if !connected {
            report(Event::Drive(*drive, None));
        }
        connected
    });
    for drive in letters {
        let old = states.get(&drive);
        let mut lookup = None;
        let state = if !drives.present(drive) {
            if matches!(old, Some(DriveState::Empty)) {
                continue;
            }
            DriveState::Empty
        } else if matches!(old, Some(DriveState::Audio(_))) {
            // 入れ替えの間は必ず空になる。再生中の読み取りを目次の再読み込みで妨げない。
            continue;
        } else {
            match drives.toc(drive) {
                Ok(toc)
                    if toc
                        .tracks
                        .iter()
                        .any(|track| toc.audio_sectors(track.number).is_some()) =>
                {
                    let disc = Arc::new(Disc {
                        id: metadata::disc_id(&toc),
                        toc,
                    });
                    lookup = Some((Arc::downgrade(&disc), drives.text(drive)));
                    DriveState::Audio(disc)
                }
                _ if matches!(old, Some(DriveState::Unreadable)) => continue,
                _ => DriveState::Unreadable,
            }
        };
        states.insert(drive, state.clone());
        report(Event::Drive(drive, Some(state)));
        if let Some((disc, text)) = lookup
            && let Err(error) = jobs.send(Job { drive, disc, text })
            && let Some(disc) = error.0.disc.upgrade()
        {
            report(Event::Metadata(drive, disc, Vec::new()));
        }
    }
}
