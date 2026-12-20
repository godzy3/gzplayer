//! 画面を出さずに、本物の `App` をマウスとキーで操作する。

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2};
use egui_kittest::{Harness, kittest::Queryable};
use gz_audio::{Command, Engine, Event as EngineEvent, ItemId, PlayState, RepeatMode, Status};
use gz_cd::{CdError, CdText, Toc, TocTrack};
use gz_library::{TrackSort, user_playlists::UserPlaylists};

use super::App;
use crate::cd_service::{CdService, Drives};
use crate::player::{PlayItem, PlaybackEngine};
use crate::settings::{AppState, Settings};

struct Screen<'a> {
    harness: Harness<'a, App>,
}

impl Screen<'_> {
    fn open(
        library: Option<PathBuf>,
        dir: &Path,
        engine: Option<Box<dyn PlaybackEngine>>,
        render: bool,
    ) -> Self {
        let dir = dir.to_owned();
        let settings = Settings {
            library_path: library,
            ..Settings::default()
        };
        let state = AppState {
            volume: 0.0,
            ..AppState::load(&dir)
        };
        let playlists = UserPlaylists::try_load(&dir);
        let mut builder = Harness::builder()
            .with_size([360.0, 540.0])
            .with_step_dt(0.02)
            .allow_missing_glyphs();
        if render {
            // 曲名には日本語フォントに無い文字もありうる。
            builder = builder.wgpu();
        }
        let harness = builder.build_eframe(move |cc| {
            cc.egui_ctx.set_fonts(if render {
                super::fonts::load()
            } else {
                super::fonts::for_system_root(None)
            });
            App::new(&cc.egui_ctx, Some(dir), settings, state, engine, playlists)
        });
        let mut screen = Self { harness };
        let limit = Instant::now() + Duration::from_secs(10);
        while screen.app().library.is_none() {
            assert!(Instant::now() < limit, "ライブラリを読み込めない");
            screen.wait(20);
        }
        screen.wait(20);
        screen
    }

    fn app(&self) -> &App {
        self.harness.state()
    }

    fn wait(&mut self, ms: u64) {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            self.harness.run_steps(2);
            if Instant::now() >= end {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn press(&mut self, pos: Pos2, button: PointerButton, modifiers: Modifiers) {
        self.harness.hover_at(pos);
        self.harness.run_steps(1);
        for pressed in [true, false] {
            self.harness.event_modifiers(
                Event::PointerButton {
                    pos,
                    button,
                    pressed,
                    modifiers,
                },
                modifiers,
            );
            self.harness.run_steps(1);
        }
    }

    fn click(&mut self, x: f32, y: f32) {
        self.press(pos2(x, y), PointerButton::Primary, Modifiers::NONE);
        // ダブルクリックの判定待ちを過ぎてから開くものがある。
        self.wait(400);
    }

    fn double_click(&mut self, x: f32, y: f32) {
        for _ in 0..2 {
            self.press(pos2(x, y), PointerButton::Primary, Modifiers::NONE);
        }
        self.wait(400);
    }

    fn key(&mut self, modifiers: Modifiers, key: Key) {
        self.harness.key_press_modifiers(modifiers, key);
        self.harness.run_steps(3);
    }

    fn text(&mut self, text: &str) {
        self.harness.event(Event::Text(text.into()));
        self.harness.run_steps(3);
    }

    fn at_label(&mut self, name: &str) -> Pos2 {
        self.harness.run_steps(2);
        self.harness.get_by_label(name).rect().center()
    }

    fn press_label(&mut self, name: &str, button: PointerButton, modifiers: Modifiers) {
        let pos = self.at_label(name);
        self.press(pos, button, modifiers);
    }

    fn choose(&mut self, label: &str) {
        self.press_label(label, PointerButton::Primary, Modifiers::NONE);
    }

    fn menu(&mut self, row: &str) {
        self.press_label(row, PointerButton::Secondary, Modifiers::NONE);
    }

    fn playlist_tab(&mut self) {
        self.press(pos2(297.0, 113.0), PointerButton::Primary, Modifiers::NONE);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.harness.hover_at(from);
        self.harness.run_steps(1);
        self.harness.event(Event::PointerButton {
            pos: from,
            button: PointerButton::Primary,
            pressed: true,
            modifiers: Modifiers::NONE,
        });
        self.harness.run_steps(1);
        self.harness.hover_at(to);
        self.harness.run_steps(2);
        self.harness.event(Event::PointerButton {
            pos: to,
            button: PointerButton::Primary,
            pressed: false,
            modifiers: Modifiers::NONE,
        });
        self.harness.run_steps(2);
    }

    fn playlists(&self) -> &UserPlaylists {
        &self.app().browser.playlists
    }

    fn queue(&self) -> Vec<String> {
        let index = self.app().library.as_deref().unwrap();
        let names = self.app().player.queue().items().iter();
        names
            .map(|item: &PlayItem| item.track(index).unwrap().name.clone())
            .collect()
    }

    fn current(&self) -> Option<String> {
        let index = self.app().library.as_deref()?;
        Some(
            self.app()
                .player
                .queue()
                .current()?
                .track(index)?
                .name
                .clone(),
        )
    }
}

struct FakeDrive {
    connected: Arc<AtomicBool>,
    inserted: Arc<AtomicBool>,
    toc: Toc,
}

impl Drives for FakeDrive {
    fn list(&self) -> Vec<char> {
        if self.connected.load(Ordering::SeqCst) {
            vec!['Q']
        } else {
            Vec::new()
        }
    }

    fn present(&self, _: char) -> bool {
        self.inserted.load(Ordering::SeqCst)
    }

    fn toc(&self, _: char) -> Result<Toc, CdError> {
        Ok(self.toc.clone())
    }

    fn text(&self, _: char) -> Option<CdText> {
        None
    }
}

/// 曲の長さ（1/75 秒単位）を順に並べた音楽 CD。
fn toc(sectors: &[u32]) -> Toc {
    let mut leadout_lba = 0;
    let tracks: Vec<_> = (1..)
        .zip(sectors)
        .map(|(number, length)| {
            let start_lba = leadout_lba;
            leadout_lba += length;
            TocTrack {
                number,
                start_lba,
                is_audio: true,
            }
        })
        .collect();
    Toc {
        first_track: 1,
        last_track: tracks.len() as u8,
        tracks,
        leadout_lba,
    }
}

/// 手元のライブラリを読み取り専用で開き、主な画面を画像に残す。
/// `GZPLAYER_TOUR=<出力先> cargo test -p gz-app tour -- --ignored`
#[test]
#[ignore = "手元のライブラリと GPU が要る"]
fn tour() {
    let out = PathBuf::from(std::env::var_os("GZPLAYER_TOUR").expect("GZPLAYER_TOUR"));
    let dir = tempfile::tempdir().unwrap();
    let mut s = Screen::open(
        None,
        dir.path(),
        Engine::spawn()
            .ok()
            .map(|engine| Box::new(engine) as Box<dyn PlaybackEngine>),
        true,
    );
    let mut n = 0;
    let mut shot = |s: &mut Screen, name: &str| {
        n += 1;
        let path = out.join(format!("{n:02}_{name}.png"));
        s.harness.render().unwrap().save(path).unwrap();
        let app = s.app();
        println!(
            "{n:02} {name}: {:?} {:?} {:?}/{:?} キュー {}",
            app.player.state(),
            s.current(),
            app.player.position(),
            app.player.duration(),
            app.player.queue().len()
        );
    };
    let add = |s: &mut Screen| {
        let index = s.app().library.clone().unwrap();
        let mut ids: Vec<String> = index.albums()[1]
            .track_ids
            .iter()
            .filter_map(|id| Some(index.track(*id)?.persistent_id.clone()))
            .collect();
        ids.insert(3, "FFFFFFFFFFFFFFFF".into());
        let lists = &mut s.harness.state_mut().browser.playlists;
        lists.create_from("夜に聴く", ids);
        lists.create("作業用");
    };
    add(&mut s);
    shot(&mut s, "albums");
    s.click(120.0, 210.0);
    shot(&mut s, "album_detail");
    s.double_click(120.0, 230.0);
    s.wait(1500);
    shot(&mut s, "playing");
    s.click(180.0, 54.0);
    s.wait(500);
    shot(&mut s, "seeked");
    s.key(Modifiers::NONE, Key::Escape);
    s.click(146.0, 113.0);
    shot(&mut s, "artists");
    s.click(222.0, 113.0);
    shot(&mut s, "songs");
    s.click(297.0, 113.0);
    shot(&mut s, "playlists");
    s.click(50.0, 113.0);
    s.key(Modifiers::CTRL, Key::F);
    s.text("l.d.k");
    shot(&mut s, "search");
    s.click(120.0, 170.0);
    shot(&mut s, "compilation");
    s.press(
        pos2(120.0, 260.0),
        PointerButton::Secondary,
        Modifiers::NONE,
    );
    s.wait(100);
    shot(&mut s, "context_menu");
    s.key(Modifiers::NONE, Key::Escape);
    s.click(335.0, 26.0);
    shot(&mut s, "menu");
    s.key(Modifiers::NONE, Key::Escape);
    s.click(297.0, 113.0);
    shot(&mut s, "own_playlists");
    s.press(
        pos2(120.0, 192.0),
        PointerButton::Secondary,
        Modifiers::NONE,
    );
    s.wait(100);
    shot(&mut s, "own_menu");
    s.key(Modifiers::NONE, Key::Escape);
    s.click(120.0, 192.0);
    shot(&mut s, "own_tracks");
    s.harness.drag_at(pos2(120.0, 220.0));
    s.harness.run_steps(1);
    s.harness.hover_at(pos2(120.0, 300.0));
    s.wait(50);
    shot(&mut s, "own_dragging");
    s.harness.drop_at(pos2(120.0, 300.0));
    s.wait(50);
    shot(&mut s, "own_moved");
    s.press(
        pos2(120.0, 220.0),
        PointerButton::Secondary,
        Modifiers::NONE,
    );
    s.wait(100);
    shot(&mut s, "own_track_menu");
    s.key(Modifiers::NONE, Key::Escape);
    // L.D.K. と同じ曲の長さの CD を入れ、曲名が付くことを見る。
    let index = s.app().library.clone().unwrap();
    let album = &index.albums()[index.find_albums("l.d.k", Default::default())[0]];
    let sectors: Vec<u32> = album
        .track_ids
        .iter()
        .filter_map(|id| Some((index.track(*id)?.duration_ms? * 75 / 1000) as u32))
        .collect();
    let drive = FakeDrive {
        connected: Arc::new(AtomicBool::new(true)),
        inserted: Arc::new(AtomicBool::new(true)),
        toc: toc(&sectors),
    };
    let service = CdService::spawn(drive, Some(dir.path().to_owned()), Arc::new(|| {})).unwrap();
    service.set_library(index);
    s.harness.state_mut().cd.service = Some(service);
    s.wait(100);
    s.click(335.0, 113.0);
    shot(&mut s, "cd");
    s.wait(3000);
    shot(&mut s, "cd_named");
    // ミニプレイヤー。340×94 の等倍と 3 倍で、再生中・シークバーに載せた状態・一時停止を撮る。
    s.key(Modifiers::CTRL, Key::M);
    // 曲名が流れる様子も撮れるよう、いちばん長い曲名の曲から始める。
    let index = s.app().library.clone().unwrap();
    let mut tracks: Vec<_> = index
        .find_tracks("", TrackSort::default())
        .into_iter()
        .filter_map(|id| index.track(id))
        .filter(|track| track.playable)
        .collect();
    tracks.sort_by_key(|track| std::cmp::Reverse(track.name.chars().count()));
    let items = tracks
        .iter()
        .take(3)
        .map(|track| PlayItem::Library(track.persistent_id.clone()))
        .collect();
    s.harness.state_mut().player.play(items, 0, false);
    for scale in [1.0, 3.0] {
        s.harness.set_pixels_per_point(scale);
        s.harness.step();
        s.harness.set_size(mini_size());
        s.wait(2500);
        if s.app().player.state() != PlayState::Playing {
            s.click(52.0, 74.0);
            s.wait(800);
        }
        shot(&mut s, &format!("mini_{scale}x_playing"));
        s.harness.hover_at(pos2(166.0, 74.0));
        s.wait(100);
        shot(&mut s, &format!("mini_{scale}x_seek"));
        s.click(243.0, 74.0);
        s.click(266.0, 74.0);
        s.harness.hover_at(pos2(170.0, 30.0));
        s.click(52.0, 74.0);
        s.harness.hover_at(pos2(170.0, 30.0));
        s.wait(1500);
        shot(&mut s, &format!("mini_{scale}x_paused"));
    }
}

fn mini_size() -> eframe::egui::Vec2 {
    super::mini::SIZE
}

const TRACKS: [(&str, &str, u32); 4] = [
    ("Opening", "Alice", 1),
    ("Second Song", "Bob", 2),
    ("Third Song", "Alice feat. Carol", 3),
    ("Closing", "Dave", 4),
];

/// 曲ごとにアーティストが違う 1 枚のアルバムだけのライブラリ。
fn write_library(dir: &Path) -> PathBuf {
    let tracks: String = TRACKS
        .iter()
        .map(|(name, artist, n)| {
            format!(
                "<key>{n}</key><dict><key>Track ID</key><integer>{n}</integer>\
                 <key>Persistent ID</key><string>000000000000000{n}</string>\
                 <key>Name</key><string>{name}</string><key>Artist</key><string>{artist}</string>\
                 <key>Album</key><string>Mixed</string><key>Compilation</key><true/>\
                 <key>Track Number</key><integer>{n}</integer>\
                 <key>Total Time</key><integer>60000</integer>\
                 <key>Track Type</key><string>File</string>\
                 <key>Location</key><string>file://localhost/C:/none/{n}.mp3</string></dict>"
            )
        })
        .collect();
    let path = dir.join("library.xml");
    let xml = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?><plist version=\"1.0\"><dict>\
         <key>Tracks</key><dict>{tracks}</dict><key>Playlists</key><array><dict>\
         <key>Name</key><string>Road Mix</string><key>Playlist ID</key><integer>1</integer>\
         <key>Playlist Items</key><array>\
         <dict><key>Track ID</key><integer>3</integer></dict>\
         <dict><key>Track ID</key><integer>1</integer></dict>\
         <dict><key>Track ID</key><integer>3</integer></dict>\
         </array></dict></array></dict></plist>"
    );
    std::fs::write(&path, xml).unwrap();
    path
}

