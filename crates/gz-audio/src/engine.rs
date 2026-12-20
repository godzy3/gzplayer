//! 専用スレッドで音源を開き、現在曲と予約した次曲を再生する。

use std::fs::File;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rodio::cpal::ErrorKind;
use rodio::source::{SeekError, TrackPosition, UniformSourceIterator};
use rodio::{
    ChannelCount, Decoder, DeviceSinkBuilder, MixerDeviceSink, Sample, SampleRate, Source,
};

use crate::spectrum::{Capture, Ring, SPECTRUM_SAMPLES};

const UPDATE_INTERVAL: Duration = Duration::from_millis(15);

pub type ItemId = u64;
type Sound = Box<dyn Source + Send>;
type SourceFactory = Box<dyn FnOnce() -> Result<Sound, String> + Send>;
type Waker = Box<dyn Fn() + Send>;

pub enum SourceSpec {
    File(PathBuf),
    /// エンジンのスレッドで開く任意の音源。
    Custom(SourceFactory),
}

pub enum Command {
    /// 予約を解除し、指定位置から曲を開く。
    Load {
        id: ItemId,
        source: SourceSpec,
        start_at: Duration,
        paused: bool,
    },
    /// 現在曲の直後に鳴らす曲を予約する。None で予約を解除する。
    SetNext(Option<(ItemId, SourceSpec)>),
    Play,
    Pause,
    Stop,
    Seek(Duration),
    /// 0.0 から 1.0 までの音量。
    SetVolume(f32),
    Shutdown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayState {
    Stopped,
    Playing,
    Paused,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Event {
    /// Load で曲が開いたか、予約曲に切り替わった。
    TrackStarted {
        id: ItemId,
        duration: Option<Duration>,
    },
    /// 現在曲が最後まで再生され、予約曲がなかった。
    Finished {
        id: ItemId,
    },
    Error {
        id: Option<ItemId>,
        message: String,
    },
    StateChanged(PlayState),
    DeviceLost,
}

#[derive(Clone, Debug)]
pub struct Status {
    pub id: Option<ItemId>,
    pub state: PlayState,
    pub position: Duration,
    pub duration: Option<Duration>,
    pub volume: f32,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("再生スレッドを起動できません: {0}")]
    Spawn(#[source] std::io::Error),
}

enum Message {
    Command(Command),
    SetWaker(Waker),
}

pub struct Engine {
    commands: Sender<Message>,
    events: Receiver<Event>,
    status: Arc<Mutex<Status>>,
    spectrum: Arc<Ring>,
    thread: Option<JoinHandle<()>>,
}

impl Engine {
    /// 再生スレッドを起動する。出力が開けない場合は DeviceLost を通知し、Load を待つ。
    pub fn spawn() -> Result<Self, EngineError> {
        let (commands, incoming) = mpsc::channel();
        let (outgoing, events) = mpsc::channel();
        let playback = Playback::new();
        let spectrum = playback.capture.reader();
        let status = Arc::new(Mutex::new(playback.status()));
        let mut worker = Worker {
            playback: Arc::new(Mutex::new(playback)),
            output: None,
            events: outgoing,
            status: Arc::clone(&status),
            waker: None,
            missed_wake: false,
        };
        let thread = thread::Builder::new()
            .name("gz-audio".into())
            .spawn(move || worker.run(incoming))
            .map_err(EngineError::Spawn)?;
        Ok(Self {
            commands,
            events,
            status,
            spectrum,
            thread: Some(thread),
        })
    }

    pub fn send(&self, cmd: Command) {
        let _ = self.commands.send(Message::Command(cmd));
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.try_recv().ok()
    }

    /// 出力側のロックを取らず、最後に公開された状態を返す。
    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    /// 現在曲の新しいサンプルが揃っていればコピーし、そのサンプリング周波数を返す。
    pub fn spectrum(&self, id: ItemId, samples: &mut [f32; SPECTRUM_SAMPLES]) -> Option<u32> {
        self.spectrum.read(id, samples)
    }

    /// イベントの送信後に、再生スレッドから呼ぶ関数を登録する。
    pub fn set_waker(&self, f: Waker) {
        let _ = self.commands.send(Message::SetWaker(f));
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.send(Command::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct Worker {
    playback: Arc<Mutex<Playback>>,
    output: Option<Output>,
    events: Sender<Event>,
    status: Arc<Mutex<Status>>,
    waker: Option<Waker>,
    missed_wake: bool,
}

impl Worker {
    fn run(&mut self, incoming: Receiver<Message>) {
        self.open_output();
        loop {
            self.check_output();
            self.publish();
            match incoming.recv_timeout(UPDATE_INTERVAL) {
                Ok(Message::Command(Command::Shutdown)) | Err(RecvTimeoutError::Disconnected) => {
                    break;
                }
                Ok(Message::Command(command)) => {
                    self.check_output();
                    self.command(command);
                }
                Ok(Message::SetWaker(waker)) => {
                    if std::mem::take(&mut self.missed_wake) {
                        waker();
                    }
                    self.waker = Some(waker);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
        lock(&self.playback).stop();
        self.output = None;
        self.publish();
    }

    fn open_output(&mut self) {
        self.output = Output::open(Arc::clone(&self.playback)).ok();
        if self.output.is_none() {
            lock(&self.playback).events.push(Event::DeviceLost);
        }
    }

    fn check_output(&mut self) {
        if self
            .output
            .as_ref()
            .is_some_and(|output| output.lost.load(Ordering::Acquire))
        {
            lock(&self.playback).device_lost();
            self.output = None;
        }
    }

    fn publish(&mut self) {
        let (status, events) = {
            let mut playback = lock(&self.playback);
            (playback.status(), std::mem::take(&mut playback.events))
        };
        *lock(&self.status) = status;
        for event in events {
            if self.events.send(event).is_ok() {
                if let Some(waker) = &self.waker {
                    waker();
                } else {
                    self.missed_wake = true;
                }
            }
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Load {
                id,
                source,
                start_at,
                paused,
            } => {
                lock(&self.playback).clear_tracks();
                if self.output.is_none() {
                    self.open_output();
                }
                if let Some(output) = &self.output {
                    let track = Track::open(id, source, start_at, output.format);
                    lock(&self.playback).load(id, track, paused);
                }
            }
            Command::SetNext(request) => {
                let has_current = {
                    let mut playback = lock(&self.playback);
                    playback.next = None;
                    playback.current.is_some()
                };
                if has_current
                    && let Some((id, source)) = request
                    && let Some(output) = &self.output
                {
                    let track = Track::open(id, source, Duration::ZERO, output.format);
                    lock(&self.playback).set_next(id, track);
                }
            }
            Command::Play => lock(&self.playback).set_active_state(PlayState::Playing),
            Command::Pause => lock(&self.playback).set_active_state(PlayState::Paused),
            Command::Stop => lock(&self.playback).stop(),
            Command::Seek(position) => lock(&self.playback).seek(position),
            Command::SetVolume(volume) => lock(&self.playback).set_volume(volume),
            Command::Shutdown => {}
        }
    }
}

#[derive(Clone, Copy)]
struct Format {
    channels: ChannelCount,
    sample_rate: SampleRate,
}

struct Output {
    _sink: MixerDeviceSink,
    format: Format,
    lost: Arc<AtomicBool>,
}

impl Output {
    fn open(playback: Arc<Mutex<Playback>>) -> Result<Self, rodio::DeviceSinkError> {
        let lost = Arc::new(AtomicBool::new(false));
        let report_loss = Arc::clone(&lost);
        let mut sink = DeviceSinkBuilder::from_default_device()?
            .with_error_callback(move |error| {
                if is_fatal(error.kind()) {
                    report_loss.store(true, Ordering::Release);
                }
            })
            .open_stream()?;
        sink.log_on_drop(false);
        let format = Format {
            channels: sink.config().channel_count(),
            sample_rate: sink.config().sample_rate(),
        };
        sink.mixer().add(OutputSource::new(playback, format));
        Ok(Self {
            _sink: sink,
            format,
            lost,
        })
    }
}

/// 出力を開き直すまで鳴らせないエラーか。一時的な音切れや、既定の出力先の切り替えへの
/// 自動追従も同じコールバックに届くので、それらでは止めない。
fn is_fatal(kind: ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::Xrun
            | ErrorKind::DeviceChanged
            | ErrorKind::RealtimeDenied
            | ErrorKind::DeviceBusy
    )
}

/// 出力形式を固定し、停止・一時停止でもミキサーから外れないようにする。
struct OutputSource {
    playback: Arc<Mutex<Playback>>,
    format: Format,
    frame: Vec<Sample>,
    channel: usize,
}

impl OutputSource {
    fn new(playback: Arc<Mutex<Playback>>, format: Format) -> Self {
        let channels = usize::from(format.channels.get());
        Self {
            playback,
            format,
            frame: vec![0.0; channels],
            channel: channels,
        }
    }
}

impl Iterator for OutputSource {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        if self.channel == self.frame.len() {
            lock(&self.playback).render_frame(&mut self.frame);
            self.channel = 0;
        }
        let sample = self.frame[self.channel];
        self.channel += 1;
        Some(sample)
    }
}

impl Source for OutputSource {
    fn current_span_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> ChannelCount {
        self.format.channels
    }

    fn sample_rate(&self) -> SampleRate {
        self.format.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        None
    }
}

/// デバイスを開かずに操作できる、現在曲と予約曲の状態。
struct Playback {
    current: Option<Track>,
    next: Option<Track>,
    state: PlayState,
    volume: f32,
    gain: f32,
    events: Vec<Event>,
    capture: Capture,
}

impl Playback {
    fn new() -> Self {
        Self {
            current: None,
            next: None,
            state: PlayState::Stopped,
            volume: 1.0,
            gain: 1.0,
            events: Vec::new(),
            capture: Capture::default(),
        }
    }

    fn status(&self) -> Status {
        Status {
            id: self.current.as_ref().map(|track| track.id),
            state: self.state,
            position: self
                .current
                .as_ref()
                .map_or(Duration::ZERO, Track::position),
            duration: self.current.as_ref().and_then(|track| track.duration),
            volume: self.volume,
        }
    }

    fn load(&mut self, id: ItemId, track: Result<Track, String>, paused: bool) {
        match track {
            Ok(track) => {
                self.start(track);
                self.set_state(if paused {
                    PlayState::Paused
                } else {
                    PlayState::Playing
                });
            }
            Err(message) => {
                self.stop();
                self.events.push(Event::Error {
                    id: Some(id),
                    message,
                });
            }
        }
    }

    fn start(&mut self, track: Track) {
        self.capture.reset(track.id, track.format.sample_rate.get());
        self.events.push(Event::TrackStarted {
            id: track.id,
            duration: track.duration,
        });
        self.current = Some(track);
    }

    fn set_next(&mut self, id: ItemId, track: Result<Track, String>) {
        match track {
            Ok(track) if self.current.is_some() => self.next = Some(track),
            Ok(_) => {}
            Err(message) => self.events.push(Event::Error {
                id: Some(id),
                message,
            }),
        }
    }

    fn seek(&mut self, position: Duration) {
        if let Some(track) = &mut self.current {
            match track.seek(position) {
                Ok(()) => self.capture.reset(track.id, track.format.sample_rate.get()),
                Err(error) => self.events.push(Event::Error {
                    id: Some(track.id),
                    message: error.to_string(),
                }),
            }
        }
    }

    fn set_volume(&mut self, volume: f32) {
        if !volume.is_nan() {
            self.volume = volume.clamp(0.0, 1.0);
            self.gain = self.volume * self.volume;
        }
    }

    fn set_active_state(&mut self, state: PlayState) {
        if self.current.is_some() {
            self.set_state(state);
        }
    }

    fn set_state(&mut self, state: PlayState) {
        if self.state != state {
            if state == PlayState::Paused
                && let Some(track) = &self.current
            {
                self.capture.reset(track.id, track.format.sample_rate.get());
            }
            self.state = state;
            self.events.push(Event::StateChanged(state));
        }
    }

    fn clear_tracks(&mut self) {
        self.current = None;
        self.next = None;
        self.capture.reset(0, 0);
    }

    fn stop(&mut self) {
        self.clear_tracks();
        self.set_state(PlayState::Stopped);
    }

    fn device_lost(&mut self) {
        self.stop();
        self.events.push(Event::DeviceLost);
    }

    fn render_frame(&mut self, frame: &mut [Sample]) {
        frame.fill(0.0);
        if self.state != PlayState::Playing {
            return;
        }
        while let Some(track) = &mut self.current {
            // 同じフレーム内で曲をまたがない。半端なフレームは残りのチャンネルを無音にする。
            let mut has_sample = false;
            let mut mono = 0.0;
            for channel in &mut *frame {
                let Some(sample) = track.samples.next() else {
                    break;
                };
                *channel = sample * self.gain;
                mono += sample;
                has_sample = true;
            }
            if has_sample {
                self.capture.push(mono / frame.len() as f32);
                return;
            }

            let id = track.id;
            if let Some(next) = self.next.take() {
                self.start(next);
            } else {
                self.stop();
                self.events.push(Event::Finished { id });
            }
        }
    }
}

struct Track {
    id: ItemId,
    duration: Option<Duration>,
    offset: Duration,
    format: Format,
    decoder: SharedSource,
    samples: TrackPosition<UniformSourceIterator<SharedSource>>,
}

impl Track {
    fn open(
        id: ItemId,
        spec: SourceSpec,
        start_at: Duration,
        format: Format,
    ) -> Result<Self, String> {
        let mut source: Sound = match spec {
            SourceSpec::File(path) => {
                let file = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let decoder =
                    Decoder::try_from(file).map_err(|e| format!("{}: {e}", path.display()))?;
                Box::new(decoder)
            }
            SourceSpec::Custom(open) => open()?,
        };
        let duration = source.total_duration();
        let offset = bounded_position(start_at, duration);
        if !start_at.is_zero() {
            source.try_seek(offset).map_err(|e| e.to_string())?;
        }
        let decoder = SharedSource(Arc::new(Mutex::new(source)));
        let samples = decoder.convert(format);
        Ok(Self {
            id,
            duration,
            offset,
            format,
            decoder,
            samples,
        })
    }

    fn seek(&mut self, position: Duration) -> Result<(), SeekError> {
        let position = bounded_position(position, self.duration);
        lock(&self.decoder.0).try_seek(position)?;
        // UniformSourceIterator の変換バッファに残ったシーク前のサンプルを破棄する。
        self.samples = self.decoder.convert(self.format);
        self.offset = position;
        Ok(())
    }

    fn position(&self) -> Duration {
        bounded_position(
            self.offset.saturating_add(self.samples.get_pos()),
            self.duration,
        )
    }
}

fn bounded_position(position: Duration, duration: Option<Duration>) -> Duration {
    duration.map_or(position, |end| position.min(end))
}

/// 変換器を作り直すときも、同じデコーダを使えるようにする。
#[derive(Clone)]
struct SharedSource(Arc<Mutex<Sound>>);

impl SharedSource {
    fn convert(&self, format: Format) -> TrackPosition<UniformSourceIterator<Self>> {
        UniformSourceIterator::new(self.clone(), format.channels, format.sample_rate)
            .track_position()
    }
}

impl Iterator for SharedSource {
    type Item = Sample;

    fn next(&mut self) -> Option<Sample> {
        lock(&self.0).next()
    }
}

impl Source for SharedSource {
    fn current_span_len(&self) -> Option<usize> {
        lock(&self.0).current_span_len()
    }

    fn channels(&self) -> ChannelCount {
        lock(&self.0).channels()
    }

    fn sample_rate(&self) -> SampleRate {
        lock(&self.0).sample_rate()
    }

    fn total_duration(&self) -> Option<Duration> {
        lock(&self.0).total_duration()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rodio::buffer::SamplesBuffer;
    use rodio::source::Empty;

    const FORMAT: Format = Format {
        channels: ChannelCount::MIN,
        sample_rate: SampleRate::MIN,
    };

    fn spec(samples: &[Sample]) -> SourceSpec {
        let samples = samples.to_vec();
        SourceSpec::Custom(Box::new(move || {
            Ok(Box::new(SamplesBuffer::new(
                FORMAT.channels,
                FORMAT.sample_rate,
                samples,
            )))
        }))
    }

    fn track(id: ItemId, samples: &[Sample]) -> Result<Track, String> {
        Track::open(id, spec(samples), Duration::ZERO, FORMAT)
    }

    fn render(playback: &mut Playback) -> Sample {
        let mut frame = [0.0];
        playback.render_frame(&mut frame);
        frame[0]
    }

    #[test]
    fn pause_resume_stop_and_volume() {
        let mut playback = Playback::new();
        playback.set_active_state(PlayState::Playing);
        assert!(playback.events.is_empty());

        let start_at = Duration::from_secs(1);
        playback.load(
            1,
            Track::open(1, spec(&[0.5, 1.0, 0.5]), start_at, FORMAT),
            true,
        );
        assert_eq!(playback.events[1], Event::StateChanged(PlayState::Paused));
        assert_eq!(render(&mut playback), 0.0);
        assert_eq!(playback.status().position, start_at);

        playback.set_volume(0.5);
        playback.set_active_state(PlayState::Playing);
        assert_eq!(render(&mut playback), 0.25);
        assert_eq!(playback.status().position, Duration::from_secs(2));
        playback.set_active_state(PlayState::Paused);
        assert_eq!(render(&mut playback), 0.0);
        assert_eq!(playback.status().position, Duration::from_secs(2));

        playback.set_next(2, track(2, &[1.0]));
        playback.stop();
        assert_eq!(playback.status().id, None);
        assert_eq!(playback.status().state, PlayState::Stopped);
        assert_eq!(playback.status().volume, 0.5);
        assert!(playback.next.is_none());
        assert_eq!(
            playback.events.last(),
            Some(&Event::StateChanged(PlayState::Stopped))
        );
    }

    #[test]
    fn next_starts_in_the_same_render_call_and_position_restarts() {
        let mut playback = Playback::new();
        playback.load(1, track(1, &[0.25, 0.5]), false);
        playback.set_next(2, track(2, &[0.75, 1.0]));
        assert_eq!(render(&mut playback), 0.25);
        assert_eq!(render(&mut playback), 0.5);
        assert_eq!(playback.status().position, Duration::from_secs(2));
        assert_eq!(render(&mut playback), 0.75);
        let status = playback.status();
        assert_eq!(status.id, Some(2));
        assert_eq!(status.position, Duration::from_secs(1));
        assert_eq!(status.state, PlayState::Playing);
        assert_eq!(
            playback.events.last(),
            Some(&Event::TrackStarted {
                id: 2,
                duration: Some(Duration::from_secs(2))
            })
        );
        assert_eq!(render(&mut playback), 1.0);
        assert_eq!(render(&mut playback), 0.0);
        assert_eq!(playback.events.last(), Some(&Event::Finished { id: 2 }));
        assert!(!playback.events.contains(&Event::Finished { id: 1 }));
    }

    #[test]
    fn mixer_switches_from_mono_to_stereo_on_a_frame_boundary() {
        let format = Format {
            channels: ChannelCount::new(2).unwrap(),
            ..FORMAT
        };
        let current = Track::open(1, spec(&[0.25, 0.5]), Duration::ZERO, format);
        let stereo = SourceSpec::Custom(Box::new(move || {
            Ok(Box::new(SamplesBuffer::new(
                format.channels,
                format.sample_rate,
                vec![0.75, -0.75],
            )))
        }));
        let mut playback = Playback::new();
        playback.load(1, current, false);
        playback.set_next(2, Track::open(2, stereo, Duration::ZERO, format));

        let (mixer, output) = rodio::mixer::mixer(format.channels, format.sample_rate);
        mixer.add(OutputSource::new(Arc::new(Mutex::new(playback)), format));
        assert_eq!(
            output.take(8).collect::<Vec<_>>(),
            [0.25, 0.25, 0.5, 0.5, 0.75, -0.75, 0.0, 0.0]
        );
    }

    #[test]
    fn spectrum_uses_unscaled_samples_and_never_bridges_tracks_or_seeks() {
        let mut playback = Playback::new();
        let ring = playback.capture.reader();
        let mut samples = [0.0; SPECTRUM_SAMPLES];
        playback.set_volume(0.0);
        playback.load(1, track(1, &[0.25; SPECTRUM_SAMPLES * 3]), false);
        playback.set_next(2, track(2, &[0.75; SPECTRUM_SAMPLES]));
        for _ in 0..SPECTRUM_SAMPLES * 3 {
            assert_eq!(render(&mut playback), 0.0);
        }
        assert_eq!(ring.read(1, &mut samples), Some(FORMAT.sample_rate.get()));
        assert_eq!(samples, [0.25; SPECTRUM_SAMPLES]);

        render(&mut playback);
        assert_eq!(ring.read(1, &mut samples), None);
        assert_eq!(ring.read(2, &mut samples), None);
        for _ in 1..SPECTRUM_SAMPLES {
            render(&mut playback);
        }
        assert!(ring.read(2, &mut samples).is_some());
        assert_eq!(samples, [0.75; SPECTRUM_SAMPLES]);

        playback.seek(Duration::ZERO);
        assert_eq!(ring.read(2, &mut samples), None);
        playback.stop();
        assert_eq!(ring.read(2, &mut samples), None);
    }

    #[test]
    fn cancelled_and_failed_next_leave_the_current_track_playing() {
        let (events, _) = mpsc::channel();
        let mut playback = Playback::new();
        playback.load(1, track(1, &[1.0]), false);
        playback.set_next(2, track(2, &[0.5]));
        let mut worker = Worker {
            status: Arc::new(Mutex::new(playback.status())),
            playback: Arc::new(Mutex::new(playback)),
            output: None,
            events,
            waker: None,
            missed_wake: false,
        };
        worker.command(Command::SetNext(None));
        let mut playback = lock(&worker.playback);
        assert!(playback.next.is_none());

        let error = "音源を開けません".to_owned();
        playback.set_next(3, Err(error.clone()));
        assert_eq!(
            playback.events.last(),
            Some(&Event::Error {
                id: Some(3),
                message: error
            })
        );
        assert_eq!(render(&mut playback), 1.0);
        assert_eq!(render(&mut playback), 0.0);
        assert_eq!(playback.events.last(), Some(&Event::Finished { id: 1 }));
    }

    #[test]
    fn seek_while_paused_updates_position_and_restarts_conversion() {
        let mut playback = Playback::new();
        let format = Format {
            sample_rate: SampleRate::new(2).unwrap(),
            ..FORMAT
        };
        playback.load(
            1,
            Track::open(1, spec(&[0.25, 0.5, 0.75, 1.0]), Duration::ZERO, format),
            false,
        );
        assert_eq!(render(&mut playback), 0.25);
        playback.set_active_state(PlayState::Paused);
        playback.seek(Duration::from_secs(2));
        assert_eq!(playback.status().position, Duration::from_secs(2));
        assert_eq!(render(&mut playback), 0.0);
        playback.set_active_state(PlayState::Playing);
        assert_eq!(render(&mut playback), 0.75);
        assert_eq!(playback.status().position, Duration::from_millis(2500));
        playback.seek(Duration::from_secs(100));
        assert_eq!(playback.status().position, Duration::from_secs(4));
    }

    #[test]
    fn unsupported_seek_preserves_current_track() {
        let mut playback = Playback::new();
        let source = SourceSpec::Custom(Box::new(|| Ok(Box::new(Empty::new()))));
        playback.load(1, Track::open(1, source, Duration::ZERO, FORMAT), true);
        playback.seek(Duration::from_secs(1));
        assert!(matches!(
            playback.events.last(),
            Some(Event::Error { id: Some(1), .. })
        ));
        assert_eq!(playback.status().position, Duration::ZERO);
        assert_eq!(playback.status().state, PlayState::Paused);
    }

    #[test]
    fn device_loss_stops_playback_and_discards_reservation() {
        let mut playback = Playback::new();
        playback.load(1, track(1, &[1.0]), false);
        playback.set_next(2, track(2, &[1.0]));
        playback.device_lost();
        assert_eq!(playback.status().id, None);
        assert_eq!(playback.status().state, PlayState::Stopped);
        assert!(playback.next.is_none());
        assert_eq!(playback.events.last(), Some(&Event::DeviceLost));
    }

    #[test]
    fn transient_output_errors_do_not_stop_playback() {
        assert!(!is_fatal(ErrorKind::Xrun));
        assert!(!is_fatal(ErrorKind::DeviceChanged));
        assert!(is_fatal(ErrorKind::DeviceNotAvailable));
        assert!(is_fatal(ErrorKind::StreamInvalidated));
    }
}
