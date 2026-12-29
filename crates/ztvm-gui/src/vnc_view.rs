//! 内嵌显示：把 QEMU 的 VNC 画面画在 egui 里，并转发键盘鼠标。

use crate::theme;
use egui::{Color32, ColorImage, Key, PointerButton, RichText, TextureHandle, TextureOptions};
use std::sync::atomic::Ordering;
use ztvm_core::vnc::{self, Vnc};

pub struct VncView {
    pub vnc: Option<Vnc>,
    tex: Option<TextureHandle>,
    tex_size: (u32, u32),
    last_seq: u64,
    /// 键盘被"抓进"虚拟机：点一下画面进入，Esc 退出
    pub captured: bool,
    last_mask: u8,
}

impl Default for VncView {
    fn default() -> Self {
        Self::new()
    }
}

impl VncView {
    pub fn new() -> Self {
        Self {
            vnc: None,
            tex: None,
            tex_size: (0, 0),
            last_seq: 0,
            captured: false,
            last_mask: 0,
        }
    }

    pub fn attach(&mut self, port: u16) {
        self.vnc = Some(Vnc::connect(port));
        self.tex = None;
        self.last_seq = 0;
        self.captured = false;
    }

    pub fn detach(&mut self) {
        self.vnc = None;
        self.captured = false;
    }