fn open_fixture(dir: &Path) -> Screen<'static> {
    Screen::open(Some(write_library(dir)), dir, None, false)
}

#[test]
fn double_clicking_a_track_queues_the_whole_album_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open_fixture(dir.path());
    s.click(120.0, 170.0);
    // アーティストが曲ごとに違うので 2 段の行になる。2 曲目を選ぶ。
    s.double_click(120.0, 255.0);
    assert_eq!(s.queue(), TRACKS.map(|(name, ..)| name));
    assert_eq!(s.current().as_deref(), Some("Second Song"));
}

#[test]
fn search_takes_space_and_enter_plays_only_the_matches() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open_fixture(dir.path());
    s.click(222.0, 113.0);
    s.key(Modifiers::CTRL, Key::F);
    s.text("song");
    s.key(Modifiers::NONE, Key::Space);
    s.text(" ");
    s.text("bob");
    assert_eq!(s.app().browser.summary().0, 1);
    s.key(Modifiers::NONE, Key::Escape);
    assert_eq!(s.app().browser.summary().0, TRACKS.len());
    s.key(Modifiers::CTRL, Key::F);
    s.text("song");
    s.double_click(120.0, 170.0);
    assert_eq!(s.queue(), ["Second Song", "Third Song"]);
}

#[test]
fn escape_closes_the_menu_before_leaving_the_album() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open_fixture(dir.path());
    s.click(120.0, 170.0);
    let root = s.app().browser.at_root();
    s.press(
        pos2(120.0, 255.0),
        PointerButton::Secondary,
        Modifiers::NONE,
    );
    s.wait(50);
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!root && !s.app().browser.at_root());
    s.key(Modifiers::NONE, Key::Escape);
    assert!(s.app().browser.at_root());
}

