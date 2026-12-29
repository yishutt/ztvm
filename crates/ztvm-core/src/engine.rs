//! QEMU 引擎定位。
//!
//! 运行期只认内置引擎：程序目录下的 engine\qemu。
//! 开发调试（debug 构建）才允许回落到本机已安装的 QEMU。

use crate::model::Arch;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

/// qcow2 内部快照
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub id: String,
    pub name: String,
    pub vm_size: String,
    pub date: String,
}

#[derive(Clone, Debug)]
pub struct Engine {
    pub dir: PathBuf,
    pub version: String,
}

impl Engine {
    /// 定位引擎目录
    pub fn resolve() -> Result<Self> {
        let mut tried: Vec<String> = Vec::new();
        for dir in Self::candidates() {
            if Self::is_valid(&dir) {
                let version = Self::probe_version(&dir);
                return Ok(Self { dir, version });
            }
            tried.push(dir.display().to_string());
        }
        bail!(
            "未找到内置 QEMU 引擎。\n已尝试：\n  {}",
            tried.join("\n  ")
        )
    }

    fn candidates() -> Vec<PathBuf> {
        let mut list = Vec::new();
        if let Some(env) = std::env::var_os("ZTVM_ENGINE") {
            list.push(PathBuf::from(env));
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(dir) = exe.parent() {
                list.push(dir.join("engine").join("qemu"));
                // 开发布局：target\debug\app.exe → 仓库根\engine\qemu
                list.push(dir.join("..").join("..").join("engine").join("qemu"));
                list.push(dir.join("..").join("..").join("..").join("engine").join("qemu"));
            }
        }
        if let Ok(cwd) = std::env::current_dir() {
            list.push(cwd.join("engine").join("qemu"));
        }
        // 仅调试构建允许回落到系统安装的 QEMU
        if cfg!(debug_assertions) {
            for p in [
                r"C:\Program Files\qemu",
                r"C:\Program Files (x86)\qemu",
                r"D:\Program Files\qemu",
            ] {
                list.push(PathBuf::from(p));
            }
        }
        list.into_iter().map(normalize).collect()
    }

    fn is_contradictory(dir: &Path) -> bool {
        !dir.is_dir()
    }

    pub fn is_valid(dir: &Path) -> bool {
        if Self::is_contradictory(dir) {
            return false;
        }
        dir.join("qemu-img.exe").is_file()
            && Arch::all()
                .iter()
                .any(|a| dir.join(a.qemu_exe()).is_file())
    }

    fn probe_version(dir: &Path) -> String {
        let out = Command::new(dir.join("qemu-img.exe"))
            .arg("--version")
            .output();
        match out {
            Ok(o) => {
                let text = String::from_utf8_lossy(&o.stdout);
                let line = text.lines().next().unwrap_or("QEMU").trim();
                line.trim_start_matches("QEMU emulator version")
                    .trim_start_matches("qemu-img version")
                    .trim()
                    .to_string()
            }
            Err(_) => "QEMU（版本未知）".to_string(),
        }
    }

    pub fn system_exe(&self, arch: Arch) -> PathBuf {
        self.dir.join(arch.qemu_exe())
    }

    pub fn qemu_img(&self) -> PathBuf {
        self.dir.join("qemu-img.exe")
    }

    pub fn share(&self) -> PathBuf {
        self.dir.join("share")
    }

    pub fn firmware(&self, name: &str) -> PathBuf {
        self.share().join(name)
    }

    pub fn has_arch(&self, arch: Arch) -> bool {
        self.system_exe(arch).is_file()
    }

    /// GPLv2 许可文本是否随包附带
    pub fn license_path(&self) -> PathBuf {
        self.dir.join("COPYING")
    }