    pub fn show(&mut self, ui: &mut egui::Ui, running: bool) {
        let Some(vnc) = self.vnc.as_ref() else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(if running {
                        "正在连接画面…"
                    } else {
                        "虚拟机未运行，启动后这里显示画面"
                    })
                    .size(13.0)
                    .color(theme::MUTED),
                );
            });
            return;
        };

        if vnc.closed() {
            let err = vnc.error_text().unwrap_or_else(|| "连接已断开".into());
            ui.add_space(20.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("画面连接已断开").size(13.0).color(theme::DANGER));
                ui.label(RichText::new(err).size(12.0).color(theme::MUTED));
            });
            return;
        }

        let (w, h, seq, data) = {
            let g = vnc.fb.lock().unwrap();
            (g.w, g.h, g.seq, g.data.clone())
        };
        if w == 0 || h == 0 {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.label(RichText::new("等待第一帧画面…").size(13.0).color(theme::MUTED));
            });
            return;
        }

        if seq != self.last_seq || self.tex.is_none() || self.tex_size != (w, h) {
            let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &data);
            match self.tex.as_mut() {
                Some(t) if self.tex_size == (w, h) => {
                    t.set(img, TextureOptions::LINEAR);
                }
                _ => {
                    self.tex = Some(ui.ctx().load_texture(
                        "vnc-frame",
                        img,
                        TextureOptions::LINEAR,
                    ));
                }
            }
            self.tex_size = (w, h);
            self.last_seq = seq;
        }

        // 工具条
        ui.horizontal(|ui| {
            let (label, color) = if vnc.connected() {
                ("已连接", theme::OK)
            } else {
                ("连接中…", theme::WARN)
            };
            theme::chip(ui, label, color, Color32::from_rgb(0xE7, 0xF8, 0xEC));
            ui.label(
                RichText::new(format!("{} × {}", w, h))
                    .size(12.0)
                    .color(theme::MUTED),
            );
            if ui.add(theme::ghost("Ctrl+Alt+Del")).clicked() {
                send_ctrl_alt_del(vnc);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.captured {
                    if ui.add(theme::ghost("释放键盘 (Esc)")).clicked() {
                        self.captured = false;
                    }
                } else if ui.add(theme::ghost("抓取键盘")).clicked() {
                    self.captured = true;
                }
                ui.label(
                    RichText::new(if self.captured {
                        "键盘已抓取，Esc 释放"
                    } else {
                        "点击画面即可用键盘"
                    })
                    .size(11.5)
                    .color(theme::MUTED),
                );
            });
        });
        ui.add_space(4.0);

        // 画面区域：按比例放进可用空间
        let avail = ui.available_size();
        let scale = (avail.x / w as f32).min(avail.y / h as f32).max(0.05);
        let size = egui::vec2(w as f32 * scale, h as f32 * scale);
        let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click_and_drag());

        // 画帧
        if let Some(tex) = self.tex.as_ref() {
            ui.painter().image(
                tex.id(),
                rect,
                egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        // 未抓取键盘时画一圈提示边
        if !self.captured && resp.hovered() {
            ui.painter()
                .rect_stroke(rect, egui::Rounding::same(2.0), egui::Stroke::new(1.0f32, theme::ACCENT));
        }

        // 点击进入抓取
        if resp.clicked() {
            self.captured = true;
            resp.request_focus();
        }

        let to_guest = |p: egui::Pos2| -> (u16, u16) {
            let fx = ((p.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
            let fy = ((p.y - rect.min.y) / rect.height()).clamp(0.0, 1.0);
            (
                (fx * w as f32).min(w as f32 - 1.0) as u16,
                (fy * h as f32).min(h as f32 - 1.0) as u16,
            )
        };

        // 鼠标：位置 + 按键掩码
        let (pos, buttons, scroll) = ui.input(|i| {
            (
                i.pointer.hover_pos(),
                i.pointer.button_down(PointerButton::Primary) as u8
                    | ((i.pointer.button_down(PointerButton::Secondary) as u8) << 2)
                    | ((i.pointer.button_down(PointerButton::Middle) as u8) << 1),
                i.raw_scroll_delta.y,
            )
        });
        if let Some(p) = pos {
            let inside = rect.contains(p);
            if inside || self.captured {
                let (gx, gy) = to_guest(p);
                if inside && (self.last_mask != buttons || resp.hovered()) {
                    vnc.pointer(gx, gy, buttons);
                    self.last_mask = buttons;
                }
                if inside && scroll.abs() > 0.1 {
                    let steps = (scroll / 50.0).round().clamp(-3.0, 3.0) as i32;
                    for _ in 0..steps.abs() {
                        vnc.wheel(gx, gy, buttons, steps > 0);
                    }
                }
            }
        }

        // 键盘
        if self.captured {
            let events = ui.input(|i| i.events.clone());
            for ev in events {
                if let egui::Event::Key {
                    key,
                    pressed,
                    repeat,
                    modifiers,
                    ..
                } = ev
                {
                    if repeat {
                        continue;
                    }
                    if key == Key::Escape && pressed {
                        self.captured = false;
                        continue;
                    }
                    let Some((keysym, needs_shift)) = map_key(key) else {
                        continue;
                    };
                    let shift = modifiers.shift || needs_shift;
                    if shift {
                        vnc.key(vnc::keysym_named("Shift"), true);
                    }
                    vnc.key(keysym, pressed);
                    if shift {
                        vnc.key(vnc::keysym_named("Shift"), false);
                    }
                }
            }
            ui.ctx().request_repaint();
        }

        // 有更新就重绘
        let cur = vnc.fb.lock().map(|g| g.seq).unwrap_or(0);
        if cur != self.last_seq {
            ui.ctx().request_repaint();
        } else {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(60));
        }
        let _ = vnc.state.load(Ordering::Relaxed);
    }
}

fn send_ctrl_alt_del(vnc: &Vnc) {
    vnc.key(vnc::keysym_named("Control"), true);
    vnc.key(vnc::keysym_named("Alt"), true);
    vnc.key(vnc::keysym_named("Delete"), true);
    vnc.key(vnc::keysym_named("Delete"), false);
    vnc.key(vnc::keysym_named("Alt"), false);
    vnc.key(vnc::keysym_named("Control"), false);
}

/// egui 按键 → (X11 keysym, 是否要额外按 Shift)
fn map_key(key: Key) -> Option<(u32, bool)> {
    let named = |n: &str| Some((vnc::keysym_named(n), false));
    match key {
        Key::Enter => named("Return"),
        Key::Backspace => named("BackSpace"),
        Key::Tab => named("Tab"),
        Key::Escape => named("Escape"),
        Key::Delete => named("Delete"),
        Key::Insert => named("Insert"),
        Key::Home => named("Home"),
        Key::End => named("End"),
        Key::PageUp => named("PageUp"),
        Key::PageDown => named("PageDown"),
        Key::ArrowLeft => named("Left"),
        Key::ArrowRight => named("Right"),
        Key::ArrowUp => named("Up"),
        Key::ArrowDown => named("Down"),
        Key::Space => named("Space"),
        Key::F1 => named("F1"),
        Key::F2 => named("F2"),
        Key::F3 => named("F3"),
        Key::F4 => named("F4"),
        Key::F5 => named("F5"),
        Key::F6 => named("F6"),
        Key::F7 => named("F7"),
        Key::F8 => named("F8"),
        Key::F9 => named("F9"),
        Key::F10 => named("F10"),
        Key::F11 => named("F11"),
        Key::F12 => named("F12"),
        Key::A => Some((b'a' as u32, false)),
        Key::B => Some((b'b' as u32, false)),
        Key::C => Some((b'c' as u32, false)),
        Key::D => Some((b'd' as u32, false)),
        Key::E => Some((b'e' as u32, false)),
        Key::F => Some((b'f' as u32, false)),
        Key::G => Some((b'g' as u32, false)),
        Key::H => Some((b'h' as u32, false)),
        Key::I => Some((b'i' as u32, false)),
        Key::J => Some((b'j' as u32, false)),
        Key::K => Some((b'k' as u32, false)),
        Key::L => Some((b'l' as u32, false)),
        Key::M => Some((b'm' as u32, false)),
        Key::N => Some((b'n' as u32, false)),
        Key::O => Some((b'o' as u32, false)),
        Key::P => Some((b'p' as u32, false)),
        Key::Q => Some((b'q' as u32, false)),
        Key::R => Some((b'r' as u32, false)),
        Key::S => Some((b's' as u32, false)),
        Key::T => Some((b't' as u32, false)),
        Key::U => Some((b'u' as u32, false)),
        Key::V => Some((b'v' as u32, false)),
        Key::W => Some((b'w' as u32, false)),
        Key::X => Some((b'x' as u32, false)),
        Key::Y => Some((b'y' as u32, false)),
        Key::Z => Some((b'z' as u32, false)),
        Key::Num0 => Some((b'0' as u32, false)),
        Key::Num1 => Some((b'1' as u32, false)),
        Key::Num2 => Some((b'2' as u32, false)),
        Key::Num3 => Some((b'3' as u32, false)),
        Key::Num4 => Some((b'4' as u32, false)),
        Key::Num5 => Some((b'5' as u32, false)),
        Key::Num6 => Some((b'6' as u32, false)),
        Key::Num7 => Some((b'7' as u32, false)),
        Key::Num8 => Some((b'8' as u32, false)),
        Key::Num9 => Some((b'9' as u32, false)),
        Key::Minus => Some((b'-' as u32, false)),
        Key::Plus => Some((b'=' as u32, true)),
        Key::Equals => Some((b'=' as u32, false)),
        Key::Comma => Some((b',' as u32, false)),
        Key::Period => Some((b'.' as u32, false)),
        Key::Slash => Some((b'/' as u32, false)),
        Key::Semicolon => Some((b';' as u32, false)),
        Key::Quote => Some((b'\'' as u32, false)),
        Key::Backslash => Some((b'\\' as u32, false)),
        Key::OpenBracket => Some((b'[' as u32, false)),
        Key::CloseBracket => Some((b']' as u32, false)),
        Key::Backtick => Some((b'`' as u32, false)),
        _ => None,
    }
}
