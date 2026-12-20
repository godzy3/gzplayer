//! iTunes Music Library XML の変更検知（ポーリング）
//!
//! notify などの外部クレートは使わず、更新日時とサイズのポーリングで実現する。
//! 対象は 1 ファイルだけで、共有フォルダでも確実に動くため。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// ファイルの状態（更新日時とサイズ）。無ければ None として扱う
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint {
    pub modified: SystemTime,
    pub len: u64,
}

/// ファイルの現在の状態を取得する。存在しなければ None
pub fn fingerprint(path: &Path) -> Option<Fingerprint> {
    let meta = std::fs::metadata(path).ok()?;
    Some(Fingerprint {
        modified: meta.modified().ok()?,
        len: meta.len(),
    })
}

/// 変更をまとめる純粋なロジック。
/// iTunes は XML を何度かに分けて書くので、最後の変化から quiet 以上たってから 1 回だけ知らせる。
pub struct Debouncer {
    /// 最後に通知した（または初期の）状態
    baseline: Option<Fingerprint>,
    /// 直前に観測した状態
    last_observed: Option<Fingerprint>,
    /// 最後の変化時刻。None は落ち着いていることを表す
    last_change_at: Option<Instant>,
    /// 変化から確定までの静穏期間
    quiet: Duration,
}

impl Debouncer {
    /// 初期状態を指定して作成する
    pub fn new(initial: Option<Fingerprint>, quiet: Duration) -> Self {
        Self {
            baseline: initial,
            last_observed: initial,
            last_change_at: None,
            quiet,
        }
    }

    /// 今の状態を渡す。変更が落ち着いたら true を 1 回だけ返す。
    ///
    /// - ファイルが一時的に消えている（None）間は知らせない。戻ってきて落ち着いたら知らせる
    /// - 変化したあと、最後に知らせた（または最初の）状態とまったく同じに戻ったら知らせない
    pub fn observe(&mut self, current: Option<Fingerprint>, now: Instant) -> bool {
        if current != self.last_observed {
            self.last_observed = current;
            self.last_change_at = Some(now);
            return false;
        }
        if let Some(last) = self.last_change_at
            && now.saturating_duration_since(last) >= self.quiet
        {
            self.last_change_at = None;
            if current.is_some() && current != self.baseline {
                self.baseline = current;
                return true;
            }
        }
        false
    }
}

/// 別スレッドで監視する。drop で止まって join する（待たされるのは最大でも 100ms 程度にする）
pub struct LibraryWatcher {
    handle: Option<thread::JoinHandle<()>>,
    stop: Option<mpsc::Sender<()>>,
}

impl LibraryWatcher {
    /// ポーリング間隔
    pub const POLL: Duration = Duration::from_secs(1);
    /// 変化確定までの静穏期間
    pub const QUIET: Duration = Duration::from_secs(2);

    /// initial は呼び出し側がライブラリを読み込む直前に取った fingerprint
    /// （読み込み中の変更を取りこぼさないため）
    pub fn spawn(
        path: PathBuf,
        initial: Option<Fingerprint>,
        on_change: Box<dyn FnMut() + Send>,
    ) -> std::io::Result<Self> {
        let (stop_tx, stop_rx) = mpsc::channel::<()>();
        let handle = thread::Builder::new()
            .name("gz-library-watcher".to_owned())
            .spawn(move || {
                let mut debouncer = Debouncer::new(initial, Self::QUIET);
                let mut on_change = on_change;
                loop {
                    let fp = fingerprint(&path);
                    if debouncer.observe(fp, Instant::now()) {
                        on_change();
                    }
                    match stop_rx.recv_timeout(Self::POLL) {
                        Ok(()) | Err(RecvTimeoutError::Disconnected) => break,
                        Err(RecvTimeoutError::Timeout) => {}
                    }
                }
            })?;
        Ok(Self {
            handle: Some(handle),
            stop: Some(stop_tx),
        })
    }
}

