//! 浅色现代卡片风配色

use egui::{Color32, Rounding, Stroke};

pub const BG: Color32 = Color32::from_rgb(0xF4, 0xF5, 0xF7);
pub const CARD: Color32 = Color32::WHITE;
pub const ACCENT: Color32 = Color32::from_rgb(0x25, 0x63, 0xEB);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0xE8, 0xEF, 0xFF);
pub const TEXT: Color32 = Color32::from_rgb(0x1F, 0x29, 0x37);
pub const MUTED: Color32 = Color32::from_rgb(0x6B, 0x72, 0x80);
pub const OK: Color32 = Color32::from_rgb(0x15, 0x9F, 0x4C);
pub const WARN: Color32 = Color32::from_rgb(0xD9, 0x77, 0x06);
pub const DANGER: Color32 = Color32::from_rgb(0xDC, 0x26, 0x26);
pub const BORDER: Color32 = Color32::from_rgb(0xE5, 0xE7, 0xEB);
pub const CONSOLE_BG: Color32 = Color32::from_rgb(0x11, 0x18, 0x27);

pub fn install(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.visuals = egui::Visuals::light();
    style.visuals.panel_fill = BG;
    style.visuals.window_fill = CARD;
    style.visuals.extreme_bg_color = CARD;
    style.visuals.faint_bg_color = Color32::from_rgb(0xFA, 0xFA, 0xFB);
    style.visuals.override_text_color = Some(TEXT);
    style.visuals.selection.bg_fill = ACCENT_SOFT;
    style.visuals.selection.stroke = Stroke::new(1.0f32, ACCENT);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0f32, BORDER);
    style.visuals.widgets.inactive.rounding = Rounding::same(8.0);
    style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(0xF7, 0xF8, 0xFA);
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0f32, BORDER);
    style.visuals.widgets.hovered.rounding = Rounding::same(8.0);
    style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(0xEF, 0xF4, 0xFF);
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0f32, ACCENT);
    style.visuals.widgets.active.rounding = Rounding::same(8.0);
    style.visuals.widgets.active.bg_fill = ACCENT_SOFT;
    style.visuals.window_rounding = Rounding::same(14.0);
    style.visuals.window_shadow = egui::epaint::Shadow {
        offset: egui::vec2(0.0, 8.0),
        blur: 24.0,
        spread: 0.0,
        color: Color32::from_black_alpha(28),
    };
    ctx.set_style(style);
}

pub fn card_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(CARD)
        .stroke(Stroke::new(1.0f32, BORDER))
        .rounding(Rounding::same(12.0))
        .inner_margin(egui::Margin::same(14.0))
}


pub fn primary(text: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text).color(Color32::WHITE).strong())
        .fill(ACCENT)
        .rounding(Rounding::same(8.0))
}

pub fn ghost(text: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text).color(TEXT))
        .fill(CARD)
        .stroke(Stroke::new(1.0f32, BORDER))
        .rounding(Rounding::same(8.0))
}

pub fn danger(text: &str) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text).color(Color32::WHITE).strong())
        .fill(DANGER)
        .rounding(Rounding::same(8.0))
}

pub fn chip(ui: &mut egui::Ui, text: &str, color: Color32, bg: Color32) {
    egui::Frame::none()
        .fill(bg)
        .rounding(Rounding::same(20.0))
        .inner_margin(egui::Margin {
            left: 8.0,
            right: 8.0,
            top: 2.0,
            bottom: 2.0,
        })
        .show(ui, |ui| {
            ui.label(egui::RichText::new(text).size(12.0).color(color));
        });
}

pub fn kv(ui: &mut egui::Ui, key: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.add_sized(
            [96.0, 18.0],
            egui::Label::new(egui::RichText::new(key).size(13.0).color(MUTED)),
        );
        ui.label(egui::RichText::new(value).size(13.0).color(TEXT));
    });
}

/// 浮起卡片（无描边，轻阴影）
pub fn float_card() -> egui::Frame {
    egui::Frame::none()
        .fill(CARD)
        .rounding(Rounding::same(14.0))
        .shadow(egui::epaint::Shadow {
            offset: egui::vec2(0.0, 2.0),
            blur: 10.0,
            spread: 0.0,
            color: Color32::from_black_alpha(14),
        })
        .inner_margin(egui::Margin::same(16.0))
}

