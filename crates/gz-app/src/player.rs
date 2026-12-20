//! 再生エンジンのイベントとキューの位置を対応付ける。

use std::collections::{HashSet, hash_map::RandomState};
use std::hash::BuildHasher;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gz_audio::{
    Command, Engine, Event, ItemId, PlayQueue, PlayState, PrevAction, RepeatMode, SourceSpec,
    Status,
};
use gz_library::LibraryIndex;
use serde::{Deserialize, Serialize};

/// ライブラリ曲は、従来の state.json と同じ文字列で保存する。
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PlayItem {
    Library(String),
}

impl PlayItem {
    pub fn can_queue(index: &LibraryIndex, track: &gz_library::Track) -> bool {
        track.playable
            && track.location.is_some()
            && index
                .track_by_pid(&track.persistent_id)
                .is_some_and(|item| item.id == track.id)
    }

    pub fn track<'a>(&self, index: &'a LibraryIndex) -> Option<&'a gz_library::Track> {
        match self {
            Self::Library(id) => index.track_by_pid(id),
        }
    }

    fn path(&self, index: &LibraryIndex) -> Option<PathBuf> {
        let track = self.track(index)?;
        track.location.clone().filter(|_| track.playable)
    }
}

pub trait PlaybackEngine {
    fn send(&self, command: Command);
    fn try_recv(&self) -> Option<Event>;
    fn status(&self) -> Status;
}

impl PlaybackEngine for Engine {
    fn send(&self, command: Command) {
        self.send(command);
    }

    fn try_recv(&self) -> Option<Event> {
        self.try_recv()
    }

    fn status(&self) -> Status {
        self.status()
    }
}

struct Active {
    id: ItemId,
    started: bool,
    replaced_next: bool,
}

struct Reservation {
    id: ItemId,
    item: PlayItem,
    path: PathBuf,
    failed: bool,
}

pub struct Player<E = Engine> {
    engine: Option<E>,
    index: Option<Arc<LibraryIndex>>,
    queue: PlayQueue<PlayItem>,
    state: PlayState,
    position: Duration,
    duration: Option<Duration>,
    volume: f32,
    unmuted_volume: f32,
    serial: ItemId,
    active: Option<Active>,
    next: Option<Reservation>,
    failed: HashSet<PlayItem>,
    revision: u64,
    notice: Option<&'static str>,
}

impl<E: PlaybackEngine> Player<E> {
    pub fn new(
        engine: Option<E>,
        queue: PlayQueue<PlayItem>,
        volume: f32,
        position_ms: u64,
    ) -> Self {
        let player = Self {
            engine,
            index: None,
            queue,
            state: PlayState::Stopped,
            position: Duration::from_millis(position_ms),
            duration: None,
            volume,
            unmuted_volume: if volume > 0.0 { volume } else { 0.8 },
            serial: 0,
            active: None,
            next: None,
            failed: HashSet::new(),
            revision: 0,
            notice: None,
        };
        player.send(Command::SetVolume(volume));
        player
    }

    pub fn queue(&self) -> &PlayQueue<PlayItem> {
        &self.queue
    }

    pub fn active_id(&self) -> Option<ItemId> {
        self.active.as_ref().map(|active| active.id)
    }

    pub fn library_ready(&self) -> bool {
        self.index.is_some() && self.engine.is_some()
    }

    pub fn state(&self) -> PlayState {
        self.state
    }

    pub fn position(&self) -> Duration {
        if self.state == PlayState::Playing
            && let Some(status) = self.active_status()
        {
            return status.position;
        }
        self.position
    }

    pub fn duration(&self) -> Option<Duration> {
        self.duration
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn take_notice(&mut self) -> Option<&'static str> {
        self.notice.take()
    }

