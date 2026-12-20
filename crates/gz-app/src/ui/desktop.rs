//! ファイル選択とエクスプローラーの起動を別スレッドで行う。

use std::path::PathBuf;
use std::sync::mpsc;
use std::thread;

use eframe::egui;

pub enum DesktopEvent {
    LibrarySelected(Option<PathBuf>),
    RevealFailed,
}

pub struct Desktop {
    results: mpsc::Receiver<DesktopEvent>,
    outgoing: mpsc::Sender<DesktopEvent>,
    dialog_open: bool,
}

impl Desktop {
    pub fn new() -> Self {
        let (outgoing, results) = mpsc::channel();
        Self {
            results,
            outgoing,
            dialog_open: false,
        }
    }

    pub fn try_recv(&mut self) -> Option<DesktopEvent> {
        let event = self.results.try_recv().ok()?;
        if matches!(event, DesktopEvent::LibrarySelected(_)) {
            self.dialog_open = false;
        }
        Some(event)
    }

    pub fn pick_library(&mut self, ctx: &egui::Context, directory: Option<PathBuf>) -> bool {
        if self.dialog_open {
            return true;
        }
        let outgoing = self.outgoing.clone();
        let wake = ctx.clone();
        self.dialog_open = thread::Builder::new()
            .name("gz-file-dialog".into())
            .spawn(move || {
                let mut dialog = rfd::FileDialog::new()
                    .set_title("iTunes のライブラリを選ぶ")
                    .add_filter("ライブラリ XML", &["xml"]);
                if let Some(dir) = directory {
                    dialog = dialog.set_directory(dir);
                }
                let _ = outgoing.send(DesktopEvent::LibrarySelected(dialog.pick_file()));
                wake.request_repaint();
            })
            .is_ok();
        self.dialog_open
    }

    pub fn reveal(&self, ctx: &egui::Context, path: PathBuf) -> bool {
        let outgoing = self.outgoing.clone();
        let wake = ctx.clone();
        thread::Builder::new()
            .name("gz-reveal-track".into())
            .spawn(move || {
                if !reveal_file(path) {
                    let _ = outgoing.send(DesktopEvent::RevealFailed);
                    wake.request_repaint();
                }
            })
            .is_ok()
    }
}

#[cfg(windows)]
fn reveal_file(path: PathBuf) -> bool {
    use std::ffi::OsString;
    use std::os::windows::process::CommandExt;

    let Some(root) = std::env::var_os("SystemRoot") else {
        return false;
    };
    if path.to_string_lossy().contains('"') {
        return false;
    }
    let mut argument = OsString::from("/select,\"");
    argument.push(path.as_os_str());
    argument.push("\"");
    std::process::Command::new(PathBuf::from(root).join("explorer.exe"))
        .raw_arg(argument)
        .spawn()
        .is_ok()
}

#[cfg(not(windows))]
fn reveal_file(_path: PathBuf) -> bool {
    false
}
