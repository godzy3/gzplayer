//! 画面を出さずに、本物の `App` をマウスとキーで操作する。

use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{Event, Key, Modifiers, PointerButton, Pos2, pos2};
use egui_kittest::Harness;
use gz_audio::Engine;

use super::App;
use crate::player::PlayItem;
use crate::settings::{AppState, Settings};

struct Screen<'a> {
    harness: Harness<'a, App>,
}

impl Screen<'_> {
    fn open(library: Option<PathBuf>, dir: &Path, engine: Option<Engine>, render: bool) -> Self {
        let dir = dir.to_owned();
        let settings = Settings {
            library_path: library,
            ..Settings::default()
        };
        let state = AppState {
            volume: 0.0,
            ..AppState::load(&dir)
        };
        let mut builder = Harness::builder()
            .with_size([360.0, 540.0])
            .with_step_dt(0.02);
        if render {
            // 曲名には日本語フォントに無い文字もありうる。
            builder = builder.wgpu().allow_missing_glyphs();
        }
        let harness = builder.build_eframe(move |cc| {
            cc.egui_ctx.set_fonts(super::fonts::load());
            App::new(&cc.egui_ctx, Some(dir), settings, state, engine)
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

/// 手元のライブラリを読み取り専用で開き、主な画面を画像に残す。
/// `GZPLAYER_TOUR=<出力先> cargo test -p gz-app tour -- --ignored`
#[test]
#[ignore = "手元のライブラリと GPU が要る"]
fn tour() {
    let out = PathBuf::from(std::env::var_os("GZPLAYER_TOUR").expect("GZPLAYER_TOUR"));
    let dir = tempfile::tempdir().unwrap();
    let mut s = Screen::open(None, dir.path(), Engine::spawn().ok(), true);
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
         <key>Tracks</key><dict>{tracks}</dict><key>Playlists</key><array/></dict></plist>"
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