    /// 新建 qcow2 系统盘
    pub fn create_qcow2(&self, path: &Path, gb: u32) -> Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("创建目录失败：{}", parent.display()))?;
        }
        let out = Command::new(self.qemu_img())
            .arg("create")
            .arg("-f")
            .arg("qcow2")
            .arg(path)
            .arg(format!("{gb}G"))
            .output()
            .context("调用 qemu-img 失败")?;
        if !out.status.success() {
            bail!(
                "创建磁盘失败：{}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(())
    }

    /// 把镜像转换/复制成 qcow2（稀疏，不一次性占满）
    pub fn convert_to_qcow2(&self, src: &Path, dst: &Path) -> Result<()> {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let out = Command::new(self.qemu_img())
            .args(["convert", "-O", "qcow2", "-p"])
            .arg(src)
            .arg(dst)
            .output()
            .context("调用 qemu-img 失败")?;
        if !out.status.success() {
            bail!("转换镜像失败：{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    /// 扩容 qcow2 系统盘（只能变大）
    pub fn resize_qcow2(&self, path: &Path, gb: u32) -> Result<()> {
        let out = Command::new(self.qemu_img())
            .arg("resize")
            .arg(path)
            .arg(format!("{gb}G"))
            .output()
            .context("调用 qemu-img resize 失败")?;
        if !out.status.success() {
            bail!("扩容失败：{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    /// 读取磁盘虚拟容量（GB，向上取整）
    pub fn virtual_size_gb(&self, path: &Path) -> Option<u32> {
        let out = Command::new(self.qemu_img())
            .args(["info", "--output=json"])
            .arg(path)
            .output()
            .ok()?;
        if !out.status.success() {
            return None;
        }
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
        let bytes = v.get("virtual-size")?.as_u64()?;
        Some(((bytes + (1 << 30) - 1) >> 30) as u32)
    }

    /// 复制/转换一块磁盘（用于克隆虚拟机，顺便压紧空间）
    pub fn clone_file(&self, src: &Path, dst: &Path) -> Result<()> {
        if let Some(parent) = dst.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let out = Command::new(self.qemu_img())
            .args(["convert", "-O", "qcow2"])
            .arg(src)
            .arg(dst)
            .output()
            .context("调用 qemu-img convert 失败")?;
        if !out.status.success() {
            bail!("复制磁盘失败：{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    /// qcow2 内部快照列表（虚拟机必须关着）
    pub fn snapshot_list(&self, disk: &Path) -> Result<Vec<Snapshot>> {
        let out = Command::new(self.qemu_img())
            .args(["snapshot", "-l"])
            .arg(disk)
            .output()
            .context("调用 qemu-img snapshot 失败")?;
        if !out.status.success() {
            bail!("读取快照失败：{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let mut list = Vec::new();
        for line in text.lines().skip(2) {
            let t: Vec<&str> = line.split_whitespace().collect();
            if t.len() < 3 || t[0].parse::<u64>().is_err() {
                continue;
            }
            let date = t
                .iter()
                .find(|s| s.len() == 10 && s.as_bytes().get(4) == Some(&b'-'))
                .map(|s| s.to_string())
                .unwrap_or_default();
            let time = t
                .iter()
                .find(|s| s.len() == 8 && s.as_bytes().get(2) == Some(&b':'))
                .map(|s| s.to_string())
                .unwrap_or_default();
            list.push(Snapshot {
                id: t[0].to_string(),
                name: t[1].to_string(),
                vm_size: t[2].to_string(),
                date: format!("{date} {time}").trim().to_string(),
            });
        }
        Ok(list)
    }

    pub fn snapshot_create(&self, disk: &Path, name: &str) -> Result<()> {
        let out = Command::new(self.qemu_img())
            .args(["snapshot", "-c", name])
            .arg(disk)
            .output()
            .context("调用 qemu-img snapshot 失败")?;
        if !out.status.success() {
            bail!("创建快照失败：{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    pub fn snapshot_apply(&self, disk: &Path, tag: &str) -> Result<()> {
        let out = Command::new(self.qemu_img())
            .args(["snapshot", "-a", tag])
            .arg(disk)
            .output()
            .context("调用 qemu-img snapshot 失败")?;
        if !out.status.success() {
            bail!("恢复快照失败：{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    pub fn snapshot_delete(&self, disk: &Path, tag: &str) -> Result<()> {
        let out = Command::new(self.qemu_img())
            .args(["snapshot", "-d", tag])
            .arg(disk)
            .output()
            .context("调用 qemu-img snapshot 失败")?;
        if !out.status.success() {
            bail!("删除快照失败：{}", String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(())
    }

    /// 磁盘实际占用字节
    pub fn disk_usage(path: &Path) -> u64 {
        std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
    }
}

fn normalize(p: PathBuf) -> PathBuf {
    // 折叠 .. 段，避免显示与日志里出现 a\..\b
    let mut out = PathBuf::new();
    for comp in p.components() {
        match comp {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}