#[test]
fn queue_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open_fixture(dir.path());
    s.click(120.0, 170.0);
    s.double_click(120.0, 255.0);
    drop(s);
    let s = open_fixture(dir.path());
    assert_eq!(s.queue(), TRACKS.map(|(name, ..)| name));
    assert_eq!(s.current().as_deref(), Some("Second Song"));
}

fn pid(n: u32) -> String {
    format!("{n:016X}")
}

#[test]
fn playlist_create_add_reorder_remove_and_restart() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open_fixture(dir.path());
    s.playlist_tab();
    s.choose("新規プレイリスト");
    s.text("Favorites");
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.playlists().list()[0].name, "Favorites");

    s.press(pos2(222.0, 113.0), PointerButton::Primary, Modifiers::NONE);
    s.choose("Closing");
    s.press_label("Opening", PointerButton::Primary, Modifiers::CTRL);
    s.press_label("Second Song", PointerButton::Primary, Modifiers::CTRL);
    s.menu("Opening");
    s.choose("プレイリストに追加");
    s.choose("Favorites");
    assert_eq!(s.playlists().list()[0].tracks, [pid(4), pid(1), pid(2)]);
    assert_eq!(
        s.app().notice.as_ref().unwrap().0,
        "Favorites に 3 曲を追加しました"
    );

    s.playlist_tab();
    s.choose("Favorites");
    let from = s.at_label("Closing");
    let after = s.at_label("Second Song") + eframe::egui::vec2(0.0, 8.0);
    s.drag(from, after);
    assert_eq!(s.playlists().list()[0].tracks, [pid(1), pid(2), pid(4)]);
    s.menu("Second Song");
    s.choose("プレイリストから外す");
    assert_eq!(s.playlists().list()[0].tracks, [pid(1), pid(4)]);

    drop(s);
    let s = open_fixture(dir.path());
    assert_eq!(s.playlists().list()[0].name, "Favorites");
    assert_eq!(s.playlists().list()[0].tracks, [pid(1), pid(4)]);
}

