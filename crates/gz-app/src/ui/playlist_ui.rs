//! 自作プレイリストの名前入力と、プレイリストのメニュー。

use eframe::egui::{self, FontId, Key, Popup, PopupCloseBehavior, Rect, Ui};
use gz_library::{LibraryIndex, TrackId, user_playlists::UserPlaylists};

use super::super::catalog::Location;
use super::theme::SMALL;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::ui) enum PlaylistRef {
    User(u64),
    ITunes(usize),
}

impl PlaylistRef {
    pub fn from_location(index: &LibraryIndex, location: &Location) -> Option<Self> {
        match location {
            Location::UserPlaylist(id) => Some(Self::User(*id)),
            Location::Playlist { pid, id } => index
                .playlists()
                .iter()
                .position(|list| {
                    !list.folder
                        && if pid.is_empty() {
                            list.id == *id
                        } else {
                            list.persistent_id == *pid
                        }
                })
                .map(Self::ITunes),
            _ => None,
        }
    }

    pub fn track_ids(self, index: &LibraryIndex, playlists: &UserPlaylists) -> Vec<TrackId> {
        match self {
            Self::User(id) => playlists
                .get(id)
                .into_iter()
                .flat_map(|list| list.tracks.iter())
                .filter_map(|pid| index.track_by_pid(pid).map(|track| track.id))
                .collect(),
            Self::ITunes(i) => index.playlists()[i].track_ids.clone(),
        }
    }
}

pub(in crate::ui) enum PlaylistCommand {
    Play,
    Rename,
    Duplicate,
    Export,
    Delete,
}

pub(in crate::ui) struct NameEdit {
    pub target: Option<u64>,
    text: String,
    pub focus: bool,
}

impl NameEdit {
    pub fn new(target: Option<u64>, name: &str) -> Self {
        Self {
            target,
            text: name.into(),
            focus: true,
        }
    }

    pub fn show(&mut self, ui: &mut Ui, rect: Rect) -> Option<String> {
        let id = ui.make_persistent_id(("playlist-name", self.target));
        let focus = std::mem::take(&mut self.focus);
        if focus {
            ui.memory_mut(|memory| memory.request_focus(id));
        }
        let mut output = egui::TextEdit::singleline(&mut self.text)
            .id(id)
            .hint_text("プレイリスト名")
            .font(FontId::proportional(SMALL))
            .desired_width(rect.width())
            .show(&mut ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(*ui.layout())));
        if focus {
            let end = self.text.chars().count();
            output
                .state
                .cursor
                .set_char_range(Some(egui::text::CCursorRange::two(
                    egui::text::CCursor::new(0),
                    egui::text::CCursor::new(end),
                )));
            output.state.store(ui.ctx(), id);
        }
        (output.response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)))
            .then(|| self.text.trim().to_owned())
    }
}

pub(in crate::ui) fn menu(
    response: &egui::Response,
    list: PlaylistRef,
    context: bool,
) -> Option<PlaylistCommand> {
    let popup = if context {
        Popup::context_menu(response)
    } else {
        Popup::menu(response)
    }
    .close_behavior(PopupCloseBehavior::CloseOnClickOutside);
    let key = response.id.with("confirm-playlist-delete");
    if !popup.is_open() || response.secondary_clicked() || response.clicked() {
        response.ctx.data_mut(|data| data.remove::<bool>(key));
    }
    popup
        .show(|ui| {
            let user = matches!(list, PlaylistRef::User(_));
            let operations = [
                ("再生", PlaylistCommand::Play),
                if user {
                    ("名前を変更", PlaylistCommand::Rename)
                } else {
                    ("複製して自作にする", PlaylistCommand::Duplicate)
                },
                ("M3U8 に書き出す", PlaylistCommand::Export),
            ];
            for (label, command) in operations {
                if ui.button(label).clicked() {
                    ui.close();
                    return Some(command);
                }
            }
            if user {
                let armed = ui.data(|data| data.get_temp::<bool>(key).unwrap_or(false));
                if ui
                    .button(if armed {
                        "もう一度押すと削除"
                    } else {
                        "削除"
                    })
                    .clicked()
                {
                    if armed {
                        ui.close();
                        return Some(PlaylistCommand::Delete);
                    }
                    ui.data_mut(|data| data.insert_temp(key, true));
                    ui.ctx().request_repaint();
                }
            }
            None
        })
        .and_then(|output| output.inner)
}
