//! 新建虚拟机三步向导

use crate::theme;
use egui::{Color32, RichText};
use std::path::PathBuf;
use ztvm_core::{Arch, Engine, PortForward, VmConfig, VmConfig as Cfg};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Disk,  // 新建空白磁盘（后续自行装系统）
    Iso,   // 安装 ISO
    Image, // 直接使用已有磁盘镜像
}

pub struct Wizard {
    pub step: usize,
    pub name: String,
    pub arch: Arch,
    pub media_kind: MediaKind,
    pub media_path: Option<PathBuf>,
    pub cpus: u8,
    pub mem_mb: u32,
    pub disk_gb: u32,
    pub accel: bool,
    pub headless: bool,
    pub boot_disk_first: bool,
    pub ports: Vec<PortForward>,
    pub error: Option<String>,
}

impl Default for Wizard {
    fn default() -> Self {
        Self {
            step: 0,
            name: format!("虚拟机{}", default_index()),
            arch: Arch::X86_64,
            media_kind: MediaKind::Iso,
            media_path: None,
            cpus: 2,
            mem_mb: 2048,
            disk_gb: 40,
            accel: true,
            headless: false,
            boot_disk_first: false,
            ports: Vec::new(),
            error: None,
        }
    }
}

fn default_index() -> usize {
    VmConfig::load_all().map(|v| v.len()).unwrap_or(0) + 1
}

fn valid_name(name: &str) -> Result<(), String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("请填写虚拟机名称".into());
    }
    if n.chars().count() > 40 {
        return Err("名称不要超过 40 个字".into());
    }
    if n.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
        return Err("名称里不能有 \\ / : * ? \" < > | 这些符号".into());
    }
    Ok(())
}

