//! 主界面：左侧导航栏 + 虚拟机器 / 介质 / 网络 / 资源监视 / 关于 五个页面

use crate::edit::Editor;
use crate::theme::{self, Icon};
use crate::vnc_view::VncView;
use crate::wizard::Wizard;
use eframe::egui;
use egui::{Color32, RichText, Rounding};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysinfo::{CpuExt, PidExt, ProcessExt, SystemExt};
use ztvm_core::runtime::{self, Console, RunningVm, CONSOLE_CONNECTED};
use ztvm_core::{Arch, Engine, Snapshot, VmConfig};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Vms,
    Media,
    Network,
    Resources,
    About,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VmTab {
    Detail,
    Snapshots,
    Display,
    Console,
    Network,
    Logs,
}

enum BgMsg {
    Stopped(String, Result<(), String>),
}

/// 主机与虚拟机资源快照（由后台线程每秒更新，界面只读，避免卡 UI）
#[derive(Clone, Default)]
struct MetricsSnap {
    host_cpu: f32,
    host_used: u64,
    host_total: u64,
    per_vm: HashMap<String, (f32, u64)>,
}

type MetricsShared = Arc<Mutex<MetricsSnap>>;
type PidShared = Arc<Mutex<Vec<(String, u32)>>>;

/// 起一个独立线程做采样：sysinfo 全量刷新很重，放界面上会周期性卡顿
fn start_metrics_thread() -> (MetricsShared, PidShared) {
    let snap: MetricsShared = Arc::new(Mutex::new(MetricsSnap::default()));
    let pids: PidShared = Arc::new(Mutex::new(Vec::new()));
    let (s, p) = (snap.clone(), pids.clone());
    std::thread::spawn(move || {
        let mut sys = sysinfo::System::new_all();
        sys.refresh_all();
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            let list = p.lock().map(|g| g.clone()).unwrap_or_default();
            sys.refresh_cpu();
            sys.refresh_memory();
            sys.refresh_processes();
            let out = MetricsSnap {
                host_cpu: sys.global_cpu_info().cpu_usage(),
                host_used: sys.used_memory(),
                host_total: sys.total_memory(),
                per_vm: list
                    .iter()
                    .filter_map(|(id, pid)| {
                        sys.process(sysinfo::Pid::from_u32(*pid))
                            .map(|q| (id.clone(), (q.cpu_usage(), q.memory())))
                    })
                    .collect(),
            };
            if let Ok(mut g) = s.lock() {
                *g = out;
            }
        }
    });
    (snap, pids)
}

pub struct ZtVmApp {
    engine: Option<Engine>,
    engine_error: Option<String>,
    vms: Vec<VmConfig>,
    selected: Option<String>,
    page: Page,
    tab: VmTab,
    running: HashMap<String, RunningVm>,
    consoles: HashMap<String, Console>,
    console_input: HashMap<String, String>,
    vnc: HashMap<String, VncView>,
    preview: HashMap<String, (Instant, egui::TextureHandle)>,
    log_cache: HashMap<String, (Instant, String)>,
    snaps: HashMap<String, (Instant, Vec<Snapshot>)>,
    snap_name: String,
    wizard: Option<Wizard>,
    editor: Option<Editor>,
    confirm_delete: Option<String>,
    stop_requests: HashMap<String, Instant>,
    toast: Option<(String, bool, Instant)>,
    search: String,
    bg_tx: Sender<BgMsg>,
    bg_rx: Receiver<BgMsg>,
    metrics: MetricsShared,
    metric_pids: PidShared,
}

impl ZtVmApp {
    /// 读一份资源快照（锁内只做拷贝，界面不会等采集）
    fn snap(&self) -> MetricsSnap {
        self.metrics
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn vm_usage(&self, id: &str) -> (f32, u64) {
        self.metrics
            .lock()
            .ok()
            .and_then(|g| g.per_vm.get(id).copied())
            .unwrap_or((0.0, 0))
    }

    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        theme::install(&cc.egui_ctx);
        let (engine, engine_error) = match Engine::resolve() {
            Ok(e) => (Some(e), None),
            Err(e) => (None, Some(e.to_string())),
        };
        let (bg_tx, bg_rx) = channel();
        let (metrics_snap, metric_pids) = start_metrics_thread();
        let vms = VmConfig::load_all().unwrap_or_default();
        let selected = vms.first().map(|v| v.id.clone());
        let mut app = Self {
            engine,
            engine_error,
            vms,
            selected,
            page: Page::Vms,
            tab: VmTab::Detail,
            running: HashMap::new(),
            consoles: HashMap::new(),
            console_input: HashMap::new(),
            vnc: HashMap::new(),
            preview: HashMap::new(),
            log_cache: HashMap::new(),
            snaps: HashMap::new(),
            snap_name: String::new(),
            wizard: None,
            editor: None,
            confirm_delete: None,
            stop_requests: HashMap::new(),
            toast: None,
            search: String::new(),
            bg_tx,
            bg_rx,
            metrics: metrics_snap,
            metric_pids: metric_pids,
        };
        // 调试用：ZTVM_PAGE=media|network|resources|about 可直接打开指定页面
        if let Ok(p) = std::env::var("ZTVM_PAGE") {
            app.page = match p.to_lowercase().as_str() {
                "media" => Page::Media,
                "network" => Page::Network,
                "resources" => Page::Resources,
                "about" => Page::About,
                _ => Page::Vms,
            };
        }
        app
    }

    fn notify(&mut self, msg: impl Into<String>, ok: bool) {
        self.toast = Some((msg.into(), ok, Instant::now()));
    }

    fn reload(&mut self) {
        self.vms = VmConfig::load_all().unwrap_or_default();
        if self
            .selected
            .as_ref()
            .map(|id| !self.vms.iter().any(|v| &v.id == id))
            .unwrap_or(true)
        {
            self.selected = self.vms.first().map(|v| v.id.clone());
        }
    }

    fn selected_cfg(&self) -> Option<VmConfig> {
        let id = self.selected.clone()?;
        self.vms.iter().find(|v| v.id == id).cloned()
    }

    fn is_running(&mut self, id: &str) -> bool {
        match self.running.get_mut(id) {
            Some(vm) => vm.is_running(),
            None => false,
        }
    }

    // ---------------- 动作 ----------------

    fn start_vm(&mut self, id: &str) {
        if self.is_running(id) {
            self.notify("这台虚拟机已经在运行", false);
            return;
        }
        let cfg = match self.vms.iter().find(|v| v.id == id) {
            Some(c) => c.clone(),
            None => return,
        };
        let engine = match self.engine.as_ref() {
            Some(e) => e.clone(),
            None => {
                self.notify("内置 QEMU 引擎未就绪，无法启动", false);
                return;
            }
        };
        for pf in &cfg.port_forwards {
            if ztvm_core::qemu::port_in_use(pf.host) {
                self.notify(
                    format!("宿主机 {} 端口已被占用，请先改端口转发", pf.host),
                    false,
                );
                return;
            }
        }
        match runtime::launch(&cfg, &engine) {
            Ok(vm) => {
                let fallback = vm.fallback_tcg;
                let vnc_port = vm.ports.vnc;
                let serial = vm.ports.serial;
                self.consoles.insert(id.to_string(), Console::attach(serial));
                self.running.insert(id.to_string(), vm);
                self.console_input.remove(id);
                if cfg.embedded && !cfg.headless {
                    self.vnc
                        .entry(id.to_string())
                        .or_default()
                        .attach(vnc_port);
                    self.tab = VmTab::Display;
                } else {
                    self.vnc.remove(id);
                }
                if fallback {
                    let mut c = cfg.clone();
                    c.accel = false;
                    let _ = c.save();
                    self.reload();
                    self.notify("WHPX 不可用，已自动改为软件模拟", false);
                } else {
                    self.notify(format!("{} 已启动", cfg.name), true);
                }
            }
            Err(e) => self.notify(format!("启动失败：{e}"), false),
        }
    }

