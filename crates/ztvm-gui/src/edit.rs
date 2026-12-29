//! 编辑已有虚拟机

use crate::theme;
use egui::{Color32, RichText, Rounding};
use std::path::PathBuf;
use ztvm_core::{Arch, Engine, PortForward, VmConfig};

pub struct Editor {
    pub id: String,
    pub name: String,
    pub arch: Arch,
    pub cpus: u8,
    pub mem_mb: u32,
    pub disk_gb: u32,
    pub disk_now_gb: u32,
    pub media: Option<PathBuf>,
    pub accel: bool,
    pub headless: bool,
    pub boot_disk_first: bool,
    pub ports: Vec<PortForward>,
    pub error: Option<String>,
}

impl Editor {
    pub fn from_cfg(cfg: &VmConfig, engine: Option<&Engine>) -> Self {
        let disk_now = cfg
            .disk
            .as_ref()
            .and_then(|d| engine.and_then(|e| e.virtual_size_gb(d)))
            .unwrap_or(cfg.disk_gb);
        Self {
            id: cfg.id.clone(),
            name: cfg.name.clone(),
            arch: cfg.arch,
            cpus: cfg.cpus,
            mem_mb: cfg.mem_mb,
            disk_gb: disk_now.max(cfg.disk_gb),
            disk_now_gb: disk_now,
            media: cfg.media.clone(),
            accel: cfg.accel,
            headless: cfg.headless,
            boot_disk_first: cfg.boot_disk_first,
            ports: cfg.port_forwards.clone(),
            error: None,
        }
    }