    pub fn set_library(&mut self, index: Arc<LibraryIndex>) {
        let restore = self.index.is_none();
        let mut removed_current = false;
        for i in (0..self.queue.len()).rev() {
            if !self.queue.items()[i]
                .track(&index)
                .is_some_and(|track| track.playable && track.location.is_some())
            {
                removed_current |= self.queue.remove(i);
                self.changed();
            }
        }
        self.index = Some(index);
        if restore || removed_current {
            let position = if removed_current || self.queue.is_empty() {
                Duration::ZERO
            } else {
                self.position
            };
            let paused = restore || self.state != PlayState::Playing;
            self.failed.clear();
            self.load(position, paused);
        } else {
            self.reserve_next();
        }
    }

    pub fn play(&mut self, items: Vec<PlayItem>, start: usize, shuffle: bool) {
        if items.is_empty() {
            return;
        }
        self.queue.set_shuffle(shuffle, &mut shuffle_rng());
        self.queue.set_items(items, start, &mut shuffle_rng());
        self.failed.clear();
        self.load(Duration::ZERO, false);
    }

    pub fn append(&mut self, items: Vec<PlayItem>, play_next: bool) {
        if items.is_empty() {
            return;
        }
        if play_next && !self.queue.is_empty() {
            for item in items.into_iter().rev() {
                self.queue.play_next(item);
            }
        } else {
            for item in items {
                self.queue.push_back(item);
            }
        }
        self.changed();
        self.reserve_next();
    }

    pub fn toggle_play(&mut self) {
        match self.state {
            PlayState::Playing => {
                self.position = self.position();
                self.state = PlayState::Paused;
                self.send(Command::Pause);
                self.changed();
            }
            PlayState::Paused => {
                self.state = PlayState::Playing;
                self.send(Command::Play);
            }
            PlayState::Stopped if self.index.is_some() && !self.queue.is_empty() => {
                self.failed.clear();
                self.load(self.position, false);
            }
            PlayState::Stopped => {}
        }
    }

    pub fn next(&mut self) {
        if self.index.is_some() && self.queue.next_manual().is_some() {
            self.failed.clear();
            self.load(Duration::ZERO, false);
        }
    }

    pub fn previous(&mut self) {
        if self.index.is_none() {
            return;
        }
        match self.queue.prev(self.position()) {
            PrevAction::RestartCurrent if self.active.is_some() => self.seek(Duration::ZERO),
            PrevAction::Moved | PrevAction::RestartCurrent => {
                self.failed.clear();
                self.load(Duration::ZERO, false);
            }
            PrevAction::None => {}
        }
    }

    pub fn seek(&mut self, position: Duration) {
        if self.active.is_some() {
            let end = self.duration.or_else(|| {
                self.queue
                    .current()?
                    .track(self.index.as_deref()?)?
                    .duration_ms
                    .map(Duration::from_millis)
            });
            self.position = end.map_or(position, |end| position.min(end));
            self.send(Command::Seek(self.position));
            self.changed();
        }
    }

    pub fn seek_relative(&mut self, forward: bool) {
        let position = self.position();
        let step = Duration::from_secs(5);
        self.seek(if forward {
            position.saturating_add(step)
        } else {
            position.saturating_sub(step)
        });
    }

    pub fn set_volume(&mut self, volume: f32) {
        let volume = volume.clamp(0.0, 1.0);
        if self.volume == volume {
            return;
        }
        self.volume = volume;
        if volume > 0.0 {
            self.unmuted_volume = volume;
        }
        self.send(Command::SetVolume(volume));
        self.changed();
    }

    pub fn toggle_mute(&mut self) {
        self.set_volume(if self.volume == 0.0 {
            self.unmuted_volume
        } else {
            0.0
        });
    }

    pub fn toggle_shuffle(&mut self) {
        self.queue
            .set_shuffle(!self.queue.shuffle(), &mut shuffle_rng());
        self.changed();
        self.reserve_next();
    }

