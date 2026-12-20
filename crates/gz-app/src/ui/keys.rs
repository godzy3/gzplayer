//! 検索欄の文字入力を優先してからプレイヤーのキー操作を処理する。

use eframe::egui::{self, Event, Key, Modifiers};

use crate::player::Player;

#[derive(Default)]
pub struct Keys {
    pub search: bool,
    pub escape: bool,
    pub back: bool,
    pub move_row: Option<(bool, bool)>,
    pub enter: bool,
    pub delete: bool,
    pub toggle_mini: bool,
}

pub fn read(ctx: &egui::Context, mini: bool, search_focused: bool, player: &mut Player) -> Keys {
    // メニューを閉じる Esc で、一覧まで前の画面に戻さない。
    let popup_open = egui::Popup::is_any_open(ctx);
    ctx.input_mut(|input| {
        let search = !mini
            && input.events.iter().any(|event| {
                matches!(
                    event, Event::Key { key: Key::F, modifiers, pressed: true, .. }
                        if modifiers.matches_exact(Modifiers::CTRL)
                )
            });
        let mut keys = Keys {
            search,
            ..Keys::default()
        };
        input.events.retain(|event| {
            let Event::Key {
                key,
                modifiers,
                pressed: true,
                repeat,
                ..
            } = event
            else {
                return true;
            };
            let plain = modifiers.matches_exact(Modifiers::NONE);
            let ctrl = modifiers.matches_exact(Modifiers::CTRL);
            let shift = modifiers.matches_exact(Modifiers::SHIFT);

            match key {
                Key::Escape if popup_open => return true,
                Key::F if search && ctrl => {}
                Key::M if ctrl => keys.toggle_mini |= !repeat,
                Key::Escape if !mini && plain => keys.escape |= !repeat,
                Key::ArrowLeft if !mini && modifiers.matches_exact(Modifiers::ALT) => {
                    keys.back |= !repeat
                }
                _ if search_focused || search => return true,
                Key::ArrowLeft if ctrl => player.previous(),
                Key::ArrowRight if ctrl => player.next(),
                Key::ArrowUp if ctrl => player.set_volume(player.volume() + 0.02),
                Key::ArrowDown if ctrl => player.set_volume(player.volume() - 0.02),
                Key::Space if plain => {
                    if !repeat {
                        player.toggle_play();
                    }
                }
                Key::ArrowLeft if plain => player.seek_relative(false),
                Key::ArrowRight if plain => player.seek_relative(true),
                Key::ArrowDown | Key::ArrowUp if !mini && (plain || shift) => {
                    keys.move_row = Some((*key == Key::ArrowDown, shift));
                }
                Key::Enter if !mini && plain && !popup_open => keys.enter |= !repeat,
                Key::Delete if !mini && plain && !popup_open => keys.delete |= !repeat,
                _ => return true,
            }
            false
        });
        keys
    })
}