    fn stop_vm(&mut self, id: &str, force: bool) {
        if let Some(mut vm) = self.running.remove(id) {
            self.consoles.remove(id);
            if let Some(v) = self.vnc.get_mut(id) {
                v.detach();
            }
            if force {
                vm.force_kill();
                self.notify("已强制关闭", true);
            } else {
                let tx = self.bg_tx.clone();
                let key = id.to_string();
                self.stop_requests.insert(key.clone(), Instant::now());
                std::thread::spawn(move || {
                    let ok = vm.powerdown(Duration::from_secs(12));
                    if !ok {
                        vm.force_kill();
                    }
                    let _ = tx.send(BgMsg::Stopped(key, Ok(())));
                });
                self.notify("已发送关机指令，等待系统退出…", true);
            }
        }
    }

    fn clone_vm(&mut self, id: &str) {
        let src = match self.vms.iter().find(|v| v.id == id) {
            Some(c) => c.clone(),
            None => return,
        };
        if self.is_running(id) {
            self.notify("先关机再克隆", false);
            return;
        }
        let engine = match self.engine.clone() {
            Some(e) => e,
            None => {
                self.notify("内置引擎未就绪", false);
                return;
            }
        };
        let mut c = VmConfig::new(format!("{} 副本", src.name), src.arch);
        c.cpus = src.cpus;
        c.mem_mb = src.mem_mb;
        c.disk_gb = src.disk_gb;
        c.media = src.media.clone();
        c.uefi = src.uefi;
        c.boot_disk_first = src.boot_disk_first;
        c.headless = src.headless;
        c.embedded = src.embedded;
        c.accel = src.accel;
        c.port_forwards = src
            .port_forwards
            .iter()
            .map(|p| ztvm_core::PortForward {
                host: if p.host <= 60000 { p.host + 1000 } else { p.host },
                guest: p.guest,
            })
            .collect();
        if let Some(disk) = src.disk.as_ref() {
            let dst = VmConfig::disks_dir().join(format!("{}.qcow2", c.id));
            if let Err(e) = engine.clone_file(disk, &dst) {
                self.notify(format!("复制磁盘失败：{e}"), false);
                return;
            }
            c.disk = Some(dst);
        }
        for (i, d) in src.extra_disks.iter().enumerate() {
            let dst = VmConfig::disks_dir().join(format!("{}-data-{}.qcow2", c.id, i + 1));
            if let Err(e) = engine.clone_file(d, &dst) {
                self.notify(format!("复制附加磁盘失败：{e}"), false);
                return;
            }
            c.extra_disks.push(dst);
        }
        if let Err(e) = c.save() {
            self.notify(format!("保存配置失败：{e}"), false);
            return;
        }
        let new_id = c.id.clone();
        let new_name = c.name.clone();
        self.reload();
        self.selected = Some(new_id);
        self.tab = VmTab::Detail;
        self.notify(format!("已克隆为「{new_name}」"), true);
    }

    fn delete_vm(&mut self, id: &str) {
        self.stop_vm(id, true);
        if let Some(cfg) = self.vms.iter().find(|v| v.id == id) {
            let _ = cfg.remove(true);
        }
        self.reload();
        self.snaps.remove(id);
        self.notify("已删除虚拟机及其磁盘", true);
    }

    fn snapshot_refresh(&mut self, cfg: &VmConfig) {
        if let (Some(engine), Some(disk)) = (self.engine.clone(), cfg.disk.clone()) {
            if let Ok(list) = engine.snapshot_list(&disk) {
                self.snaps.insert(cfg.id.clone(), (Instant::now(), list));
            }
        }
    }

    fn snapshot_list_cached(&mut self, cfg: &VmConfig) -> Vec<Snapshot> {
        let stale = self
            .snaps
            .get(&cfg.id)
            .map(|(t, _)| t.elapsed() > Duration::from_secs(4))
            .unwrap_or(true);
        if stale {
            self.snapshot_refresh(cfg);
        }
        self.snaps
            .get(&cfg.id)
            .map(|(_, l)| l.clone())
            .unwrap_or_default()
    }

    // ---------------- 顶部栏与导航 ----------------