    pub fn cycle_repeat(&mut self) {
        self.queue.set_repeat(match self.queue.repeat() {
            RepeatMode::Off => RepeatMode::All,
            RepeatMode::All => RepeatMode::One,
            RepeatMode::One => RepeatMode::Off,
        });
        self.changed();
        self.reserve_next();
    }

    pub fn poll(&mut self) {
        let mut received = false;
        let mut finished = None;
        while let Some(event) = self.engine.as_ref().and_then(PlaybackEngine::try_recv) {
            received = true;
            if let Event::Finished { id } = event {
                if Some(id) == self.active_id() {
                    finished = Some(id);
                }
            } else {
                self.handle_event(event);
            }
        }
        // 次曲を開いている間に現在曲が終わると、同じ通知のまとまりで
        // Finished が次曲の Error より先に届くことがある。
        if finished.is_some() && finished == self.active_id() {
            self.finish_track();
        }
        self.sync_after_reservation_change();
        if let Some(status) = self.active_status()
            && self.state == PlayState::Playing
        {
            self.position = status.position;
        }
        if received {
            self.reserve_next();
        }
    }

    fn handle_event(&mut self, event: Event) {
        let active_id = self.active.as_ref().map(|active| active.id);
        let next_id = self.next.as_ref().map(|next| next.id);
        match event {
            Event::TrackStarted { id, duration } if Some(id) == active_id => {
                self.started(id, duration);
            }
            Event::TrackStarted { id, duration } if Some(id) == next_id => {
                self.queue.advance_auto();
                self.next = None;
                self.position = Duration::ZERO;
                self.started(id, duration);
                self.changed();
            }
            Event::Error { id: Some(id), .. } if Some(id) == active_id => {
                if self.state == PlayState::Paused
                    && !self.position.is_zero()
                    && self.active.as_ref().is_some_and(|active| !active.started)
                {
                    self.notice = Some("前回の位置を復元できないため、曲の先頭を開き直します");
                    self.load(Duration::ZERO, true);
                    return;
                }
                self.notice = Some("曲を再生できなかったためスキップしました");
                if let Some(item) = self.queue.current() {
                    self.failed.insert(item.clone());
                }
                if let Some(next) = self.next.take().filter(|next| next.failed) {
                    self.failed.insert(next.item);
                }
                self.advance_past_errors(self.state == PlayState::Paused);
            }
            Event::Error { id: Some(id), .. } if Some(id) == next_id => {
                if let Some(next) = &mut self.next {
                    next.failed = true;
                }
            }
            Event::Error { id: None, .. } => {
                self.notice = Some("再生エンジンでエラーが発生しました")
            }
            Event::DeviceLost => {
                self.notice = Some("音声出力を利用できません");
                // すでに次の Load が成功していれば、古い出力エラーで止めない。
                if self
                    .engine
                    .as_ref()
                    .is_some_and(|engine| engine.status().id.is_none())
                {
                    self.active = None;
                    self.next = None;
                    self.state = PlayState::Stopped;
                    self.changed();
                }
            }
            _ => {}
        }
    }

    fn finish_track(&mut self) {
        let paused = self.state == PlayState::Paused;
        if let Some(next) = self.next.take().filter(|next| next.failed) {
            self.notice = Some("次の曲を読み込めなかったためスキップしました");
            self.failed.insert(next.item);
            self.advance_past_errors(paused);
        } else if self.queue.advance_auto().is_some() {
            // 短い曲は予約の準備よりも先に終わることがある。
            self.load(Duration::ZERO, paused);
        } else {
            self.stop();
        }
    }

    fn sync_after_reservation_change(&mut self) {
        let Some(active) = self.active.as_ref().filter(|active| active.replaced_next) else {
            return;
        };
        let Some(engine) = &self.engine else { return };
        let status = engine.status();
        let crossed_boundary = match status.id {
            Some(id) => id > active.id && self.next.as_ref().is_none_or(|next| id < next.id),
            None => status.state == PlayState::Stopped,
        };
        if crossed_boundary {
            // 予約更新と同時に旧予約が鳴り始めた場合は、現在のキューの順序で読み直す。
            // 旧 ID のイベントではカーソルを進めない。
            self.finish_track();
        }
    }