#[test]
fn playlist_missing_track_stays_and_duplicate_occurrences_keep_their_position() {
    let dir = tempfile::tempdir().unwrap();
    let mut playlists = UserPlaylists::default();
    playlists.create_from("Duplicates", vec![pid(1), pid(99), pid(2), pid(1)]);
    playlists.save(dir.path()).unwrap();
    let mut s = open_fixture(dir.path());
    s.playlist_tab();
    s.choose("Duplicates");
    s.at_label("見つからない曲");
    assert_eq!(
        s.playlists().list()[0].tracks,
        [pid(1), pid(99), pid(2), pid(1)]
    );

    let positions = |s: &Screen<'_>| {
        let mut positions = s
            .harness
            .get_all_by_label("Opening")
            .map(|node| node.rect().center())
            .collect::<Vec<_>>();
        positions.sort_by(|a, b| a.y.total_cmp(&b.y));
        positions
    };
    let occurrences = positions(&s);
    s.press(occurrences[1], PointerButton::Primary, Modifiers::NONE);
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.queue(), ["Opening", "Second Song", "Opening"]);
    assert_eq!(s.app().player.queue().current_index(), Some(2));

    s.key(Modifiers::CTRL, Key::F);
    s.text("Opening");
    let occurrences = positions(&s);
    s.drag(
        occurrences[0],
        occurrences[1] + eframe::egui::vec2(0.0, 8.0),
    );
    assert_eq!(
        s.playlists().list()[0].tracks,
        [pid(1), pid(99), pid(2), pid(1)]
    );
    s.press(occurrences[1], PointerButton::Primary, Modifiers::NONE);
    s.key(Modifiers::NONE, Key::Delete);
    assert_eq!(s.playlists().list()[0].tracks, [pid(1), pid(99), pid(2)]);
    s.key(Modifiers::NONE, Key::Escape);
    s.choose("見つからない曲");
    s.key(Modifiers::NONE, Key::Delete);
    assert_eq!(s.playlists().list()[0].tracks, [pid(1), pid(2)]);
}