    /// Some(Ok(id)) 保存成功；Some(Err("")) 取消
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        engine: Option<&Engine>,
        has_disk: bool,
    ) -> Option<Result<String, String>> {
        let mut result = None;
        egui::Window::new("编辑虚拟机")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .default_width(620.0)
            .frame(theme::card_frame())
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
                    ui.label(RichText::new("名称").size(13.0).color(theme::MUTED));
                    ui.add(egui::TextEdit::singleline(&mut self.name).desired_width(f32::INFINITY));

                    ui.add_space(8.0);
                    ui.label(RichText::new("系统架构").size(13.0).color(theme::MUTED));
                    ui.horizontal(|ui| {
                        for arch in Arch::all() {
                            let sel = self.arch == arch;
                            let b = if sel { theme::primary(arch.label()) } else { theme::ghost(arch.label()) };
                            if ui.add(b).clicked() {
                                self.arch = arch;
                            }
                        }
                    });
                    if self.arch == Arch::Aarch64 {
                        ui.label(
                            RichText::new("arm64 只能装 arm64 镜像；amd64/x86_64 的 ISO 会停在 UEFI 界面。")
                                .size(12.0)
                                .color(theme::WARN),
                        );
                    }

                    ui.add_space(8.0);
                    ui.label(RichText::new("安装介质 / 镜像").size(13.0).color(theme::MUTED));
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(match self.media.as_ref() {
                                Some(p) => p
                                    .file_name()
                                    .map(|f| f.to_string_lossy().to_string())
                                    .unwrap_or_else(|| p.display().to_string()),
                                None => "未挂载".to_string(),
                            })
                            .size(13.0)
                            .color(if self.media.is_some() { theme::TEXT } else { theme::MUTED }),
                        );
                        if ui.add(theme::ghost("更换…")).clicked() {
                            if let Some(p) = rfd::FileDialog::new()
                                .add_filter(
                                    "安装镜像",
                                    &["iso", "img", "qcow2", "qcow", "raw", "vmdk", "vdi", "vhdx"],
                                )
                                .add_filter("全部文件", &["*"])
                                .pick_file()
                            {
                                self.media = Some(p);
                                self.error = None;
                            }
                        }
                        if self.media.is_some() && ui.add(theme::ghost("移除")).clicked() {
                            self.media = None;
                        }
                    });
                    ui.label(
                        RichText::new("换成正确的 ISO 后重新启动即可，原虚拟硬盘内容不受影响。")
                            .size(12.0)
                            .color(theme::MUTED),
                    );

                    ui.add_space(8.0);
                    ui.label(RichText::new("硬件").size(13.0).color(theme::MUTED));
                    let max_cpu = std::thread::available_parallelism()
                        .map(|n| n.get() as u8)
                        .unwrap_or(4);
                    ui.horizontal(|ui| {
                        ui.label("CPU");
                        ui.add(egui::Slider::new(&mut self.cpus, 1..=max_cpu).text("核"));
                    });
                    ui.horizontal(|ui| {
                        ui.label("内存");
                        ui.add(
                            egui::Slider::new(&mut self.mem_mb, 512..=32768)
                                .step_by(256.0)
                                .text("MB"),
                        );
                    });

                    if has_disk {
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("硬盘容量").size(13.0).color(theme::MUTED));
                            ui.add(
                                egui::DragValue::new(&mut self.disk_gb)
                                    .range(self.disk_now_gb..=4096)
                                    .speed(1.0),
                            );
                            ui.label(
                                RichText::new(format!("GB（当前 {} GB，只能扩容不能缩小）", self.disk_now_gb))
                                    .size(12.0)
                                    .color(theme::MUTED),
                            );
                        });
                        if self.disk_gb > self.disk_now_gb {
                            ui.label(
                                RichText::new(format!(
                                    "保存时会把磁盘从 {} GB 扩到 {} GB（虚拟机必须处于关机状态）。",
                                    self.disk_now_gb, self.disk_gb
                                ))
                                .size(12.0)
                                .color(theme::WARN),
                            );
                        }
                    }

                    ui.add_space(8.0);
                    ui.label(RichText::new("启动选项").size(13.0).color(theme::MUTED));
                    if self.arch.is_x86() {
                        ui.checkbox(&mut self.accel, "硬件加速（WHPX），不可用时自动回落软件模拟");
                    }
                    ui.checkbox(&mut self.headless, "无窗口启动（只用串口控制台）");
                    if self.media.is_some() {
                        ui.checkbox(&mut self.boot_disk_first, "优先从硬盘启动（光盘只在装机时用）");
                    }

                    ui.add_space(8.0);
                    ui.label(RichText::new("端口转发").size(13.0).color(theme::MUTED));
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
                });

                if let Some(err) = self.error.clone() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).size(13.0).color(theme::DANGER));
                }

                ui.add_space(8.0);
                egui::Frame::none()
                    .fill(theme::BG)
                    .rounding(Rounding::same(10.0))
                    .inner_margin(egui::Margin::symmetric(10.0, 6.0))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new("架构与介质在关机状态下修改，重启后生效。")
                                .size(12.0)
                                .color(theme::MUTED),
                        );
                    });

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.add(theme::ghost("取消")).clicked() {
                        result = Some(Err(String::new()));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(theme::primary("保存")).clicked() {
                            match self.save(engine) {
                                Ok(id) => result = Some(Ok(id)),
                                Err(e) => self.error = Some(e),
                            }
                        }
                    });
                });
                let _ = Color32::TRANSPARENT;
            });
        result
    }

    fn save(&mut self, engine: Option<&Engine>) -> Result<String, String> {
        let name = self.name.trim().to_string();
        if name.is_empty() {
            return Err("名称不能为空".into());
        }
        if name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|']) {
            return Err("名称里不能有 \\ / : * ? \" < > | 这些符号".into());
        }
        if let Some(p) = self.media.as_ref() {
            if !p.exists() {
                return Err(format!("镜像不存在：{}", p.display()));
            }
        }

        let mut cfg = VmConfig::load(&self.id).map_err(|e| e.to_string())?;

        // 扩容（只增不减）
        if let Some(disk) = cfg.disk.clone() {
            if self.disk_gb > self.disk_now_gb {
                let eng = engine.ok_or("内置引擎未就绪，无法扩容")?;
                eng.resize_qcow2(&disk, self.disk_gb)
                    .map_err(|e| format!("扩容失败：{e}"))?;
            }
        }

        cfg.name = name;
        cfg.arch = self.arch;
        cfg.cpus = self.cpus;
        cfg.mem_mb = self.mem_mb;
        cfg.disk_gb = if cfg.disk.is_some() { self.disk_gb } else { cfg.disk_gb };
        cfg.media = self.media.clone();
        cfg.accel = self.accel;
        cfg.headless = self.headless;
        cfg.boot_disk_first = self.boot_disk_first;
        cfg.port_forwards = self.ports.clone();
        cfg.save().map_err(|e| e.to_string())?;
        Ok(cfg.id)
    }
}