    fn advance_past_errors(&mut self, paused: bool) {
        for _ in 0..self.queue.len() {
            let next = if self.queue.repeat() == RepeatMode::One {
                self.queue.next_manual()
            } else {
                self.queue.advance_auto()
            };
            match next {
                Some(item) if !self.failed.contains(item) => {
                    self.load(Duration::ZERO, paused);
                    return;
                }
                Some(_) => {}
                None => break,
            }
        }
        self.stop();
    }

    fn started(&mut self, id: ItemId, duration: Option<Duration>) {
        self.active = Some(Active {
            id,
            started: true,
            replaced_next: false,
        });
        self.duration = duration;
        if let Some(end) = duration {
            self.position = self.position.min(end);
        }
        self.failed.clear();
    }

    fn load(&mut self, position: Duration, paused: bool) {
        self.next = None;
        self.active = None;
        self.duration = None;
        self.position = position;
        self.state = PlayState::Stopped;
        if let Some(path) = self
            .queue
            .current()
            .and_then(|item| item.path(self.index.as_deref()?))
            && self.engine.is_some()
        {
            let id = self.new_id();
            self.active = Some(Active {
                id,
                started: false,
                replaced_next: false,
            });
            self.state = if paused {
                PlayState::Paused
            } else {
                PlayState::Playing
            };
            self.send(Command::Load {
                id,
                source: SourceSpec::File(path),
                start_at: position,
                paused,
            });
        } else {
            self.send(Command::Stop);
        }
        self.changed();
    }

    fn reserve_next(&mut self) {
        if !self.active.as_ref().is_some_and(|active| active.started) {
            return;
        }
        let candidate = self
            .queue
            .peek_auto()
            .and_then(|item| Some((item, item.path(self.index.as_deref()?)?)));
        if let Some((item, path)) = candidate {
            if self
                .next
                .as_ref()
                .is_some_and(|next| &next.item == item && next.path == path)
            {
                return;
            }
            let item = item.clone();
            let id = self.new_id();
            let old = self.next.replace(Reservation {
                id,
                item,
                path: path.clone(),
                failed: false,
            });
            self.mark_replaced(old);
            self.send(Command::SetNext(Some((id, SourceSpec::File(path)))));
        } else if let Some(old) = self.next.take() {
            self.mark_replaced(Some(old));
            self.send(Command::SetNext(None));
        }
    }

    fn mark_replaced(&mut self, old: Option<Reservation>) {
        if let Some(active) = &mut self.active
            && old.is_some_and(|next| !next.failed)
        {
            active.replaced_next = true;
        }
    }

    fn stop(&mut self) {
        self.active = None;
        self.next = None;
        self.position = Duration::ZERO;
        self.duration = None;
        self.state = PlayState::Stopped;
        self.send(Command::Stop);
        self.changed();
    }

    fn active_status(&self) -> Option<Status> {
        let active = self.active.as_ref()?;
        let status = self.engine.as_ref()?.status();
        (status.id == Some(active.id)).then_some(status)
    }

    fn changed(&mut self) {
        self.revision += 1;
    }

    fn new_id(&mut self) -> ItemId {
        self.serial += 1;
        self.serial
    }

    fn send(&self, command: Command) {
        if let Some(engine) = &self.engine {
            engine.send(command);
        }
    }
}

#[cfg(test)]
mod tests;

fn shuffle_rng() -> impl FnMut(usize) -> usize {
    let random = RandomState::new();
    let mut n = 0_u64;
    move |upper| {
        n += 1;
        (random.hash_one(n) % upper as u64) as usize
    }
}

pub fn random_track(count: usize) -> usize {
    if count == 0 { 0 } else { shuffle_rng()(count) }
}