#[test]
fn itunes_playlist_can_be_duplicated_in_its_original_order() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open_fixture(dir.path());
    s.playlist_tab();
    s.menu("Road Mix");
    s.choose("複製して自作にする");
    assert_eq!(s.playlists().list()[0].name, "Road Mix");
    assert_eq!(s.playlists().list()[0].tracks, [pid(3), pid(1), pid(3)]);
    assert_eq!(
        s.app().library.as_ref().unwrap().playlists()[0].track_ids,
        [3, 1, 3]
    );
}

#[test]
fn playlist_add_to_new_retains_tracks_when_naming_is_cancelled() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = open_fixture(dir.path());
    s.press(pos2(222.0, 113.0), PointerButton::Primary, Modifiers::NONE);
    s.menu("Opening");
    s.choose("プレイリストに追加");
    s.choose("新規…");
    assert_eq!(s.app().browser.tab(), crate::settings::Tab::Playlists);
    assert!(s.app().browser.editing_name());
    s.text("Discarded name");
    s.key(Modifiers::NONE, Key::Escape);
    assert!(!s.app().browser.editing_name());
    assert_eq!(s.playlists().list()[0].name, "新しいプレイリスト");
    assert_eq!(s.playlists().list()[0].tracks, [pid(1)]);
}

#[test]
fn playlist_header_can_rename_and_delete_requires_a_second_click() {
    let dir = tempfile::tempdir().unwrap();
    let mut playlists = UserPlaylists::default();
    playlists.create_from("Before", vec![pid(1)]);
    playlists.save(dir.path()).unwrap();

    let mut s = open_fixture(dir.path());
    s.playlist_tab();
    s.choose("Before");
    s.choose("プレイリストの操作");
    s.choose("名前を変更");
    s.text("After");
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(s.playlists().list()[0].name, "After");
    s.choose("プレイリストの操作");
    s.choose("削除");
    assert_eq!(s.playlists().list().len(), 1);
    s.choose("もう一度押すと削除");
    assert!(s.playlists().list().is_empty());
    assert!(s.app().browser.at_root());
}

