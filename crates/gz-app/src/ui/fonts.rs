//! 日本語の本文と Phosphor のアイコンを登録する。

use std::env;
use std::path::PathBuf;

use eframe::egui::{FontData, FontDefinitions, FontFamily};
use egui_phosphor::Variant;

pub fn load() -> FontDefinitions {
    for_system_root(env::var_os("SystemRoot").map(PathBuf::from))
}

pub(super) fn for_system_root(root: Option<PathBuf>) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    if let Some(root) = root
        && let Some(bytes) = ["YuGothR.ttc", "meiryo.ttc", "msgothic.ttc"]
            .iter()
            .find_map(|name| std::fs::read(root.join("Fonts").join(name)).ok())
    {
        let mut font = FontData::from_owned(bytes);
        font.index = 0;
        // 游ゴシックは行の中で上に寄るため、少し下げる。
        font.tweak.y_offset_factor = 0.18;
        fonts.font_data.insert("japanese".into(), font.into());
        fonts
            .families
            .entry(FontFamily::Proportional)
            .or_default()
            .insert(0, "japanese".into());
        // 時間と曲数は等幅の数字で揃え、「曲」などは本文と同じ字形にする。
        fonts
            .families
            .entry(FontFamily::Monospace)
            .or_default()
            .insert(1, "japanese".into());
    }
    egui_phosphor::add_font_bytes_as_family(&mut fonts, "phosphor", Variant::Regular.font_bytes());
    fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .push("phosphor".into());
    fonts
}