/// 分组小标题：左侧一条强调色竖线
pub fn section(ui: &mut egui::Ui, text: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(3.0, 15.0), egui::Sense::hover());
        ui.painter()
            .rect_filled(rect, Rounding::same(2.0), ACCENT);
        ui.label(egui::RichText::new(text).size(13.5).strong().color(TEXT));
    });
}

pub enum Icon {
    Monitor,
    Disc,
    Globe,
    Chart,
    Info,
}

/// 线性小图标（纯矢量绘制，不依赖图标字体）
pub fn paint_icon(painter: &egui::Painter, rect: egui::Rect, icon: Icon, color: Color32) {
    let s = rect.width().min(rect.height());
    let c = rect.center();
    let w = (s * 0.09).max(1.4);
    let stroke = Stroke::new(w, color);
    let r = egui::Rect::from_center_size(c, egui::vec2(s * 0.72, s * 0.56));
    match icon {
        Icon::Monitor => {
            painter.rect_stroke(r, Rounding::same(s * 0.12), stroke);
            painter.line_segment(
                [
                    egui::pos2(c.x, r.max.y),
                    egui::pos2(c.x, r.max.y + s * 0.12),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(c.x - s * 0.16, r.max.y + s * 0.12),
                    egui::pos2(c.x + s * 0.16, r.max.y + s * 0.12),
                ],
                stroke,
            );
        }
        Icon::Disc => {
            painter.circle_stroke(c, s * 0.32, stroke);
            painter.circle_stroke(c, s * 0.1, stroke);
        }
        Icon::Globe => {
            painter.circle_stroke(c, s * 0.32, stroke);
            let top = egui::pos2(c.x, c.y - s * 0.32);
            let bottom = egui::pos2(c.x, c.y + s * 0.32);
            painter.line_segment([top, bottom], stroke);
            painter.line_segment(
                [
                    egui::pos2(c.x - s * 0.32, c.y),
                    egui::pos2(c.x + s * 0.32, c.y),
                ],
                stroke,
            );
        }
        Icon::Chart => {
            let base = r.max.y;
            for (i, h) in [0.36f32, 0.62, 0.46].iter().enumerate() {
                let x = r.min.x + s * 0.12 + i as f32 * s * 0.18;
                let bw = s * 0.11;
                let bh = s * h;
                painter.rect_filled(
                    egui::Rect::from_min_max(
                        egui::pos2(x, base - bh),
                        egui::pos2(x + bw, base),
                    ),
                    Rounding::same(1.5),
                    color,
                );
            }
        }
        Icon::Info => {
            painter.circle_stroke(c, s * 0.32, stroke);
            painter.circle_filled(egui::pos2(c.x, c.y - s * 0.14), w * 0.9, color);
            painter.line_segment(
                [
                    egui::pos2(c.x, c.y - s * 0.02),
                    egui::pos2(c.x, c.y + s * 0.16),
                ],
                stroke,
            );
        }
    }
}

/// 环形仪表（资源监视页）
pub fn gauge(ui: &mut egui::Ui, size: f32, frac: f32, color: Color32, center_text: &str) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    let radius = size * 0.42;
    let width = size * 0.12;
    p.circle_stroke(c, radius, Stroke::new(width, Color32::from_rgb(0xEE, 0xF0, 0xF3)));
    let frac = frac.clamp(0.0, 1.0);
    if frac > 0.001 {
        let start = -std::f32::consts::FRAC_PI_2;
        let end = start + std::f32::consts::TAU * frac;
        let mut pts = Vec::new();
        let steps = 48;
        for i in 0..=steps {
            let a = start + (end - start) * (i as f32 / steps as f32);
            pts.push(egui::pos2(c.x + radius * a.cos(), c.y + radius * a.sin()));
        }
        p.add(egui::Shape::line(pts, Stroke::new(width, color)));
    }
    p.text(
        c,
        egui::Align2::CENTER_CENTER,
        center_text,
        egui::FontId::proportional(size * 0.22),
        TEXT,
    );
}

/// 细进度条
pub fn bar(ui: &mut egui::Ui, frac: f32, color: Color32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 8.0), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, Rounding::same(4.0), Color32::from_rgb(0xEE, 0xF0, 0xF3));
    let mut f = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * frac.clamp(0.0, 1.0), rect.height()));
    f.max.y = rect.max.y;
    if f.width() > 1.0 {
        p.rect_filled(f, Rounding::same(4.0), color);
    }
}

/// 状态点
pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(9.0, 9.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

