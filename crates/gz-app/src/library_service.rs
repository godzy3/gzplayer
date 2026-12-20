//! XML の読み込みと変更監視を UI スレッドから切り離す。

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;

use gz_library::itunes_xml::{LibraryError, default_library_path, load_library};
use gz_library::storage::load_or_default;
use gz_library::watcher::{LibraryWatcher, fingerprint};
use gz_library::{AlbumOverrides, LibraryIndex};

type Wake = Arc<dyn Fn() + Send + Sync>;

enum Request {
    Read(u64, Option<PathBuf>),
    Changed(u64),
    Stop,
}

pub enum LibraryEvent {
    Loaded(Arc<LibraryIndex>),
    Missing,
    ReadFailed,
    WatchFailed,
}

pub struct LibraryService {
    requests: mpsc::Sender<Request>,
    results: mpsc::Receiver<(u64, LibraryEvent)>,
    generation: u64,
}

impl LibraryService {
    pub fn spawn(dir: Option<PathBuf>, wake: Wake) -> io::Result<Self> {
        let (requests, incoming) = mpsc::channel();
        let (outgoing, results) = mpsc::channel();
        let changes = requests.clone();
        thread::Builder::new()
            .name("gz-library-service".into())
            .spawn(move || {
                let mut path = None;
                let mut watcher = None;
                let mut generation = 0;
                while let Ok(request) = incoming.recv() {
                    match request {
                        Request::Read(id, selected) => {
                            generation = id;
                            path = selected.or_else(default_library_path);
                        }
                        Request::Changed(id) if id == generation => {}
                        Request::Changed(_) => continue,
                        Request::Stop => break,
                    }

                    let Some(file) = path.as_deref() else {
                        watcher = None;
                        if outgoing.send((generation, LibraryEvent::Missing)).is_err() {
                            break;
                        }
                        wake();
                        continue;
                    };
                    drop(watcher.take());
                    let overrides = dir.as_ref().map_or_else(AlbumOverrides::default, |dir| {
                        load_or_default(&dir.join("album_overrides.json"))
                    });
                    let initial = fingerprint(file);
                    let event = read(file, &overrides);
                    if outgoing.send((generation, event)).is_err() {
                        break;
                    }
                    wake();

                    // 読み込み直前の状態から監視し、読み込み中の変更も次回に拾う。
                    let changes = changes.clone();
                    let id = generation;
                    match LibraryWatcher::spawn(
                        file.to_owned(),
                        initial,
                        Box::new(move || {
                            let _ = changes.send(Request::Changed(id));
                        }),
                    ) {
                        Ok(new_watcher) => watcher = Some(new_watcher),
                        Err(_) => {
                            let _ = outgoing.send((generation, LibraryEvent::WatchFailed));
                            wake();
                        }
                    }
                }
            })?;
        Ok(Self {
            requests,
            results,
            generation: 0,
        })
    }

    pub fn read(&mut self, path: Option<PathBuf>) {
        self.generation += 1;
        let _ = self.requests.send(Request::Read(self.generation, path));
    }

    pub fn try_recv(&self) -> Option<LibraryEvent> {
        while let Ok((id, event)) = self.results.try_recv() {
            if id == self.generation {
                return Some(event);
            }
        }
        None
    }
}

impl Drop for LibraryService {
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
    }
}

fn read(path: &Path, overrides: &AlbumOverrides) -> LibraryEvent {
    match load_library(path) {
        Ok(library) => LibraryEvent::Loaded(Arc::new(LibraryIndex::build(library, overrides))),
        Err(LibraryError::Io(error)) if error.kind() == ErrorKind::NotFound => {
            LibraryEvent::Missing
        }
        Err(_) => LibraryEvent::ReadFailed,
    }
}
