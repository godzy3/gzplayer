//! 金属、液晶、つまみ、7 セグメント表示を図形で描く。

use std::f32::consts::FRAC_PI_2;

use eframe::egui::{Color32, Mesh, Painter, Pos2, Rect, Shape, Stroke, Vec2, pos2, vec2};

use egui_phosphor::regular as icon;

use super::spectrum::{BANDS, Bars};

pub const LCD: Color32 = Color32::from_rgb(0xA6, 0xEB, 0xFF);
pub const LCD_DIM: Color32 = Color32::from_rgb(0x5F, 0xB4, 0xCF);
pub const INK: Color32 = Color32::from_rgb(0xE8, 0xED, 0xF2);
pub const GLOW: Color32 = Color32::from_rgb(0x4F, 0xC3, 0xF7);
const METAL_TOP: Color32 = Color32::from_rgb(0x78, 0x7D, 0x85);
const METAL_BOTTOM: Color32 = Color32::from_rgb(0x33, 0x36, 0x3B);

fn gradient(painter: &Painter, rect: Rect, radius: f32, top: Color32, bottom: Color32) {
    let mut mesh = Mesh::default();
    let color_at = |y| top.lerp_to_gamma(bottom, (y - rect.top()) / rect.height());
    if radius == 0.0 {
        for (pos, color) in [
            (rect.left_top(), top),
            (rect.right_top(), top),
            (rect.right_bottom(), bottom),
            (rect.left_bottom(), bottom),
        ] {
            mesh.colored_vertex(pos, color);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
    } else {
        mesh.colored_vertex(rect.center(), color_at(rect.center().y));
        let corners = [
            (rect.right_bottom() - vec2(radius, radius), 0.0),
            (rect.left_bottom() + vec2(radius, -radius), FRAC_PI_2),
            (rect.left_top() + vec2(radius, radius), 2.0 * FRAC_PI_2),
            (rect.right_top() + vec2(-radius, radius), 3.0 * FRAC_PI_2),
        ];
        for (center, start) in corners {
            for step in 0..=8 {
                let angle = start + FRAC_PI_2 * step as f32 / 8.0;
                let point = center + radius * vec2(angle.cos(), angle.sin());
                mesh.colored_vertex(point, color_at(point.y));
            }
        }
        for i in 1..mesh.vertices.len() as u32 - 1 {
            mesh.add_triangle(0, i, i + 1);
        }
        mesh.add_triangle(0, mesh.vertices.len() as u32 - 1, 1);
    }
    painter.add(Shape::mesh(mesh));
}

fn strip(painter: &Painter, rect: Rect, y: f32, color: Color32) {
    painter.rect_filled(
        Rect::from_min_size(rect.left_top() + vec2(0.0, y), vec2(rect.width(), 1.0)),
        0,
        color,
    );
}

pub fn body(painter: &Painter, rect: Rect) {
    gradient(
        painter,
        rect,
        0.0,
        Color32::from_rgb(0x50, 0x54, 0x5A),
        Color32::from_rgb(0x26, 0x28, 0x2C),
    );
    for row in 1..rect.height() as u32 - 1 {
        let alpha = (5 + (row * 17 + row / 3) % 6) as u8;
        let color = if row % 2 == 0 {
            Color32::from_white_alpha(alpha)
        } else {
            Color32::from_black_alpha(alpha)
        };
        strip(painter, rect, row as f32, color);
    }
    strip(painter, rect, 0.0, Color32::from_white_alpha(77));
    strip(
        painter,
        rect,
        rect.height() - 1.0,
        Color32::from_black_alpha(128),
    );
}

pub fn screen(painter: &Painter, rect: Rect) {
    painter.rect_filled(rect, 4, Color32::from_black_alpha(153));
    let surface = rect.shrink(1.0);
    gradient(
        painter,
        surface,
        3.0,
        Color32::from_rgb(0x07, 0x14, 0x1C),
        Color32::from_rgb(0x0E, 0x2C, 0x3B),
    );
    let edge = Rect::from_min_max(surface.min, pos2(surface.right(), surface.center().y));
    painter
        .with_clip_rect(edge.intersect(painter.clip_rect()))
        .rect_filled(surface, 3, Color32::from_white_alpha(13));
    gradient(
        painter,
        Rect::from_min_size(
            surface.min + vec2(2.0, 0.0),
            vec2(surface.width() - 4.0, 3.0),
        ),
        0.0,
        Color32::from_black_alpha(153),
        Color32::TRANSPARENT,
    );
}

pub fn button(painter: &Painter, rect: Rect, radius: f32, lit: bool, hovered: bool, pressed: bool) {
    if lit {
        painter.rect_filled(
            rect.expand(1.0),
            (radius + 1.0).round() as u8,
            GLOW.gamma_multiply(0.22),
        );
    }
    painter.rect_filled(
        rect,
        radius.round() as u8,
        if lit {
            GLOW
        } else {
            Color32::from_rgb(20, 21, 23)
        },
    );
    let face = rect.shrink(1.0);
    let (mut top, mut bottom) = (METAL_TOP, METAL_BOTTOM);
    if hovered {
        top = top.lerp_to_gamma(Color32::WHITE, 0.16);
        bottom = bottom.lerp_to_gamma(Color32::WHITE, 0.12);
    }
    if pressed {
        std::mem::swap(&mut top, &mut bottom);
    }
    gradient(painter, face, radius - 1.0, top, bottom);
    let upper = Rect::from_min_max(face.min, pos2(face.right(), face.center().y));
    painter
        .with_clip_rect(upper.intersect(painter.clip_rect()))
        .rect_filled(
            face,
            (radius - 1.0).round() as u8,
            Color32::from_white_alpha(if pressed { 20 } else { 46 }),
        );
}

/// 再生・一時停止・前へ・次へを塗りつぶしの図形で描く。ほかの記号なら何もせず false を返す。
pub fn transport(painter: &Painter, center: Pos2, symbol: &str, enabled: bool) -> bool {
    let bar = |x0: f32, x1: f32, h: f32| vec![vec2(x0, -h), vec2(x1, -h), vec2(x1, h), vec2(x0, h)];
    let arrow = |x0: f32, x1: f32, h: f32| vec![vec2(x0, -h), vec2(x1, 0.0), vec2(x0, h)];
    let parts = match symbol {
        icon::PLAY => vec![arrow(-4.5, 7.5, 7.0)],
        icon::PAUSE => vec![bar(-5.5, -1.5, 6.5), bar(1.5, 5.5, 6.5)],
        icon::SKIP_BACK => vec![bar(-5.0, -3.0, 4.5), arrow(5.0, -3.0, 4.5)],
        icon::SKIP_FORWARD => vec![arrow(-5.0, 3.0, 4.5), bar(3.0, 5.0, 4.5)],
        _ => return false,
    };
    let ink = if enabled {
        INK
    } else {
        INK.gamma_multiply(0.38)
    };
    for (offset, color) in [(1.0, Color32::from_black_alpha(200)), (0.0, ink)] {
        for part in &parts {
            let points = part
                .iter()
                .map(|&point| center + point + vec2(0.0, offset))
                .collect();
            painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
    }
    true
}

pub fn slider(
    painter: &Painter,
    track: Rect,
    knob: Vec2,
    value: f32,
    hovered: bool,
    pressed: bool,
) {
    let x = track.left() + track.width() * value;
    painter.rect_filled(track, 3, Color32::from_rgb(13, 14, 16));
    let inside = track.shrink(1.0);
    gradient(
        painter,
        inside,
        2.0,
        Color32::BLACK,
        Color32::from_rgb(38, 41, 45),
    );
    let fill = Rect::from_min_max(inside.min, pos2(x.min(inside.right()), inside.bottom()));
    if fill.width() >= 2.0 {
        gradient(
            painter,
            fill,
            1.0,
            Color32::from_rgb(0x2E, 0x9F, 0xD6),
            Color32::from_rgb(0x7F, 0xDB, 0xFF),
        );
    }
    let thumb = Rect::from_center_size(pos2(x, track.center().y), knob);
    button(painter, thumb, 3.0, false, hovered, pressed);
    painter.vline(
        x,
        thumb.top() + 4.0..=thumb.bottom() - 4.0,
        Stroke::new(1.0, Color32::from_black_alpha(90)),
    );
}

pub fn lamp(painter: &Painter, center: Pos2, active: bool) {
    let color = Color32::from_rgb(0x6F, 0xE3, 0xFF);
    if active {
        painter.circle_filled(center, 4.0, color.gamma_multiply(0.16));
        painter.circle_filled(center, 2.8, color.gamma_multiply(0.35));
    }
    painter.circle_filled(
        center,
        1.7,
        if active {
            color
        } else {
            Color32::from_rgb(0x1A, 0x1C, 0x1F)
        },
    );
}

pub fn clock(painter: &Painter, rect: Rect, clock: &str) {
    const DIGITS: [u8; 10] = [0x3F, 0x06, 0x5B, 0x4F, 0x66, 0x6D, 0x7D, 0x07, 0x7F, 0x6F];
    let width: f32 = clock
        .bytes()
        .map(|ch| if ch == b':' { 5.0 } else { 11.0 })
        .sum();
    let scale = (rect.width() / (width - 2.0)).min(1.0);
    let mut x = rect.center().x - (width - 2.0) * scale / 2.0;
    let y = rect.center().y - 9.0 * scale;
    for ch in clock.bytes() {
        if ch == b':' {
            for offset in [6.0, 12.0] {
                painter.circle_filled(pos2(x + 1.5 * scale, y + offset * scale), scale, LCD);
            }
            x += 5.0 * scale;
        } else if ch.is_ascii_digit() {
            let mask = DIGITS[usize::from(ch - b'0')];
            for (i, (cx, cy, vertical)) in [
                (4.5, 1.0, false),
                (8.0, 4.9, true),
                (8.0, 13.1, true),
                (4.5, 17.0, false),
                (1.0, 13.1, true),
                (1.0, 4.9, true),
                (4.5, 9.0, false),
            ]
            .into_iter()
            .enumerate()
            {
                let center = pos2(x + cx * scale, y + cy * scale);
                let points = [
                    (-3.4, 0.0),
                    (-2.4, -1.0),
                    (2.4, -1.0),
                    (3.4, 0.0),
                    (2.4, 1.0),
                    (-2.4, 1.0),
                ]
                .into_iter()
                .map(|(dx, dy)| {
                    center
                        + scale
                            * if vertical {
                                vec2(-dy, dx)
                            } else {
                                vec2(dx, dy)
                            }
                })
                .collect();
                let color = if mask & (1 << i) != 0 {
                    LCD
                } else {
                    LCD.gamma_multiply(0.07)
                };
                painter.add(Shape::convex_polygon(points, color, Stroke::NONE));
            }
            x += 11.0 * scale;
        }
    }
}

pub fn spectrum(painter: &Painter, origin: Pos2, bars: &Bars) {
    const STEPS: usize = 16;
    const STEP: f32 = 2.0;
    for i in 0..BANDS {
        let x = origin.x + 4.0 * i as f32;
        let height = (bars.heights[i] * STEPS as f32).ceil() as usize;
        let peak = (bars.peaks[i] * STEPS as f32).ceil() as usize;
        for step in 1..=STEPS {
            let y = origin.y - STEP * step as f32;
            let color = if step == peak {
                LCD
            } else if step <= height {
                LCD_DIM.lerp_to_gamma(LCD, step as f32 / STEPS as f32)
            } else {
                LCD.gamma_multiply(0.07)
            };
            painter.rect_filled(Rect::from_min_size(pos2(x, y), vec2(3.0, 1.4)), 0, color);
        }
    }
}