    fn top_bar(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::top("top")
            .exact_height(62.0)
            .frame(
                egui::Frame::none()
                    .fill(theme::CARD)
                    .inner_margin(egui::Margin::symmetric(20.0, 12.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(26.0, 26.0), egui::Sense::hover());
                    ui.painter()
                        .rect_filled(rect, Rounding::same(7.0), theme::ACCENT);
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Z",
                        egui::FontId::proportional(15.0),
                        Color32::WHITE,
                    );
                    ui.label(
                        RichText::new("智特 VM")
                            .size(18.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.label(
                        RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                            .size(11.5)
                            .color(theme::MUTED),
                    );
                    ui.add_space(8.0);
                    match self.engine.as_ref() {
                        Some(_) => theme::chip(
                            ui,
                            "引擎就绪",
                            theme::OK,
                            Color32::from_rgb(0xE8, 0xF7, 0xED),
                        ),
                        None => theme::chip(
                            ui,
                            "引擎未就绪",
                            theme::DANGER,
                            Color32::from_rgb(0xFD, 0xEC, 0xEC),
                        ),
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(theme::primary("+ 新建虚拟机")).clicked() {
                            self.wizard = Some(Wizard::default());
                            self.page = Page::Vms;
                        }
                        if ui.add(theme::ghost("数据目录")).clicked() {
                            open_path(VmConfig::data_dir());
                        }
                        ui.label(
                            RichText::new(format!(
                                "{} 台虚拟机 · {} 台运行",
                                self.vms.len(),
                                self.running.len()
                            ))
                            .size(12.0)
                            .color(theme::MUTED),
                        );
                    });
                });
            });
    }

    fn rail(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("rail")
            .exact_width(74.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(theme::CARD)
                    .inner_margin(egui::Margin::symmetric(0.0, 14.0)),
            )
            .show(ctx, |ui| {
                let items: [(Page, Icon, &str); 5] = [
                    (Page::Vms, Icon::Monitor, "虚拟机器"),
                    (Page::Media, Icon::Disc, "介质"),
                    (Page::Network, Icon::Globe, "网络"),
                    (Page::Resources, Icon::Chart, "资源监视"),
                    (Page::About, Icon::Info, "关于"),
                ];
                for (page, icon, label) in items {
                    let selected = self.page == page;
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(74.0, 58.0), egui::Sense::click());
                    let hovered = resp.hovered();
                    if selected {
                        let r = egui::Rect::from_center_size(
                            egui::pos2(rect.center().x, rect.center().y - 4.0),
                            egui::vec2(48.0, 40.0),
                        );
                        ui.painter()
                            .rect_filled(r, Rounding::same(10.0), theme::ACCENT_SOFT);
                    }
                    let icon_rect = egui::Rect::from_center_size(
                        egui::pos2(rect.center().x, rect.center().y - 8.0),
                        egui::vec2(22.0, 22.0),
                    );
                    let color = if selected {
                        theme::ACCENT
                    } else if hovered {
                        theme::TEXT
                    } else {
                        Color32::from_rgb(0x8A, 0x92, 0xA1)
                    };
                    theme::paint_icon(ui.painter(), icon_rect, icon, color);
                    ui.painter().text(
                        egui::pos2(rect.center().x, rect.center().y + 15.0),
                        egui::Align2::CENTER_CENTER,
                        label,
                        egui::FontId::proportional(10.5),
                        color,
                    );
                    if resp.clicked() {
                        self.page = page;
                    }
                    if hovered {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                }
            });
    }

    // ---------------- 虚拟机器页 ----------------

    fn vm_list_panel(&mut self, ctx: &egui::Context) {
        egui::SidePanel::left("vmlist")
            .exact_width(268.0)
            .resizable(false)
            .frame(
                egui::Frame::none()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin::symmetric(12.0, 12.0)),
            )
            .show(ctx, |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.search)
                        .hint_text("搜索虚拟机")
                        .desired_width(f32::INFINITY),
                );
                ui.add_space(4.0);
                let kw = self.search.trim().to_lowercase();
                let items: Vec<(String, String, Arch, u8, u32)> = self
                    .vms
                    .iter()
                    .filter(|v| kw.is_empty() || v.name.to_lowercase().contains(&kw))
                    .map(|v| (v.id.clone(), v.name.clone(), v.arch, v.cpus, v.mem_mb))
                    .collect();
                let mut click = None;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if items.is_empty() {
                        ui.add_space(24.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                RichText::new("还没有虚拟机").color(theme::MUTED).size(13.0),
                            );
                        });
                    }
                    for (id, name, arch, cpus, mem) in items {
                        let running = self.is_running(&id);
                        let selected = self.selected.as_deref() == Some(id.as_str());
                        let (rect, resp) = ui.allocate_exact_size(
                            egui::vec2(ui.available_width(), 62.0),
                            egui::Sense::click(),
                        );
                        let p = ui.painter();
                        if selected {
                            p.rect_filled(rect, Rounding::same(10.0), Color32::WHITE);
                            let bar = egui::Rect::from_min_size(
                                egui::pos2(rect.min.x, rect.min.y + 12.0),
                                egui::vec2(3.0, rect.height() - 24.0),
                            );
                            p.rect_filled(bar, Rounding::same(2.0), theme::ACCENT);
                        } else if resp.hovered() {
                            p.rect_filled(
                                rect,
                                Rounding::same(10.0),
                                Color32::from_rgb(0xEF, 0xF1, 0xF5),
                            );
                        }
                        let badge = egui::Rect::from_min_size(
                            egui::pos2(rect.min.x + 14.0, rect.min.y + 16.0),
                            egui::vec2(32.0, 30.0),
                        );
                        p.rect_filled(
                            badge,
                            Rounding::same(7.0),
                            if running {
                                Color32::from_rgb(0xE8, 0xF7, 0xED)
                            } else {
                                Color32::from_rgb(0xF1, 0xF3, 0xF7)
                            },
                        );
                        p.text(
                            badge.center(),
                            egui::Align2::CENTER_CENTER,
                            if arch.is_x86() { "x64" } else { "ARM" },
                            egui::FontId::proportional(11.0),
                            if running { theme::OK } else { theme::MUTED },
                        );
                        p.text(
                            egui::pos2(badge.max.x + 10.0, badge.min.y + 2.0),
                            egui::Align2::LEFT_TOP,
                            &name,
                            egui::FontId::proportional(14.0),
                            theme::TEXT,
                        );
                        p.text(
                            egui::pos2(badge.max.x + 10.0, badge.min.y + 21.0),
                            egui::Align2::LEFT_TOP,
                            format!(
                                "{} · {}核 {}MB · {}",
                                arch.label(),
                                cpus,
                                mem,
                                if running { "运行中" } else { "已关闭" }
                            ),
                            egui::FontId::proportional(11.5),
                            if running { theme::OK } else { theme::MUTED },
                        );
                        if resp.clicked() {
                            click = Some(id.clone());
                        }
                        ui.add_space(2.0);
                    }
                });
                if let Some(id) = click {
                    self.selected = Some(id);
                    self.tab = VmTab::Detail;
                }
            });
    }

    fn vm_detail(&mut self, ui: &mut egui::Ui) {
        let cfg = match self.selected_cfg() {
            Some(c) => c,
            None => {
                ui.vertical_centered(|ui| {
                    ui.add_space(110.0);
                    ui.label(
                        RichText::new("智特 VM")
                            .size(26.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("图形化虚拟机管理器 · 内置 QEMU 引擎")
                            .size(14.0)
                            .color(theme::MUTED),
                    );
                    ui.add_space(18.0);
                    if ui.add(theme::primary("+ 新建第一台虚拟机")).clicked() {
                        self.wizard = Some(Wizard::default());
                    }
                    if let Some(err) = self.engine_error.clone() {
                        ui.add_space(16.0);
                        ui.label(RichText::new(err).size(12.0).color(theme::WARN));
                    }
                });
                return;
            }
        };
        let id = cfg.id.clone();
        let running = self.is_running(&id);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new(&cfg.name)
                    .size(20.0)
                    .strong()
                    .color(theme::TEXT),
            );
            if running {
                theme::chip(
                    ui,
                    "运行中",
                    theme::OK,
                    Color32::from_rgb(0xE8, 0xF7, 0xED),
                );
            } else {
                theme::chip(
                    ui,
                    "已关闭",
                    theme::MUTED,
                    Color32::from_rgb(0xF1, 0xF2, 0xF4),
                );
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(theme::ghost("删除")).clicked() {
                    self.confirm_delete = Some(id.clone());
                }
                if ui
                    .add_enabled(!running, theme::ghost("克隆"))
                    .on_hover_text("复制磁盘与配置，端口自动 +1000")
                    .clicked()
                {
                    self.clone_vm(&id);
                }
                if ui
                    .add_enabled(!running, theme::ghost("设置"))
                    .on_hover_text("改架构、换 ISO、扩容、端口转发")
                    .clicked()
                {
                    let ed = Editor::from_cfg(&cfg, self.engine.as_ref());
                    self.editor = Some(ed);
                }
                if running {
                    if ui.add(theme::ghost("强制关闭")).clicked() {
                        self.stop_vm(&id, true);
                    }
                    if ui.add(theme::danger("关机")).clicked() {
                        self.stop_vm(&id, false);
                    }
                } else if ui.add(theme::primary("启动")).clicked() {
                    self.start_vm(&id);
                }
            });
        });
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            for (t, label) in [
                (VmTab::Detail, "明细"),
                (VmTab::Snapshots, "快照"),
                (VmTab::Display, "显示"),
                (VmTab::Console, "控制台"),
                (VmTab::Network, "网络"),
                (VmTab::Logs, "日志"),
            ] {
                let sel = self.tab == t;
                let b = if sel {
                    theme::primary(label)
                } else {
                    theme::ghost(label)
                };
                if ui.add(b).clicked() {
                    self.tab = t;
                }
            }
        });
        ui.add_space(10.0);

        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| match self.tab {
                VmTab::Detail => self.tab_detail(ui, &cfg, running),
                VmTab::Snapshots => self.tab_snapshots(ui, &cfg, running),
                VmTab::Display => self.tab_display(ui, &cfg, running),
                VmTab::Console => self.tab_console(ui, &id, running),
                VmTab::Network => self.tab_network(ui, &cfg, running),
                VmTab::Logs => self.tab_logs(ui, &cfg),
            });
    }

    fn preview_card(&mut self, ui: &mut egui::Ui, cfg: &VmConfig, running: bool) {
        egui::Frame::none()
            .fill(Color32::from_rgb(0x14, 0x18, 0x22))
            .rounding(Rounding::same(10.0))
            .show(ui, |ui| {
                let size = egui::vec2(ui.available_width(), 168.0);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let thumb = self.update_preview(ui.ctx(), &cfg.id);
                match thumb {
                    Some(tex) => {
                        let [w, h] = tex.size();
                        let scale = (rect.width() / w as f32).min(rect.height() / h as f32);
                        let inner = egui::Rect::from_center_size(
                            rect.center(),
                            egui::vec2(w as f32 * scale, h as f32 * scale),
                        );
                        ui.painter().image(
                            tex.id(),
                            inner,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    None => {
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            if running { "画面加载中…" } else { "未运行" },
                            egui::FontId::proportional(12.0),
                            Color32::from_rgb(0x8A, 0x92, 0xA1),
                        );
                    }
                }
            });
    }

    fn update_preview(&mut self, ctx: &egui::Context, id: &str) -> Option<egui::TextureHandle> {
        let fresh = self
            .preview
            .get(id)
            .map(|(t, _)| t.elapsed() < Duration::from_millis(500))
            .unwrap_or(false);
        if fresh {
            return self.preview.get(id).map(|(_, t)| t.clone());
        }
        let (w, h, data) = {
            let view = self.vnc.get(id)?;
            let vnc = view.vnc.as_ref()?;
            let g = vnc.fb.lock().ok()?;
            if g.w < 8 || g.h < 8 {
                return None;
            }
            (g.w, g.h, g.data.clone())
        };
        let step = ((w / 288).max(1)) as usize;
        let nw = (w as usize).div_ceil(step);
        let nh = (h as usize).div_ceil(step);
        let mut small = Vec::with_capacity(nw * nh * 4);
        for y in (0..h as usize).step_by(step) {
            for x in (0..w as usize).step_by(step) {
                let off = (y * w as usize + x) * 4;
                if off + 4 <= data.len() {
                    small.extend_from_slice(&data[off..off + 4]);
                }
            }
        }
        if small.len() < nw * nh * 4 {
            return None;
        }
        let img = egui::ColorImage::from_rgba_unmultiplied([nw, nh], &small);
        let tex = match self.preview.get(id) {
            Some((_, t)) => {
                let mut h = t.clone();
                h.set(img, egui::TextureOptions::LINEAR);
                h
            }
            None => ctx.load_texture(format!("preview-{id}"), img, egui::TextureOptions::LINEAR),
        };
        self.preview
            .insert(id.to_string(), (Instant::now(), tex.clone()));
        Some(tex)
    }

    fn tab_detail(&mut self, ui: &mut egui::Ui, cfg: &VmConfig, running: bool) {
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                let w = (ui.available_width() - 324.0).max(300.0);
                ui.set_max_width(w);
                theme::float_card().show(ui, |ui| {
                    ui.set_min_width(w - 34.0);
                    theme::section(ui, "系统");
                    ui.add_space(6.0);
                    theme::kv(ui, "架构", cfg.arch.full_label());
                    theme::kv(
                        ui,
                        "CPU / 内存",
                        &format!("{} 核 / {} MB", cfg.cpus, cfg.mem_mb),
                    );
                    theme::kv(
                        ui,
                        "硬件加速",
                        if cfg.arch.is_x86() {
                            if cfg.accel {
                                "WHPX 已启用"
                            } else {
                                "软件模拟 TCG"
                            }
                        } else {
                            "TCG（ARM 模拟）"
                        },
                    );
                    theme::kv(
                        ui,
                        "显示方式",
                        if cfg.headless {
                            "无窗口"
                        } else if cfg.embedded {
                            "内嵌显示（VNC）"
                        } else {
                            "独立窗口"
                        },
                    );
                    theme::kv(ui, "创建时间", &cfg.created_at);
                });

                ui.add_space(12.0);
                theme::float_card().show(ui, |ui| {
                    ui.set_min_width(w - 34.0);
                    theme::section(ui, "存储");
                    ui.add_space(6.0);
                    match cfg.disk.as_ref() {
                        Some(d) => {
                            let used = Engine::disk_usage(d);
                            theme::kv(
                                ui,
                                "系统盘",
                                &format!(
                                    "{} · 配额 {} GB · 占用 {}",
                                    ztvm_core::model::file_name_of(d),
                                    cfg.disk_gb,
                                    runtime::human_size(used)
                                ),
                            );
                        }
                        None => theme::kv(ui, "系统盘", "无（直接使用镜像运行）"),
                    }
                    theme::kv(
                        ui,
                        "安装介质",
                        &match cfg.media.as_ref() {
                            Some(p) => ztvm_core::model::file_name_of(p),
                            None => "无".into(),
                        },
                    );
                    for (i, d) in cfg.extra_disks.iter().enumerate() {
                        let gb = self
                            .engine
                            .as_ref()
                            .and_then(|e| e.virtual_size_gb(d))
                            .unwrap_or(0);
                        theme::kv(
                            ui,
                            &format!("数据盘{}", i + 1),
                            &format!("{} · {} GB", ztvm_core::model::file_name_of(d), gb),
                        );
                    }
                    if cfg.extra_disks.is_empty() {
                        theme::kv(ui, "数据盘", "未挂载");
                    }
                });

                ui.add_space(12.0);
                theme::float_card().show(ui, |ui| {
                    ui.set_min_width(w - 34.0);
                    theme::section(ui, "网络");
                    ui.add_space(6.0);
                    theme::kv(ui, "网卡", "Intel E1000 · 用户模式 NAT");
                    if cfg.port_forwards.is_empty() {
                        theme::kv(ui, "端口转发", "无");
                    }
                    for pf in &cfg.port_forwards {
                        theme::kv(
                            ui,
                            "端口转发",
                            &format!("127.0.0.1:{} → 虚拟机 {}", pf.host, pf.guest),
                        );
                    }
                });

                if cfg.arch == Arch::Aarch64 {
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(
                            "arm64 虚拟机只能运行 arm64 镜像；amd64/x86_64 的 ISO 会停在 UEFI 界面。",
                        )
                        .size(12.0)
                        .color(theme::WARN),
                    );
                }
            });

            ui.add_space(14.0);
            ui.vertical(|ui| {
                ui.set_max_width(300.0);
                theme::float_card().show(ui, |ui| {
                    ui.set_min_width(286.0);
                    theme::section(ui, "预览");
                    ui.add_space(6.0);
                    self.preview_card(ui, cfg, running);
                });
                ui.add_space(12.0);
                theme::float_card().show(ui, |ui| {
                    ui.set_min_width(286.0);
                    theme::section(ui, "运行状态");
                    ui.add_space(6.0);
                    if running {
                        let info = self.running.get(&cfg.id).map(|vm| {
                            (
                                vm.pid(),
                                vm.started_at.elapsed().as_secs(),
                                vm.ports.serial,
                                vm.ports.vnc,
                            )
                        });
                        if let Some((pid, secs, serial, vnc)) = info {
                            theme::kv(ui, "PID", &pid.to_string());
                            theme::kv(
                                ui,
                                "已运行",
                                &format!("{} 分 {} 秒", secs / 60, secs % 60),
                            );
                            theme::kv(ui, "串口", &serial.to_string());
                            theme::kv(ui, "VNC", &vnc.to_string());
                        }
                        let (cpu, mem) = self.vm_usage(&cfg.id);
                        theme::kv(ui, "CPU", &format!("{:.1} %", cpu));
                        theme::kv(ui, "内存", &runtime::human_size(mem));
                    } else {
                        ui.label(
                            RichText::new("当前未运行").size(13.0).color(theme::MUTED),
                        );
                    }
                });
            });
        });
    }

    fn tab_snapshots(&mut self, ui: &mut egui::Ui, cfg: &VmConfig, running: bool) {
        theme::float_card().show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::section(ui, "系统快照");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!running && cfg.disk.is_some(), theme::ghost("刷新"))
                        .clicked()
                    {
                        self.snapshot_refresh(cfg);
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("qcow2 内部快照：恢复后硬盘回到拍摄那一刻；需关机操作。")
                    .size(12.0)
                    .color(theme::MUTED),
            );
            ui.add_space(8.0);

            if cfg.disk.is_none() {
                ui.label(
                    RichText::new("没有独立系统盘，无法拍快照")
                        .size(13.0)
                        .color(theme::MUTED),
                );
                return;
            }
            if running {
                ui.label(
                    RichText::new("虚拟机运行中，关机后才能新建 / 恢复 / 删除快照")
                        .size(12.0)
                        .color(theme::WARN),
                );
                return;
            }

            ui.horizontal(|ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut self.snap_name)
                        .hint_text("快照名，如 装好系统后")
                        .desired_width(240.0),
                );
                if ui
                    .add_enabled(!self.snap_name.trim().is_empty(), theme::primary("拍快照"))
                    .clicked()
                {
                    if let (Some(engine), Some(disk)) = (self.engine.clone(), cfg.disk.clone()) {
                        let name = self.snap_name.trim().to_string();
                        match engine.snapshot_create(&disk, &name) {
                            Ok(()) => {
                                self.snap_name.clear();
                                self.snapshot_refresh(cfg);
                                self.notify("快照已创建", true);
                            }
                            Err(e) => self.notify(format!("{e}"), false),
                        }
                    }
                }
            });
            ui.add_space(8.0);

            let list = self.snapshot_list_cached(cfg);
            if list.is_empty() {
                ui.label(RichText::new("还没有快照").size(13.0).color(theme::MUTED));
            }
            let mut apply: Option<String> = None;
            let mut del: Option<String> = None;
            for s in list {
                ui.horizontal(|ui| {
                    theme::dot(ui, theme::ACCENT);
                    ui.label(RichText::new(&s.name).size(13.5).strong());
                    ui.label(
                        RichText::new(format!("（{}）", s.date))
                            .size(11.5)
                            .color(theme::MUTED),
                    );
                    ui.label(RichText::new(&s.vm_size).size(11.5).color(theme::MUTED));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.add(theme::ghost("删除")).clicked() {
                            del = Some(s.name.clone());
                        }
                        if ui.add(theme::ghost("恢复")).clicked() {
                            apply = Some(s.name.clone());
                        }
                    });
                });
            }
            if let (Some(name), Some(engine)) = (apply, self.engine.clone()) {
                if let Some(disk) = cfg.disk.clone() {
                    match engine.snapshot_apply(&disk, &name) {
                        Ok(()) => {
                            self.snapshot_refresh(cfg);
                            self.notify(format!("已恢复到快照 {name}"), true);
                        }
                        Err(e) => self.notify(format!("{e}"), false),
                    }
                }
            }
            if let (Some(name), Some(engine)) = (del, self.engine.clone()) {
                if let Some(disk) = cfg.disk.clone() {
                    match engine.snapshot_delete(&disk, &name) {
                        Ok(()) => {
                            self.snapshot_refresh(cfg);
                            self.notify("快照已删除", true);
                        }
                        Err(e) => self.notify(format!("{e}"), false),
                    }
                }
            }
        });
    }

    fn tab_display(&mut self, ui: &mut egui::Ui, cfg: &VmConfig, running: bool) {
        if cfg.headless {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("这台设为「无窗口」，没有画面。可在「设置」里改成内嵌显示。")
                        .size(13.0)
                        .color(theme::MUTED),
                );
            });
            return;
        }
        if !cfg.embedded {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("这台使用「独立窗口」显示，画面在单独的 QEMU 窗口里。")
                        .size(13.0)
                        .color(theme::MUTED),
                );
                ui.label(
                    RichText::new("想在这里看画面：设置 → 显示方式 → 内嵌显示，然后重启。")
                        .size(12.0)
                        .color(theme::MUTED),
                );
            });
            return;
        }
        let view = self.vnc.entry(cfg.id.clone()).or_default();
        view.show(ui, running);
    }

    fn tab_console(&mut self, ui: &mut egui::Ui, id: &str, running: bool) {
        if !running {
            ui.add_space(30.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new("虚拟机未运行，启动后这里显示串口控制台")
                        .size(13.0)
                        .color(theme::MUTED),
                );
            });
            return;
        }
        let text = self
            .consoles
            .get(id)
            .map(|c| c.text())
            .unwrap_or_default();
        let connected = self
            .consoles
            .get(id)
            .map(|c| c.state() == CONSOLE_CONNECTED)
            .unwrap_or(false);
        egui::Frame::none()
            .fill(theme::CONSOLE_BG)
            .rounding(Rounding::same(12.0))
            .inner_margin(egui::Margin::same(12.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(if connected { "串口已连接" } else { "串口等待中…" })
                            .size(11.5)
                            .color(if connected {
                                Color32::from_rgb(0x86, 0xEF, 0xAC)
                            } else {
                                theme::WARN
                            }),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new("清屏")
                                        .size(11.5)
                                        .color(Color32::from_rgb(0x9C, 0xA3, 0xAF)),
                                )
                                .fill(Color32::from_rgb(0x1F, 0x2A, 0x3C))
                                .rounding(Rounding::same(6.0)),
                            )
                            .clicked()
                        {
                            if let Some(c) = self.consoles.get(id) {
                                c.clear();
                            }
                        }
                    });
                });
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(if text.is_empty() {
                                    "（暂无输出）"
                                } else {
                                    &text
                                })
                                .monospace()
                                .size(12.0)
                                .color(Color32::from_rgb(0xD7, 0xDE, 0xE9)),
                            )
                            .wrap(),
                        );
                    });
            });
        ui.add_space(8.0);
        let input_buf = self.console_input.entry(id.to_string()).or_default();
        ui.horizontal(|ui| {
            let resp = ui.add(
                egui::TextEdit::singleline(input_buf)
                    .hint_text("输入命令后回车（直接发到虚拟机串口）")
                    .desired_width((ui.available_width() - 96.0).max(160.0))
                    .font(egui::TextStyle::Monospace),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let send = ui.add(theme::primary("发送")).clicked();
            if (enter || send) && !input_buf.is_empty() {
                if let Some(c) = self.consoles.get(id) {
                    c.send_line(input_buf);
                }
                input_buf.clear();
                resp.request_focus();
            }
        });
    }

    fn tab_network(&mut self, ui: &mut egui::Ui, cfg: &VmConfig, running: bool) {
        let mut c = cfg.clone();
        let mut changed = false;
        let mut open: Option<String> = None;
        theme::float_card().show(ui, |ui| {
            ui.horizontal(|ui| {
                theme::section(ui, "端口转发");
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add(theme::ghost("+ 添加")).clicked() {
                        let next = c
                            .port_forwards
                            .last()
                            .map(|p| p.host.saturating_add(1))
                            .unwrap_or(8080);
                        c.port_forwards
                            .push(ztvm_core::PortForward { host: next, guest: 80 });
                        changed = true;
                    }
                });
            });
            ui.add_space(4.0);
            ui.label(
                RichText::new("虚拟机走 QEMU 用户模式（NAT），可直接上网；外界访问靠这些转发规则。")
                    .size(12.0)
                    .color(theme::MUTED),
            );
            ui.add_space(8.0);
            if c.port_forwards.is_empty() {
                ui.label(RichText::new("暂无规则").size(13.0).color(theme::MUTED));
            }
            let mut remove = None;
            for (i, pf) in c.port_forwards.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("127.0.0.1 :").size(12.5).color(theme::MUTED));
                    if ui
                        .add(egui::DragValue::new(&mut pf.host).range(1..=65535))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("→ 虚拟机");
                    if ui
                        .add(egui::DragValue::new(&mut pf.guest).range(1..=65535))
                        .changed()
                    {
                        changed = true;
                    }
                    if ui
                        .add_enabled(running, theme::ghost("打开"))
                        .on_hover_text(format!("浏览器打开 http://127.0.0.1:{}", pf.host))
                        .clicked()
                    {
                        open = Some(format!("http://127.0.0.1:{}", pf.host));
                    }
                    if ui.add(theme::ghost("删除")).clicked() {
                        remove = Some(i);
                    }
                });
            }
            if let Some(i) = remove {
                c.port_forwards.remove(i);
                changed = true;
            }
        });
        if let Some(u) = open {
            open_url(&u);
        }
        if changed {
            c.updated_at = ztvm_core::now_string();
            if c.save().is_ok() {
                self.reload();
                self.notify(
                    if running {
                        "规则已保存，重启虚拟机后生效"
                    } else {
                        "规则已保存"
                    },
                    true,
                );
            }
        }
    }

    fn tab_logs(&mut self, ui: &mut egui::Ui, cfg: &VmConfig) {
        let path = cfg.log_path();
        let need = match self.log_cache.get(&cfg.id) {
            Some((t, _)) => t.elapsed() > Duration::from_millis(900),
            None => true,
        };
        if need {
            let text = runtime::tail_text(&path, 30000);
            self.log_cache
                .insert(cfg.id.clone(), (Instant::now(), text));
        }
        let text = self
            .log_cache
            .get(&cfg.id)
            .map(|(_, t)| t.clone())
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("日志：{}", path.display()))
                    .size(11.5)
                    .color(theme::MUTED),
            );
            if ui.add(theme::ghost("打开目录")).clicked() {
                let dir = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
                open_path(dir);
            }
        });
        ui.add_space(6.0);
        egui::Frame::none()
            .fill(theme::CONSOLE_BG)
            .rounding(Rounding::same(12.0))
            .inner_margin(egui::Margin::same(12.0))
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(460.0)
                    .stick_to_bottom(true)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(if text.is_empty() { "（暂无日志）" } else { &text })
                                    .monospace()
                                    .size(12.0)
                                    .color(Color32::from_rgb(0xD7, 0xDE, 0xE9)),
                            )
                            .wrap(),
                        );
                    });
            });
    }

    // ---------------- 介质页 ----------------

    fn page_media(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("介质管理器").size(19.0).strong());
        ui.label(
            RichText::new("系统盘、数据盘、安装镜像一览；磁盘按稀疏方式增长，用多少占多少")
                .size(12.0)
                .color(theme::MUTED),
        );
        ui.add_space(10.0);

        struct Item {
            name: String,
            path: PathBuf,
            kind: &'static str,
            owner: String,
            virt: String,
            actual: u64,
        }
        let mut items: Vec<Item> = Vec::new();
        for v in &self.vms {
            if let Some(d) = v.disk.as_ref() {
                items.push(Item {
                    name: ztvm_core::model::file_name_of(d),
                    path: d.clone(),
                    kind: "系统盘",
                    owner: v.name.clone(),
                    virt: format!("{} GB", v.disk_gb),
                    actual: Engine::disk_usage(d),
                });
            }
            for d in &v.extra_disks {
                let gb = self
                    .engine
                    .as_ref()
                    .and_then(|e| e.virtual_size_gb(d))
                    .unwrap_or(0);
                items.push(Item {
                    name: ztvm_core::model::file_name_of(d),
                    path: d.clone(),
                    kind: "数据盘",
                    owner: v.name.clone(),
                    virt: format!("{} GB", gb),
                    actual: Engine::disk_usage(d),
                });
            }
            if let Some(m) = v.media.as_ref() {
                let ext = m
                    .extension()
                    .map(|e| e.to_string_lossy().to_uppercase())
                    .unwrap_or_default();
                items.push(Item {
                    name: ztvm_core::model::file_name_of(m),
                    path: m.clone(),
                    kind: if ext.contains("ISO") { "光盘镜像" } else { "磁盘镜像" },
                    owner: v.name.clone(),
                    virt: "-".into(),
                    actual: Engine::disk_usage(m),
                });
            }
        }

        theme::float_card().show(ui, |ui| {
            let total = ui.available_width();
            ui.set_min_width((total - 36.0).max(320.0));
            egui::Grid::new("media_grid")
                .num_columns(4)
                .spacing([24.0, 10.0])
                .min_col_width(90.0)
                .striped(false)
                .show(ui, |ui| {
                    ui.label(RichText::new("名称").size(12.5).color(theme::MUTED));
                    ui.label(RichText::new("类型").size(12.5).color(theme::MUTED));
                    ui.label(RichText::new("虚拟容量").size(12.5).color(theme::MUTED));
                    ui.label(RichText::new("实际占用").size(12.5).color(theme::MUTED));
                    ui.end_row();

                    if items.is_empty() {
                        ui.label(RichText::new("还没有介质").size(13.0).color(theme::MUTED));
                        ui.end_row();
                    }
                    for it in items {
                        ui.vertical(|ui| {
                            ui.set_max_width((total - 320.0).max(200.0));
                            ui.label(RichText::new(&it.name).size(13.0));
                            ui.label(
                                RichText::new(format!("{} · {}", it.owner, it.path.display()))
                                    .size(11.0)
                                    .color(Color32::from_rgb(0x9A, 0xA1, 0xAE)),
                            );
                        });
                        ui.label(RichText::new(it.kind).size(12.0).color(theme::MUTED));
                        ui.label(RichText::new(&it.virt).size(12.0).color(theme::MUTED));
                        ui.label(
                            RichText::new(runtime::human_size(it.actual))
                                .size(12.0)
                                .color(theme::MUTED),
                        );
                        ui.end_row();
                    }
                });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.add(theme::ghost("打开磁盘目录")).clicked() {
                    open_path(VmConfig::disks_dir());
                }
                if ui.add(theme::ghost("打开镜像目录")).clicked() {
                    open_path(PathBuf::from(r"D:\ZtVM\images"));
                }
            });
        });
    }

    // ---------------- 网络页 ----------------

    fn page_network(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("网络管理").size(19.0).strong());
        ui.label(
            RichText::new("使用 QEMU 用户模式网络（NAT）：虚拟机可上网，外部访问靠端口转发")
                .size(12.0)
                .color(theme::MUTED),
        );
        ui.add_space(10.0);
        let mut any = false;
        let mut opens: Vec<String> = Vec::new();
        for v in self.vms.clone() {
            if v.port_forwards.is_empty() {
                continue;
            }
            any = true;
            let running = self.is_running(&v.id);
            theme::float_card().show(ui, |ui| {
                ui.set_min_width((ui.available_width() - 36.0).max(320.0));
                ui.horizontal(|ui| {
                    theme::section(ui, &v.name);
                    if running {
                        theme::chip(
                            ui,
                            "运行中",
                            theme::OK,
                            Color32::from_rgb(0xE8, 0xF7, 0xED),
                        );
                    }
                });
                ui.add_space(6.0);
                for pf in &v.port_forwards {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("127.0.0.1:{}", pf.host))
                                .size(13.0)
                                .monospace(),
                        );
                        ui.label(RichText::new("→").size(13.0).color(theme::MUTED));
                        ui.label(
                            RichText::new(format!("虚拟机 :{}", pf.guest))
                                .size(13.0)
                                .monospace(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.add_enabled(running, theme::ghost("打开")).clicked() {
                                opens.push(format!("http://127.0.0.1:{}", pf.host));
                            }
                        });
                    });
                }
            });
            ui.add_space(10.0);
        }
        if !any {
            theme::float_card().show(ui, |ui| {
                ui.label(
                    RichText::new("还没有配置任何端口转发。在虚拟机的「网络」页里添加。")
                        .size(13.0)
                        .color(theme::MUTED),
                );
            });
        }
        for u in opens {
            open_url(&u);
        }
    }

    // ---------------- 资源页 ----------------

    fn page_resources(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("资源监视").size(19.0).strong());
        ui.label(
            RichText::new("主机与虚拟机实时占用，每秒刷新")
                .size(12.0)
                .color(theme::MUTED),
        );
        ui.add_space(10.0);

        let snap = self.snap();
        let cpu = snap.host_cpu;
        let mem_frac = if snap.host_total > 0 {
            snap.host_used as f32 / snap.host_total as f32
        } else {
            0.0
        };
        let mem_text = format!(
            "{:.1} / {:.1} GB",
            snap.host_used as f64 / 1024.0 / 1024.0 / 1024.0,
            snap.host_total as f64 / 1024.0 / 1024.0 / 1024.0
        );

        ui.horizontal(|ui| {
            theme::float_card().show(ui, |ui| {
                ui.set_min_width(150.0);
                ui.set_max_width(150.0);
                ui.vertical_centered(|ui| {
                    theme::gauge(
                        ui,
                        116.0,
                        cpu / 100.0,
                        theme::ACCENT,
                        &format!("{:.0}%", cpu),
                    );
                    ui.label(RichText::new("主机 CPU").size(12.5).color(theme::MUTED));
                });
            });
            ui.add_space(12.0);
            theme::float_card().show(ui, |ui| {
                ui.set_min_width(150.0);
                ui.set_max_width(150.0);
                ui.vertical_centered(|ui| {
                    theme::gauge(
                        ui,
                        116.0,
                        mem_frac,
                        theme::OK,
                        &format!("{:.0}%", mem_frac * 100.0),
                    );
                    ui.label(RichText::new("主机内存").size(12.5).color(theme::MUTED));
                    ui.label(RichText::new(mem_text).size(11.0).color(theme::MUTED));
                });
            });
            ui.add_space(12.0);
            theme::float_card().show(ui, |ui| {
                ui.set_min_width(150.0);
                ui.set_max_width(150.0);
                ui.vertical_centered(|ui| {
                    ui.add_space(12.0);
                    ui.label(
                        RichText::new(self.vms.len().to_string())
                            .size(30.0)
                            .strong()
                            .color(theme::TEXT),
                    );
                    ui.label(RichText::new("虚拟机总数").size(11.5).color(theme::MUTED));
                    ui.add_space(4.0);
                    ui.label(
                        RichText::new(format!("{} 台运行", self.running.len()))
                            .size(11.0)
                            .color(theme::MUTED),
                    );
                    ui.add_space(12.0);
                });
            });
        });

        ui.add_space(12.0);
        theme::float_card().show(ui, |ui| {
            ui.set_min_width((ui.available_width() - 36.0).max(320.0));
            theme::section(ui, "运行中的虚拟机");
            ui.add_space(8.0);
            let ids: Vec<String> = self.running.keys().cloned().collect();
            if ids.is_empty() {
                ui.label(
                    RichText::new("当前没有运行中的虚拟机")
                        .size(13.0)
                        .color(theme::MUTED),
                );
            }
            for id in ids {
                let name = self
                    .vms
                    .iter()
                    .find(|v| v.id == id)
                    .map(|v| v.name.clone())
                    .unwrap_or_else(|| id.clone());
                let (cpu, mem) = self.vm_usage(&id);
                let uptime = self
                    .running
                    .get(&id)
                    .map(|vm| vm.started_at.elapsed().as_secs())
                    .unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        [180.0, 20.0],
                        egui::Label::new(RichText::new(&name).size(13.5)),
                    );
                    ui.label(
                        RichText::new(format!("CPU {cpu:.1}%"))
                            .size(12.0)
                            .color(theme::MUTED),
                    );
                    ui.add_space(4.0);
                    theme::bar(ui, cpu / 100.0, theme::ACCENT, 120.0);
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!("内存 {}", runtime::human_size(mem)))
                            .size(12.0)
                            .color(theme::MUTED),
                    );
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new(format!("已运行 {} 分 {} 秒", uptime / 60, uptime % 60))
                            .size(12.0)
                            .color(theme::MUTED),
                    );
                });
            }
        });
    }

    // ---------------- 关于页 ----------------

    fn page_about(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("关于 智特 VM").size(19.0).strong());
        ui.add_space(10.0);
        let card_w = (ui.available_width() - 36.0).min(880.0).max(320.0);
        theme::float_card().show(ui, |ui| {
            ui.set_min_width(card_w);
            ui.label(RichText::new("智特 VM（ZtVM）").size(16.0).strong());
            ui.label(
                RichText::new(format!("版本 {}", env!("CARGO_PKG_VERSION")))
                    .size(12.0)
                    .color(theme::MUTED),
            );
            ui.add_space(8.0);
            ui.label(
                RichText::new("图形化虚拟机管理器：Rust + egui 外壳，内置 QEMU 引擎（只调用、不修改）。")
                    .size(13.0),
            );
            ui.label(
                RichText::new("支持 x86_64 / arm64 架构、内嵌 VNC 显示、快照、克隆、多磁盘、端口转发。")
                    .size(13.0),
            );
        });
        ui.add_space(12.0);
        theme::float_card().show(ui, |ui| {
            ui.set_min_width(card_w);
            theme::section(ui, "版权信息");
            ui.add_space(6.0);
            theme::kv(ui, "版权所有", "浩运 智特，保留所有权利");
            theme::kv(ui, "官网", "www.ztite.cn");
            theme::kv(ui, "联系人", "王广勇 13969585637");
            theme::kv(ui, "地址", "山东省聊城市冠县柳林镇崔庄村");
            ui.add_space(6.0);
            ui.label(
                RichText::new("禁止私自复用、分发、商用、开源、二次移植，仅限授权用户使用。")
                    .size(12.0)
                    .color(theme::DANGER),
            );
            ui.add_space(6.0);
            ui.label(
                RichText::new(format!(
                    "© 2026 浩运 智特 · 智特 VM {} · www.ztite.cn",
                    env!("CARGO_PKG_VERSION")
                ))
                .size(11.5)
                .color(theme::MUTED),
            );
        });
        ui.add_space(12.0);
        theme::float_card().show(ui, |ui| {
            ui.set_min_width(card_w);
            theme::section(ui, "内置引擎与许可");
            ui.add_space(6.0);
            if let Some(e) = self.engine.as_ref() {
                theme::kv(ui, "引擎版本", &e.version);
                theme::kv(ui, "引擎目录", &e.dir.display().to_string());
                theme::kv(ui, "许可", "GPLv2（QEMU 原样分发，未修改）");
                theme::kv(ui, "许可文本", "engine/qemu/COPYING");
            } else if let Some(err) = self.engine_error.as_ref() {
                ui.label(RichText::new(err).size(12.0).color(theme::WARN));
            }
        });
    }

    // ---------------- 后台轮询 ----------------

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(msg) = self.bg_rx.try_recv() {
            match msg {
                BgMsg::Stopped(id, r) => {
                    self.stop_requests.remove(&id);
                    match r {
                        Ok(()) => self.notify("已关机", true),
                        Err(e) => self.notify(format!("关机异常：{e}"), false),
                    }
                }
            }
        }
        let ids: Vec<String> = self.running.keys().cloned().collect();
        for id in ids {
            let alive = self
                .running
                .get_mut(&id)
                .map(|v| v.is_running())
                .unwrap_or(false);
            if !alive {
                self.running.remove(&id);
                self.consoles.remove(&id);
                if let Some(v) = self.vnc.get_mut(&id) {
                    v.detach();
                }
                self.notify("虚拟机进程已退出", true);
            }
        }
        let running: Vec<(String, u32)> = self
            .running
            .iter()
            .map(|(id, vm)| (id.clone(), vm.pid()))
            .collect();
        // 只把运行中的 PID 交给后台采样线程，界面线程不做任何采集
        if let Ok(mut g) = self.metric_pids.lock() {
            if *g != running {
                *g = running;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(400));
    }
}