impl Wizard {
    /// 返回 Some(Ok(())) 表示已完成创建
    pub fn show(&mut self, ctx: &egui::Context, engine: Option<&Engine>) -> Option<Result<String, String>> {
        let mut result = None;
        let mut open = true;
        egui::Window::new("新建虚拟机")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(600.0)
            .frame(theme::card_frame())
            .show(ctx, |ui| {
                self.steps_bar(ui);
                ui.add_space(6.0);
                ui.add(egui::Separator::default().spacing(12.0));
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .max_height(440.0)
                    .show(ui, |ui| match self.step {
                        0 => self.step_basic(ui),
                        1 => self.step_hardware(ui, engine),
                        _ => self.step_network(ui),
                    });

                if let Some(err) = self.error.as_ref() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).color(theme::DANGER).size(13.0));
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if self.step > 0 {
                        if ui.add(theme::ghost("← 上一步")).clicked() {
                            self.step -= 1;
                            self.error = None;
                        }
                    } else {
                        if ui.add(theme::ghost("取消")).clicked() {
                            result = Some(Err(String::new())); // 空错误表示取消
                        }
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.step < 2 {
                            if ui.add(theme::primary("下一步 →")).clicked() {
                                match self.validate_step() {
                                    Ok(()) => {
                                        self.step += 1;
                                        self.error = None;
                                    }
                                    Err(e) => self.error = Some(e),
                                }
                            }
                        } else if ui.add(theme::primary("创建并启动配置")).clicked() {
                            match self.create(engine) {
                                Ok(id) => result = Some(Ok(id)),
                                Err(e) => self.error = Some(e),
                            }
                        }
                    });
                });
            });
        if !open {
            return Some(Err(String::new()));
        }
        result
    }

    fn steps_bar(&mut self, ui: &mut egui::Ui) {
        let titles = ["基础信息", "硬件配置", "网络与确认"];
        ui.horizontal(|ui| {
            for (i, t) in titles.iter().enumerate() {
                let active = i == self.step;
                let done = i < self.step;
                let (fg, bg) = if active {
                    (Color32::WHITE, theme::ACCENT)
                } else if done {
                    (theme::ACCENT, theme::ACCENT_SOFT)
                } else {
                    (theme::MUTED, Color32::from_rgb(0xF3, 0xF4, 0xF6))
                };
                egui::Frame::none()
                    .fill(bg)
                    .rounding(egui::Rounding::same(20.0))
                    .inner_margin(egui::Margin::symmetric(12.0, 5.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new(format!("{}. {}", i + 1, t)).size(13.0).color(fg));
                    });
                if i + 1 < titles.len() {
                    ui.label(RichText::new("›").color(theme::BORDER));
                }
            }
        });
    }

    fn step_basic(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("名称").size(13.0).color(theme::MUTED));
        ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(f32::INFINITY));

        ui.add_space(8.0);
        ui.label(RichText::new("系统架构").size(13.0).color(theme::MUTED));
        ui.horizontal(|ui| {
            for arch in Arch::all() {
                let selected = self.arch == arch;
                let b = if selected {
                    theme::primary(arch.label())
                } else {
                    theme::ghost(arch.label())
                };
                if ui.add(b).clicked() && !selected {
                    self.arch = arch;
                    if arch == Arch::Aarch64 {
                        self.mem_mb = self.mem_mb.max(2048);
                    }
                }
            }
        });
        ui.label(
            RichText::new(self.arch.full_label())
                .size(12.0)
                .color(theme::MUTED),
        );

        ui.add_space(10.0);
        ui.label(RichText::new("安装介质").size(13.0).color(theme::MUTED));
        ui.horizontal(|ui| {
            for (kind, label) in [
                (MediaKind::Iso, "系统 ISO"),
                (MediaKind::Disk, "空磁盘"),
                (MediaKind::Image, "已有镜像"),
            ] {
                let selected = self.media_kind == kind;
                let b = if selected {
                    theme::primary(label)
                } else {
                    theme::ghost(label)
                };
                if ui.add(b).clicked() && !selected {
                    self.media_kind = kind;
                    if kind != MediaKind::Iso {
                        self.media_path = None;
                    }
                }
            }
        });

        if self.media_kind != MediaKind::Disk {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let hint = match self.media_kind {
                    MediaKind::Iso => "选择 ISO 安装镜像",
                    _ => "选择磁盘镜像（qcow2/raw/vmdk/vhdx）",
                };
                if ui.add(theme::ghost(hint)).clicked() {
                    let mut dlg = rfd::FileDialog::new();
                    if self.media_kind == MediaKind::Iso {
                        dlg = dlg.add_filter("安装镜像", &["iso", "img"]).add_filter("全部文件", &["*"]);
                    } else {
                        dlg = dlg
                            .add_filter("磁盘镜像", &["qcow2", "qcow", "raw", "img", "vmdk", "vdi", "vhdx"])
                            .add_filter("全部文件", &["*"]);
                    }
                    if let Some(p) = dlg.pick_file() {
                        self.media_path = Some(p);
                    }
                }
                ui.label(
                    RichText::new(
                        self.media_path
                            .as_ref()
                            .map(|p| p
                                .file_name()
                                .map(|f| f.to_string_lossy().to_string())
                                .unwrap_or_else(|| p.display().to_string()))
                            .unwrap_or_else(|| "未选择".into()),
                    )
                    .size(12.0)
                    .color(if self.media_path.is_some() {
                        theme::TEXT
                    } else {
                        theme::MUTED
                    }),
                );
            });
        } else {
            ui.add_space(4.0);
            ui.label(
                RichText::new("将创建一块空白虚拟硬盘，稍后可挂载安装镜像装系统。")
                    .size(12.0)
                    .color(theme::MUTED),
            );
        }

        if self.arch == Arch::Aarch64 {
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "注意：arm64 虚拟机只能装 arm64 的镜像。amd64 / x86_64 的 ISO（如 Windows、常见 Linux、ZTOS amd64 版）在这里启动不了，只会停在 UEFI 界面——这种情况请把架构改成 x86_64。",
                )
                .size(12.0)
                .color(theme::WARN),
            );
        }
    }

    fn step_hardware(&mut self, ui: &mut egui::Ui, engine: Option<&Engine>) {
        let max_cpu = std::thread::available_parallelism()
            .map(|n| n.get() as u8)
            .unwrap_or(4);

        ui.horizontal(|ui| {
            ui.label(RichText::new("CPU 核心").size(13.0).color(theme::MUTED));
            ui.add(egui::Slider::new(&mut self.cpus, 1..=max_cpu).text("核"));
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("内存").size(13.0).color(theme::MUTED));
            ui.add(
                egui::Slider::new(&mut self.mem_mb, 512..=32768)
                    .step_by(256.0)
                    .text("MB"),
            );
        });

        if self.media_kind != MediaKind::Image {
            ui.horizontal(|ui| {
                ui.label(RichText::new("虚拟硬盘").size(13.0).color(theme::MUTED));
                ui.add(egui::Slider::new(&mut self.disk_gb, 8..=2048).text("GB"));
            });
            ui.label(
                RichText::new("qcow2 稀疏磁盘，占用随实际写入增长，不会立刻吃满。")
                    .size(12.0)
                    .color(theme::MUTED),
            );
        }

        ui.add_space(8.0);
        ui.label(RichText::new("启动与性能").size(13.0).color(theme::MUTED));
        if self.arch.is_x86() {
            ui.checkbox(&mut self.accel, "硬件加速（WHPX，需要开启 Hyper-V / Windows 虚拟机平台）");
            ui.checkbox(&mut self.headless, "无窗口启动（仅串口控制台，适合无人值守脚本）");
        } else {
            ui.label(
                RichText::new("ARM64 使用内置 UEFI 固件（edk2）引导，纯软件模拟，速度较慢。")
                    .size(12.0)
                    .color(theme::MUTED),
            );
            ui.checkbox(&mut self.headless, "无窗口启动（仅串口控制台）");
        }
        if self.media_kind == MediaKind::Iso {
            ui.checkbox(&mut self.boot_disk_first, "优先从硬盘启动（光盘只用于装系统）");
        }

        if let Some(engine) = engine {
            ui.add_space(8.0);
            ui.label(
                RichText::new(format!("内置引擎：QEMU {}", engine.version))
                    .size(12.0)
                    .color(theme::MUTED),
            );
        } else {
            ui.add_space(8.0);
            ui.label(
                RichText::new("⚠ 内置引擎未就绪，创建后需要补齐引擎才能启动")
                    .size(12.0)
                    .color(theme::WARN),
            );
        }
    }

    fn step_network(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("端口转发（宿主机 → 虚拟机）").size(13.0).color(theme::MUTED));
        ui.label(
            RichText::new("例如把宿主机 8080 转到虚拟机 80，就能在浏览器里开虚拟机面板。")
                .size(12.0)
                .color(theme::MUTED),
        );
        ui.add_space(4.0);
        let mut remove = None;
        for (i, pf) in self.ports.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.label("宿主");
                ui.add(egui::DragValue::new(&mut pf.host).range(1..=65535));
                ui.label("→ 虚拟机");
                ui.add(egui::DragValue::new(&mut pf.guest).range(1..=65535));
                if ui.add(theme::ghost("删除")).clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            self.ports.remove(i);
        }
        if ui.add(theme::ghost("+ 添加一条")).clicked() {
            let next = self.ports.last().map(|p| p.host.saturating_add(1)).unwrap_or(8080);
            self.ports.push(PortForward { host: next, guest: 80 });
        }

        ui.add_space(12.0);
        egui::Frame::none()
            .fill(theme::BG)
            .rounding(egui::Rounding::same(10.0))
            .inner_margin(egui::Margin::same(12.0))
            .show(ui, |ui| {
                ui.label(RichText::new("确认信息").size(13.0).strong());
                ui.add_space(4.0);
                theme::kv(ui, "名称", self.name.trim());
                theme::kv(ui, "架构", self.arch.full_label());
                theme::kv(ui, "CPU / 内存", &format!("{} 核 / {} MB", self.cpus, self.mem_mb));
                theme::kv(
                    ui,
                    "硬盘",
                    &if self.media_kind == MediaKind::Image {
                        "使用已有镜像".to_string()
                    } else {
                        format!("{} GB qcow2（新建）", self.disk_gb)
                    },
                );
                theme::kv(
                    ui,
                    "介质",
                    &match self.media_path.as_ref() {
                        Some(p) => p
                            .file_name()
                            .map(|f| f.to_string_lossy().to_string())
                            .unwrap_or_else(|| p.display().to_string()),
                        None => "无".to_string(),
                    },
                );
                theme::kv(ui, "端口转发", &format!("{} 条", self.ports.len()));
                theme::kv(
                    ui,
                    "显示",
                    if self.headless { "无窗口" } else { "独立窗口" },
                );
            });
    }

    fn validate_step(&mut self) -> Result<(), String> {
        match self.step {
            0 => {
                valid_name(&self.name)?;
                if self.media_kind != MediaKind::Disk && self.media_path.is_none() {
                    return Err("请选择镜像文件".into());
                }
                Ok(())
            }
            1 => {
                if self.mem_mb < 256 {
                    return Err("内存至少 256MB".into());
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// 落盘：建磁盘 + 写配置
    pub fn create(&mut self, engine: Option<&Engine>) -> Result<String, String> {
        valid_name(&self.name)?;
        let mut cfg = Cfg::new(self.name.trim().to_string(), self.arch);
        cfg.cpus = self.cpus;
        cfg.mem_mb = self.mem_mb;
        cfg.disk_gb = if self.media_kind == MediaKind::Image { 0 } else { self.disk_gb };
        cfg.accel = self.accel;
        cfg.headless = self.headless;
        cfg.boot_disk_first = self.boot_disk_first;
        cfg.port_forwards = self.ports.clone();
        cfg.updated_at = ztvm_core::now_string();

        match self.media_kind {
            MediaKind::Image => {
                let p = self.media_path.clone().ok_or("请选择镜像文件")?;
                cfg.media = Some(p);
                cfg.disk = None;
            }
            MediaKind::Iso | MediaKind::Disk => {
                let eng = engine.ok_or("内置 QEMU 引擎未就绪，无法创建磁盘")?;
                let disk = ztvm_core::qemu::default_disk_path(&cfg);
                if let Some(parent) = disk.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
                }
                eng.create_qcow2(&disk, self.disk_gb)
                    .map_err(|e| format!("创建磁盘失败：{e}"))?;
                cfg.disk = Some(disk);
                if self.media_kind == MediaKind::Iso {
                    cfg.media = self.media_path.clone();
                }
            }
        }

        cfg.save().map_err(|e| e.to_string())?;
        Ok(cfg.id)
    }
}