#[test]
fn unreadable_playlist_data_is_preserved_when_edited() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("playlists.json");
    let contents = b"unreadable";
    std::fs::write(&file, contents).unwrap();

    let mut s = open_fixture(dir.path());
    s.playlist_tab();
    s.choose("新規プレイリスト");
    s.text("In memory");
    s.key(Modifiers::NONE, Key::Enter);
    assert_eq!(
        s.app().notice.as_ref().unwrap().0,
        "自作プレイリストを保存できませんでした"
    );
    drop(s);
    assert_eq!(std::fs::read(&file).unwrap(), contents);
}

#[test]
fn cd_insertion_lists_tracks_and_ejection_removes_them_from_the_queue() {
    use crate::settings::Tab;

    let inserted = Arc::new(AtomicBool::new(false));
    let connected = Arc::new(AtomicBool::new(true));
    let drive = FakeDrive {
        connected: Arc::clone(&connected),
        inserted: Arc::clone(&inserted),
        toc: toc(&[7_500, 15_000]),
    };
    let harness = Harness::builder()
        .with_size([360.0, 540.0])
        .allow_missing_glyphs()
        .build_eframe(move |cc| {
            let ctx = cc.egui_ctx.clone();
            let mut app = App::new(
                &cc.egui_ctx,
                None,
                Settings::default(),
                AppState::default(),
                None,
                Ok(UserPlaylists::default()),
            );
            // キャッシュ用ディレクトリを渡さず、照会も音源のオープンも行わない。
            app.cd.service = Some(
                CdService::start(
                    drive,
                    None,
                    Arc::new(move || ctx.request_repaint()),
                    Duration::from_millis(20),
                )
                .unwrap(),
            );
            app
        });
    let mut screen = Screen { harness };
    let deadline = Instant::now() + Duration::from_secs(3);
    while !screen.app().cd.available() {
        assert!(Instant::now() < deadline, "光学ドライブを検出できない");
        screen.wait(20);
    }
    screen.click(322.0, 113.0);
    assert_eq!(screen.app().browser.tab(), Tab::Cd);
    screen.key(Modifiers::NONE, Key::ArrowDown);
    screen.key(Modifiers::NONE, Key::Enter);
    assert!(screen.app().player.queue().is_empty());

    inserted.store(true, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(3);
    while screen.app().player.queue().is_empty() {
        assert!(Instant::now() < deadline, "CD の行を選択できない");
        screen.wait(20);
        screen.key(Modifiers::NONE, Key::ArrowDown);
        screen.key(Modifiers::NONE, Key::Enter);
    }
    assert!(matches!(
        screen.app().player.queue().items(),
        [
            PlayItem::Cd {
                drive: 'Q',
                track: 1,
                ..
            },
            PlayItem::Cd {
                drive: 'Q',
                track: 2,
                ..
            }
        ]
    ));
    let display = screen.app().player.current_display().unwrap();
    assert_eq!(display.title, "トラック 1");
    assert_eq!(display.duration, Some(Duration::from_secs(100)));

    inserted.store(false, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(3);
    while !screen.app().player.queue().is_empty() {
        assert!(
            Instant::now() < deadline,
            "取り出した CD がキューに残っている"
        );
        screen.wait(20);
    }
    assert_eq!(screen.app().browser.tab(), Tab::Cd);

    connected.store(false, Ordering::SeqCst);
    let deadline = Instant::now() + Duration::from_secs(3);
    while screen.app().browser.tab() == Tab::Cd {
        assert!(
            Instant::now() < deadline,
            "光学ドライブの切断後も CD タブが残っている"
        );
        screen.wait(20);
    }
    assert_eq!(screen.app().browser.tab(), Tab::Albums);
}

type Log = Arc<Mutex<Vec<String>>>;

/// 命令を記録し、曲を開いたら長さ 3 分の曲として返す偽のエンジン。
struct FakeEngine {
    log: Log,
    events: Mutex<VecDeque<EngineEvent>>,
    status: Mutex<Status>,
}

impl FakeEngine {
    fn new(log: Log) -> Self {
        Self {
            log,
            events: Mutex::default(),
            status: Mutex::new(Status {
                id: None,
                state: PlayState::Stopped,
                position: Duration::ZERO,
                duration: None,
                volume: 1.0,
            }),
        }
    }
}

impl PlaybackEngine for FakeEngine {
    fn send(&self, command: Command) {
        let mut status = self.status.lock().unwrap();
        let entry = match command {
            Command::Load {
                id,
                start_at,
                paused,
                ..
            } => {
                let duration = Some(Duration::from_secs(180));
                *status = Status {
                    id: Some(id as ItemId),
                    state: if paused {
                        PlayState::Paused
                    } else {
                        PlayState::Playing
                    },
                    position: start_at,
                    duration,
                    volume: status.volume,
                };
                self.events
                    .lock()
                    .unwrap()
                    .push_back(EngineEvent::TrackStarted { id, duration });
                "load".to_owned()
            }
            Command::Play => {
                status.state = PlayState::Playing;
                "play".to_owned()
            }
            Command::Pause => {
                status.state = PlayState::Paused;
                "pause".to_owned()
            }
            Command::Seek(position) => {
                status.position = position;
                format!("seek {}", position.as_secs())
            }
            Command::Stop => {
                status.state = PlayState::Stopped;
                "stop".to_owned()
            }
            Command::SetNext(_) | Command::SetVolume(_) | Command::Shutdown => return,
        };
        self.log.lock().unwrap().push(entry);
    }

    fn try_recv(&self) -> Option<EngineEvent> {
        self.events.lock().unwrap().pop_front()
    }

    fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }
}

/// 2 曲目を再生中にして、ミニプレイヤーへ切り替えた画面。
fn open_mini(dir: &Path) -> (Screen<'static>, Log) {
    let log = Log::default();
    let engine = Box::new(FakeEngine::new(Arc::clone(&log))) as Box<dyn PlaybackEngine>;
    let mut s = Screen::open(Some(write_library(dir)), dir, Some(engine), false);
    s.click(120.0, 170.0);
    s.double_click(120.0, 255.0);
    s.key(Modifiers::CTRL, Key::M);
    assert!(s.app().windows.mini);
    (s, log)
}

fn last(log: &Log) -> Option<String> {
    log.lock().unwrap().last().cloned()
}

#[test]
fn mini_play_button_pauses_and_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, log) = open_mini(dir.path());
    assert_eq!(s.app().player.state(), PlayState::Playing);
    s.click(52.0, 74.0);
    assert_eq!(s.app().player.state(), PlayState::Paused);
    assert_eq!(last(&log).as_deref(), Some("pause"));
    s.click(52.0, 74.0);
    assert_eq!(s.app().player.state(), PlayState::Playing);
    assert_eq!(last(&log).as_deref(), Some("play"));
}