impl Drop for LibraryWatcher {
    fn drop(&mut self) {
        // Sender を drop するとチャネルが切断され、recv_timeout が即座に Disconnected を返す
        self.stop.take();
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(modified_secs: u64, len: u64) -> Fingerprint {
        Fingerprint {
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(modified_secs),
            len,
        }
    }

    const Q: Duration = Duration::from_secs(2);

    #[test]
    fn no_change_never_notifies() {
        let a = fp(100, 1000);
        let mut d = Debouncer::new(Some(a), Q);
        let t = Instant::now();
        assert!(!d.observe(Some(a), t));
        assert!(!d.observe(Some(a), t + Duration::from_secs(5)));
        assert!(!d.observe(Some(a), t + Duration::from_secs(10)));
    }

    #[test]
    fn single_change_notifies_once() {
        let a = fp(100, 1000);
        let b = fp(200, 2000);
        let mut d = Debouncer::new(Some(a), Q);
        let t = Instant::now();
        assert!(!d.observe(Some(a), t));
        assert!(!d.observe(Some(b), t + Duration::from_secs(1)));
        assert!(!d.observe(Some(b), t + Duration::from_secs(2)));
        assert!(d.observe(Some(b), t + Duration::from_secs(3)));
        assert!(!d.observe(Some(b), t + Duration::from_secs(4)));
    }

    #[test]
    fn continuous_changes_count_from_last() {
        let a = fp(100, 1000);
        let b = fp(200, 2000);
        let c = fp(300, 3000);
        let mut d = Debouncer::new(Some(a), Q);
        let t = Instant::now();
        assert!(!d.observe(Some(a), t));
        assert!(!d.observe(Some(b), t + Duration::from_secs(1)));
        assert!(!d.observe(Some(c), t + Duration::from_secs(2)));
        assert!(!d.observe(Some(c), t + Duration::from_secs(3)));
        assert!(d.observe(Some(c), t + Duration::from_secs(4)));
        assert!(!d.observe(Some(c), t + Duration::from_secs(5)));
    }

    #[test]
    fn disappear_and_return_same() {
        let a = fp(100, 1000);
        let mut d = Debouncer::new(Some(a), Q);
        let t = Instant::now();
        assert!(!d.observe(Some(a), t));
        assert!(!d.observe(None, t + Duration::from_secs(1)));
        assert!(!d.observe(None, t + Duration::from_secs(3)));
        assert!(!d.observe(Some(a), t + Duration::from_secs(4)));
        assert!(!d.observe(Some(a), t + Duration::from_secs(6)));
    }

    #[test]
    fn disappear_and_return_different() {
        let a = fp(100, 1000);
        let b = fp(200, 2000);
        let mut d = Debouncer::new(Some(a), Q);
        let t = Instant::now();
        assert!(!d.observe(Some(a), t));
        assert!(!d.observe(None, t + Duration::from_secs(1)));
        assert!(!d.observe(Some(b), t + Duration::from_secs(3)));
        assert!(d.observe(Some(b), t + Duration::from_secs(5)));
    }

    #[test]
    fn return_to_same_state() {
        let a = fp(100, 1000);
        let b = fp(200, 2000);
        let mut d = Debouncer::new(Some(a), Q);
        let t = Instant::now();
        assert!(!d.observe(Some(a), t));
        assert!(!d.observe(Some(b), t + Duration::from_secs(1)));
        assert!(!d.observe(Some(a), t + Duration::from_secs(2)));
        assert!(!d.observe(Some(a), t + Duration::from_secs(4)));
    }

    #[test]
    fn next_change_after_notify() {
        let a = fp(100, 1000);
        let b = fp(200, 2000);
        let c = fp(300, 3000);
        let mut d = Debouncer::new(Some(a), Q);
        let t = Instant::now();
        assert!(!d.observe(Some(a), t));
        assert!(!d.observe(Some(b), t + Duration::from_secs(1)));
        assert!(d.observe(Some(b), t + Duration::from_secs(3)));
        assert!(!d.observe(Some(c), t + Duration::from_secs(4)));
        assert!(d.observe(Some(c), t + Duration::from_secs(6)));
    }

    #[test]
    fn stays_none_never_notifies() {
        let a = fp(100, 1000);
        let mut d = Debouncer::new(Some(a), Q);
        let t = Instant::now();
        assert!(!d.observe(Some(a), t));
        assert!(!d.observe(None, t + Duration::from_secs(1)));
        assert!(!d.observe(None, t + Duration::from_secs(3)));
        assert!(!d.observe(None, t + Duration::from_secs(5)));
    }

    #[test]
    fn watcher_drop_quickly() {
        let path = std::env::temp_dir().join("gzplayer_watcher_test_nonexistent.xml");
        let watcher =
            LibraryWatcher::spawn(path, None, Box::new(|| {})).expect("spawn は成功するはず");
        let start = Instant::now();
        drop(watcher);
        assert!(start.elapsed() < Duration::from_secs(1), "drop が遅すぎる");
    }
}
