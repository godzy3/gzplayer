//! 画面全体で使う配色と文字の大きさ。

use eframe::egui::{self, Color32, FontId, Pos2, Rect, Response, Ui, Vec2, text::LayoutJob};

pub const BACKGROUND: Color32 = Color32::from_rgb(0x17, 0x18, 0x1A);
pub const SURFACE: Color32 = Color32::from_rgb(0x1F, 0x20, 0x23);
pub const HOVER: Color32 = Color32::from_rgb(0x2A, 0x2B, 0x2F);
pub const SELECTED: Color32 = Color32::from_rgb(0x33, 0x34, 0x3A);
pub const TEXT: Color32 = Color32::from_rgb(0xE6, 0xE6, 0xE6);
pub const SECONDARY: Color32 = Color32::from_rgb(0x8B, 0x8D, 0x93);
pub const DISABLED: Color32 = Color32::from_rgb(0x55, 0x57, 0x5D);
pub const ACCENT: Color32 = Color32::from_rgb(0x7F, 0xB4, 0xA2);

pub const BODY: f32 = 13.0;
pub const SMALL: f32 = 11.0;
pub const TITLE: f32 = 14.0;
pub const ROW: f32 = 24.0;
pub const TWO_LINES: f32 = 38.0;
pub const MARGIN: i8 = 8;
pub const RADIUS: u8 = 4;

pub fn install(ctx: &egui::Context) {
    use egui::{CornerRadius, Stroke, TextStyle};

    let mut style = egui::Style::default();
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(BODY));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(BODY));
    style
        .text_styles
        .insert(TextStyle::Small, FontId::proportional(SMALL));
    style.spacing.item_spacing = Vec2::new(4.0, 2.0);
    style.spacing.interact_size.y = ROW;
    style.spacing.slider_width = 52.0;
    style.spacing.scroll.bar_width = 5.0;
    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = SURFACE;
    visuals.selection.bg_fill = SELECTED;
    visuals.selection.stroke = Stroke::new(1.0, TEXT);
    visuals.window_stroke = Stroke::NONE;
    visuals.window_shadow = egui::Shadow::NONE;
    visuals.popup_shadow = egui::Shadow::NONE;
    visuals.window_corner_radius = CornerRadius::same(RADIUS);
    for (widget, fill) in [
        (&mut visuals.widgets.noninteractive, BACKGROUND),
        (&mut visuals.widgets.inactive, SURFACE),
        (&mut visuals.widgets.hovered, HOVER),
        (&mut visuals.widgets.active, SELECTED),
        (&mut visuals.widgets.open, SELECTED),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke.color = TEXT;
        widget.corner_radius = CornerRadius::same(RADIUS);
        widget.expansion = 0.0;
    }
    style.visuals = visuals;
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.set_style_of(egui::Theme::Dark, style);
}

pub fn icon_button(ui: &mut Ui, icon: &str, tip: &str, size: f32, active: bool) -> Response {
    // 本文フォントの行の高さに引きずられないよう、字形そのものを中央に置く。
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(size + 11.0, 26.0), egui::Sense::click());
    paint_button_icon(ui, rect, &response, icon, size, active);
    response.on_disabled_hover_text(tip).on_hover_text(tip)
}

pub fn paint_button_icon(
    ui: &Ui,
    rect: Rect,
    response: &Response,
    icon: &str,
    size: f32,
    active: bool,
) {
    if response.is_pointer_button_down_on() {
        ui.painter().rect_filled(rect, RADIUS, SELECTED);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, RADIUS, HOVER);
    }
    let color = if active { ACCENT } else { TEXT };
    let galley = ui.fonts_mut(|fonts| {
        fonts.layout_no_wrap(icon.to_owned(), FontId::proportional(size), color)
    });
    let pos = rect.center() - galley.mesh_bounds.center().to_vec2();
    ui.painter().galley(pos, galley, color);
}

pub fn label(ui: &mut Ui, text: impl Into<String>, size: f32, color: Color32) {
    let text = text.into();
    let response = ui.add(
        egui::Label::new(egui::RichText::new(&text).size(size).color(color))
            .truncate()
            .selectable(false),
    );
    if response.hovered()
        && ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(text.clone(), FontId::proportional(size), color)
                .size()
                .x
                > response.rect.width() + 0.5
        })
    {
        response.on_hover_text(text);
    }
}

/// 1 行を矩形内に描き、省略した場合に true を返す。
pub fn paint_text(
    ui: &Ui,
    rect: Rect,
    text: &str,
    font: FontId,
    color: Color32,
    right: bool,
) -> bool {
    if rect.width() <= 0.0 {
        return !text.is_empty();
    }
    let mut job = LayoutJob::simple_singleline(text.to_owned(), font, color);
    job.wrap.max_width = rect.width();
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    job.break_on_newline = false;
    let galley = ui.fonts_mut(|fonts| fonts.layout_job(job));
    let elided = galley.elided;
    let x = if right {
        rect.right() - galley.size().x
    } else {
        rect.left()
    };
    let y = rect.center().y - 0.5 * galley.size().y;
    ui.painter().galley(Pos2::new(x, y), galley, color);
    elided
}

pub fn clock(ms: u64) -> String {
    let seconds = ms / 1_000;
    if seconds >= 3_600 {
        format!(
            "{}:{:02}:{:02}",
            seconds / 3_600,
            seconds / 60 % 60,
            seconds % 60
        )
    } else {
        format!("{}:{:02}", seconds / 60, seconds % 60)
    }
}