#[test]
fn mini_next_and_previous_move_through_the_queue() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = open_mini(dir.path());
    s.click(83.0, 74.0);
    assert_eq!(s.current().as_deref(), Some("Third Song"));
    s.click(21.0, 74.0);
    assert_eq!(s.current().as_deref(), Some("Second Song"));
}

#[test]
fn mini_seek_bar_moves_to_the_clicked_position() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, log) = open_mini(dir.path());
    // 溝は x 106–226。中央は 180 秒の半分。
    s.click(166.0, 74.0);
    let seek = last(&log).unwrap();
    let seconds: u64 = seek.strip_prefix("seek ").unwrap().parse().unwrap();
    assert!((88..=92).contains(&seconds), "{seek}");
}

#[test]
fn mini_shuffle_and_repeat_buttons_toggle() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = open_mini(dir.path());
    assert!(!s.app().player.queue().shuffle());
    s.click(243.0, 74.0);
    assert!(s.app().player.queue().shuffle());
    s.click(243.0, 74.0);
    assert!(!s.app().player.queue().shuffle());
    assert_eq!(s.app().player.queue().repeat(), RepeatMode::Off);
    s.click(266.0, 74.0);
    assert_ne!(s.app().player.queue().repeat(), RepeatMode::Off);
}

#[test]
fn mini_returns_to_normal_by_button_lcd_and_key() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = open_mini(dir.path());
    s.click(326.0, 31.0);
    assert!(!s.app().windows.mini);
    s.key(Modifiers::CTRL, Key::M);
    assert!(s.app().windows.mini);
    s.double_click(150.0, 30.0);
    assert!(!s.app().windows.mini);
    s.key(Modifiers::CTRL, Key::M);
    s.key(Modifiers::CTRL, Key::M);
    assert!(!s.app().windows.mini);
}

#[test]
fn mini_pin_button_changes_only_the_mini_setting() {
    let dir = tempfile::tempdir().unwrap();
    let (mut s, _) = open_mini(dir.path());
    assert!(s.app().settings.mini_always_on_top);
    s.click(326.0, 47.0);
    assert!(!s.app().settings.mini_always_on_top);
    assert!(!s.app().settings.always_on_top);
}
