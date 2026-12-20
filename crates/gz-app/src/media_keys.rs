//! Windows の SMTC と再生操作をつなぐ。

use std::sync::mpsc;

use eframe::wgpu::rwh::{HasWindowHandle, RawWindowHandle};
use gz_audio::{ItemId, PlayState};
use souvlaki::{
    MediaControlEvent, MediaControls, MediaMetadata, MediaPlayback, MediaPosition, PlatformConfig,
    SeekDirection,
};

use crate::player::{Player, TrackDisplay};

pub struct MediaKeys {
    controls: MediaControls,
    events: mpsc::Receiver<MediaControlEvent>,
    metadata: Option<TrackDisplay>,
    playback: Option<(Option<ItemId>, PlayState, u64)>,
}

impl MediaKeys {
    pub fn attach(cc: &eframe::CreationContext<'_>) -> Option<Self> {
        let RawWindowHandle::Win32(handle) = cc.window_handle().ok()?.as_raw() else {
            return None;
        };
        let mut controls = MediaControls::new(PlatformConfig {
            dbus_name: "gzplayer",
            display_name: "gzplayer",
            hwnd: Some(handle.hwnd.get() as *mut std::ffi::c_void),
        })
        .ok()?;
        let (send, events) = mpsc::channel();
        let ctx = cc.egui_ctx.clone();
        controls
            .attach(move |event| {
                if send.send(event).is_ok() {
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self {
            controls,
            events,
            metadata: None,
            playback: None,
        })
    }

    pub fn poll(&mut self, player: &mut Player) -> Option<()> {
        for event in self.events.try_iter() {
            match event {
                MediaControlEvent::Play => player.resume(),
                MediaControlEvent::Pause => player.pause(),
                MediaControlEvent::Toggle => player.toggle_play(),
                MediaControlEvent::Previous => player.previous(),
                MediaControlEvent::Next => player.next(),
                MediaControlEvent::Stop => player.stop(),
                MediaControlEvent::Seek(direction) => {
                    player.seek_relative(direction == SeekDirection::Forward);
                }
                MediaControlEvent::SeekBy(direction, by) => {
                    let position = player.position();
                    player.seek(if direction == SeekDirection::Forward {
                        position.saturating_add(by)
                    } else {
                        position.saturating_sub(by)
                    });
                }
                MediaControlEvent::SetPosition(position) => player.seek(position.0),
                _ => {}
            }
        }

        let metadata = player.current_display();
        if self.metadata != metadata {
            let text = metadata.as_ref();
            // 空文字も送って、前の曲の未更新項目を消す。
            self.controls
                .set_metadata(MediaMetadata {
                    title: Some(text.map_or("", |track| track.title.as_str())),
                    artist: Some(
                        text.and_then(|track| track.artist.as_deref())
                            .unwrap_or_default(),
                    ),
                    album: Some(
                        text.and_then(|track| track.album.as_deref())
                            .unwrap_or_default(),
                    ),
                    duration: text.and_then(|track| track.duration),
                    ..Default::default()
                })
                .ok()?;
            self.metadata = metadata;
        }

        let position = player.position();
        let state = player.state();
        // 再生中は秒単位で同期し、一時停止中は細かいシークも反映する。
        let position_key = match state {
            PlayState::Stopped => 0,
            PlayState::Playing => position.as_secs(),
            PlayState::Paused => u64::try_from(position.as_millis()).unwrap_or(u64::MAX),
        };
        let key = (player.active_id(), state, position_key);
        if self.playback != Some(key) {
            let progress = Some(MediaPosition(position));
            let playback = match state {
                PlayState::Paused => MediaPlayback::Paused { progress },
                PlayState::Playing => MediaPlayback::Playing { progress },
                PlayState::Stopped => MediaPlayback::Stopped,
            };
            self.controls.set_playback(playback).ok()?;
            self.playback = Some(key);
        }
        Some(())
    }
}
