//! 虚拟机配置模型与本地存储。

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// 客户机架构
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Arch {
    X86_64,
    Aarch64,
}

impl Arch {
    pub fn label(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64",
            Arch::Aarch64 => "arm64",
        }
    }

    pub fn full_label(self) -> &'static str {
        match self {
            Arch::X86_64 => "x86_64（Intel / AMD）",
            Arch::Aarch64 => "arm64（ARM 64 位）",
        }
    }

    pub fn qemu_exe(self) -> &'static str {
        match self {
            Arch::X86_64 => "qemu-system-x86_64.exe",
            Arch::Aarch64 => "qemu-system-aarch64.exe",
        }
    }

    pub fn is_x86(self) -> bool {
        matches!(self, Arch::X86_64)
    }

    pub fn all() -> [Arch; 2] {
        [Arch::X86_64, Arch::Aarch64]
    }
}

/// 端口转发规则：宿主 host 端口 → 客户机 guest 端口
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct PortForward {
    pub host: u16,
    pub guest: u16,
}

impl PortForward {
    pub fn new(host: u16, guest: u16) -> Self {
        Self { host, guest }
    }
}

/// 一台虚拟机的完整配置
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct VmConfig {
    pub id: String,
    pub name: String,
    pub arch: Arch,
    pub cpus: u8,
    pub mem_mb: u32,
    /// 系统盘（qcow2）。当以磁盘镜像直接启动时为 None。
    #[serde(default)]
    pub disk: Option<PathBuf>,
    /// 系统盘标称容量（GB），仅用于展示与新建时创建 qcow2。
    #[serde(default)]
    pub disk_gb: u32,
    /// 安装介质或直接使用的磁盘镜像（iso / img / qcow2）
    #[serde(default)]
    pub media: Option<PathBuf>,
    /// 是否用 UEFI 固件启动
    #[serde(default)]
    pub uefi: bool,
    /// 有安装介质时是否优先从硬盘启动（装机后打开）
    #[serde(default)]
    pub boot_disk_first: bool,
    /// 无窗口运行（只用控制台 / 端口转发访问）
    #[serde(default)]
    pub headless: bool,
    /// 内嵌显示：走 VNC，画面画在智特 VM 窗口里
    #[serde(default)]
    pub embedded: bool,
    /// 附加数据盘
    #[serde(default)]
    pub extra_disks: Vec<PathBuf>,
    /// x86 下是否启用 WHPX 硬件加速
    #[serde(default)]
    pub accel: bool,
    #[serde(default)]
    pub port_forwards: Vec<PortForward>,
    pub created_at: String,
    #[serde(default)]
    pub updated_at: String,
}

impl VmConfig {
    pub fn new(name: impl Into<String>, arch: Arch) -> Self {
        let now = now_string();
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            arch,
            cpus: 2,
            mem_mb: 2048,
            disk: None,
            disk_gb: 40,
            media: None,
            uefi: !arch.is_x86(),
            boot_disk_first: false,
            headless: false,
            embedded: true,
            extra_disks: Vec::new(),
            accel: arch.is_x86(),
            port_forwards: vec![PortForward::new(18080, 8080)],
            created_at: now.clone(),
            updated_at: now,
        }
    }

    /// 数据根目录：%APPDATA%\ZtVM
    pub fn data_dir() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::var_os("USERPROFILE")
                    .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
                    .unwrap_or_else(|| PathBuf::from("."))
            });
        base.join("ZtVM")
    }

    pub fn vms_dir() -> PathBuf {
        Self::data_dir().join("vms")
    }

    pub fn disks_dir() -> PathBuf {
        Self::data_dir().join("disks")
    }

    pub fn logs_dir() -> PathBuf {
        Self::data_dir().join("logs")
    }

    pub fn config_path(&self) -> PathBuf {
        Self::vms_dir().join(format!("{}.json", self.id))
    }

    pub fn log_path(&self) -> PathBuf {
        Self::logs_dir().join(format!("{}.log", self.id))
    }

    pub fn ensure_dirs() -> Result<()> {
        for d in [Self::vms_dir(), Self::disks_dir(), Self::logs_dir()] {
            fs::create_dir_all(&d).with_context(|| format!("创建目录失败：{}", d.display()))?;
        }
        Ok(())
    }

    /// 读取全部虚拟机配置，按创建时间升序
    pub fn load_all() -> Result<Vec<VmConfig>> {
        Self::ensure_dirs()?;
        let dir = Self::vms_dir();
        let mut list = Vec::new();
        for entry in fs::read_dir(&dir).with_context(|| format!("读取目录失败：{}", dir.display()))? {
            let entry = match entry {
                Ok(e) => e,
                Err(_) => continue,
            };
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("json") {
                continue;
            }
            match fs::read_to_string(&path) {
                Ok(text) => match serde_json::from_str::<VmConfig>(&text) {
                    Ok(cfg) => list.push(cfg),
                    Err(e) => eprintln!("配置损坏，已跳过 {}：{e}", path.display()),
                },
                Err(e) => eprintln!("读取失败 {}：{e}", path.display()),
            }
        }
        list.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(list)
    }

    pub fn load(id: &str) -> Result<VmConfig> {
        let path = Self::vms_dir().join(format!("{id}.json"));
        let text = fs::read_to_string(&path)
            .with_context(|| format!("读取配置失败：{}", path.display()))?;
        Ok(serde_json::from_str(&text)?)
    }

    pub fn save(&mut self) -> Result<()> {
        Self::ensure_dirs()?;
        self.updated_at = now_string();
        let path = self.config_path();
        let text = serde_json::to_string_pretty(self)?;
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, text.as_bytes())
            .with_context(|| format!("写入配置失败：{}", tmp.display()))?;
        fs::rename(&tmp, &path).with_context(|| format!("保存配置失败：{}", path.display()))?;
        Ok(())
    }

    /// 删除配置；delete_disk 为真时同时删除自建的系统盘
    pub fn remove(&self, delete_disk: bool) -> Result<()> {
        if delete_disk {
            if let Some(disk) = &self.disk {
                let _ = fs::remove_file(disk);
            }
        }
        let path = self.config_path();
        if path.exists() {
            fs::remove_file(&path).with_context(|| format!("删除配置失败：{}", path.display()))?;
        }
        Ok(())
    }

    /// 概览里展示的磁盘/介质描述
    pub fn storage_summary(&self) -> String {
        match (&self.disk, &self.media) {
            (Some(_disk), Some(media)) => format!(
                "系统盘 {} GB · 介质 {}",
                self.disk_gb,
                file_name_of(media)
            ),
            (Some(_), None) => format!("系统盘 {} GB", self.disk_gb),
            (None, Some(media)) => format!("镜像 {}", file_name_of(media)),
            (None, None) => "无磁盘".to_string(),
        }
    }

    /// 是否以「镜像直启」方式运行（没有独立系统盘）
    pub fn direct_image(&self) -> bool {
        self.disk.is_none() && self.media.is_some()
    }
}

pub fn file_name_of(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("未命名")
        .to_string()
}

pub fn now_string() -> String {
    chrono::Local::now().format("%Y-%m-%d %H:%M:%S").to_string()
}