impl eframe::App for ZtVmApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.pump(ctx);
        self.top_bar(ctx);
        self.rail(ctx);
        if self.page == Page::Vms {
            self.vm_list_panel(ctx);
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(theme::BG)
                    .inner_margin(egui::Margin::symmetric(20.0, 16.0)),
            )
            .show(ctx, |ui| match self.page {
                Page::Vms => self.vm_detail(ui),
                Page::Media => self.page_media(ui),
                Page::Network => self.page_network(ui),
                Page::Resources => self.page_resources(ui),
                Page::About => self.page_about(ui),
            });

        // 新建向导
        if let Some(mut w) = self.wizard.take() {
            let engine = self.engine.clone();
            match w.show(ctx, engine.as_ref()) {
                Some(Ok(id)) => {
                    self.reload();
                    self.selected = Some(id);
                    self.tab = VmTab::Detail;
                    self.page = Page::Vms;
                    self.notify("虚拟机已创建", true);
                }
                Some(Err(e)) if e.is_empty() => {}
                Some(Err(e)) => self.notify(e, false),
                None => self.wizard = Some(w),
            }
        }

        // 编辑
        if let Some(mut ed) = self.editor.take() {
            let engine = self.engine.clone();
            let has_disk = self
                .vms
                .iter()
                .find(|v| v.id == ed.id)
                .map(|v| v.disk.is_some())
                .unwrap_or(false);
            match ed.show(ctx, engine.as_ref(), has_disk) {
                Some(Ok(_)) => {
                    self.reload();
                    self.tab = VmTab::Detail;
                    self.notify("修改已保存，重启虚拟机后生效", true);
                }
                Some(Err(e)) if e.is_empty() => {}
                Some(Err(e)) => self.notify(e, false),
                None => self.editor = Some(ed),
            }
        }

        // 删除确认
        if let Some(id) = self.confirm_delete.clone() {
            let name = self
                .vms
                .iter()
                .find(|v| v.id == id)
                .map(|v| v.name.clone())
                .unwrap_or_default();
            let mut cancel = false;
            let mut do_delete = false;
            egui::Window::new("删除虚拟机")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
                .default_width(420.0)
                .frame(theme::card_frame())
                .show(ctx, |ui| {
                    ui.label(RichText::new(format!("确定删除「{name}」？")).size(14.0));
                    ui.label(
                        RichText::new("虚拟硬盘文件会一起删除，不可恢复。")
                            .size(12.0)
                            .color(theme::DANGER),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(theme::ghost("取消")).clicked() {
                            cancel = true;
                        }
                        if ui.add(theme::danger("删除")).clicked() {
                            do_delete = true;
                        }
                    });
                });
            if do_delete {
                self.delete_vm(&id);
                self.confirm_delete = None;
            } else if cancel {
                self.confirm_delete = None;
            }
        }

        // 版权状态栏
        egui::TopBottomPanel::bottom("status")
            .exact_height(26.0)
            .frame(
                egui::Frame::none()
                    .fill(theme::CARD)
                    .inner_margin(egui::Margin::symmetric(18.0, 4.0)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("版权所有 浩运 智特 保留所有权利 · www.ztite.cn")
                            .size(11.0)
                            .color(theme::MUTED),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(e) = self.engine.as_ref() {
                            ui.label(
                                RichText::new(format!("内置 QEMU {} · GPLv2", e.version))
                                    .size(11.0)
                                    .color(theme::MUTED),
                            );
                        }
                    });
                });
            });

        // 轻提示
        if let Some((msg, ok, at)) = self.toast.clone() {
            if at.elapsed() < Duration::from_secs(4) {
                egui::TopBottomPanel::bottom("toast")
                    .frame(egui::Frame::none().fill(Color32::TRANSPARENT))
                    .show(ctx, |ui| {
                        ui.vertical_centered(|ui| {
                            egui::Frame::none()
                                .fill(if ok {
                                    Color32::from_rgb(0x11, 0x33, 0x22)
                                } else {
                                    Color32::from_rgb(0x3B, 0x17, 0x17)
                                })
                                .rounding(Rounding::same(8.0))
                                .inner_margin(egui::Margin::symmetric(14.0, 8.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&msg).size(12.5).color(if ok {
                                            Color32::from_rgb(0xB9, 0xF6, 0xD0)
                                        } else {
                                            Color32::from_rgb(0xFE, 0xCA, 0xCA)
                                        }),
                                    );
                                });
                        });
                    });
                ctx.request_repaint_after(Duration::from_millis(200));
            } else {
                self.toast = None;
            }
        }
    }
}

fn open_path(p: PathBuf) {
    let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
}

fn open_url(url: &str) {
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}
