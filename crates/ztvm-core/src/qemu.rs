//! QEMU 命令行参数生成与端口分配。

use crate::engine::Engine;
use crate::model::{Arch, VmConfig};
use anyhow::{bail, Result};
use std::net::TcpListener;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug)]
pub struct LaunchPorts {
    pub serial: u16,
    pub qmp: u16,
    /// 内嵌显示用的 VNC 端口（5900 段）
    pub vnc: u16,
}

impl LaunchPorts {
    pub fn alloc() -> Self {
        Self {
            serial: free_port(),
            qmp: free_port(),
            vnc: free_port_in(5900, 5999),
        }
    }
}

pub fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .and_then(|l| l.local_addr())
        .map(|a| a.port())
        .unwrap_or(0)
}

/// 在指定区间里找一个空闲端口
pub fn free_port_in(lo: u16, hi: u16) -> u16 {
    for p in lo..=hi {
        if !port_in_use(p) {
            return p;
        }
    }
    free_port()
}

pub fn port_in_use(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_err()
}

/// QEMU 的 file= 参数用逗号分隔键值，文件名里不允许逗号与分号
fn check_path(path: &Path) -> Result<()> {
    let s = path.to_string_lossy();
    if s.contains(',') || s.contains(';') {
        bail!(
            "文件路径里不能包含英文逗号或分号，请改名后再用：{}",
            path.display()
        );
    }
    if !path.exists() {
        bail!("文件不存在：{}", path.display());
    }
    Ok(())
}

fn image_format(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .as_deref()
    {
        Some("qcow2") | Some("qcow") => "qcow2",
        Some("vmdk") => "vmdk",
        Some("vdi") => "vdi",
        Some("vhdx") => "vhdx",
        _ => "raw",
    }
}

/// 组装完整启动命令（不含 exe 本身）
pub fn build_args(cfg: &VmConfig, engine: &Engine, ports: LaunchPorts) -> Result<Vec<String>> {
    if !engine.has_arch(cfg.arch) {
        bail!(
            "内置引擎里没有 {} 的模拟器：{}",
            cfg.arch.label(),
            cfg.arch.qemu_exe()
        );
    }

    let mut a: Vec<String> = Vec::new();
    let push2 = |a: &mut Vec<String>, k: &str, v: String| {
        a.push(k.to_string());
        a.push(v);
    };

    push2(&mut a, "-name", cfg.name.clone());
    push2(&mut a, "-m", cfg.mem_mb.to_string());
    push2(&mut a, "-smp", cfg.cpus.to_string());
    push2(&mut a, "-monitor", "none".into());
    push2(
        &mut a,
        "-serial",
        format!("tcp:127.0.0.1:{},server=on,wait=off", ports.serial),
    );
    push2(
        &mut a,
        "-qmp",
        format!("tcp:127.0.0.1:{},server=on,wait=off", ports.qmp),
    );

    // 显示：内嵌 VNC / 独立窗口 / 无窗口
    if cfg.headless {
        push2(&mut a, "-display", "none".into());
    } else if cfg.embedded {
        push2(&mut a, "-display", "none".into());
        // QEMU 的 -vnc 用的是「显示号」，实际端口 = 5900 + 显示号
        let disp = ports.vnc.saturating_sub(5900);
        push2(&mut a, "-vnc", format!("127.0.0.1:{disp}"));
    } else {
        push2(&mut a, "-display", "sdl".into());
    }

    // 网络：user 模式 + 端口转发
    let model = if cfg.arch.is_x86() {
        "e1000"
    } else {
        "virtio-net-pci"
    };
    let mut nic = format!("user,model={model}");
    for pf in &cfg.port_forwards {
        nic.push_str(&format!(",hostfwd=tcp:127.0.0.1:{}-:{}", pf.host, pf.guest));
    }
    push2(&mut a, "-nic", nic);

    // 判断启动顺序
    let media_is_iso = cfg
        .media
        .as_ref()
        .map(|p| {
            p.extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("iso"))
                .unwrap_or(false)
        })
        .unwrap_or(false);
    let has_disk = cfg.disk.is_some() || (cfg.media.is_some() && !media_is_iso);
    let boot = if media_is_iso && !cfg.boot_disk_first {
        "d"
    } else {
        "c"
    };

    match cfg.arch {
        Arch::X86_64 => {
            if cfg.accel {
                push2(&mut a, "-accel", "whpx".into());
            } else {
                push2(&mut a, "-accel", "tcg".into());
            }
            push2(&mut a, "-rtc", "base=localtime".into());
            if !cfg.headless {
                push2(&mut a, "-vga", "std".into());
            }
            push2(&mut a, "-device", "qemu-xhci".into());
            push2(&mut a, "-device", "usb-tablet".into());

            // 系统盘（或直接使用的磁盘镜像）走 IDE，兼容各类装机盘
            if let Some(disk) = cfg.disk.as_ref() {
                check_path(disk)?;
                push2(
                    &mut a,
                    "-drive",
                    format!(
                        "file={},format={},if=ide,index=0,cache=writeback",
                        disk.display(),
                        image_format(disk)
                    ),
                );
            } else if let Some(image) = cfg.media.as_ref().filter(|_| !media_is_iso) {
                check_path(image)?;
                push2(
                    &mut a,
                    "-drive",
                    format!(
                        "file={},format={},if=ide,index=0,cache=writeback",
                        image.display(),
                        image_format(image)
                    ),
                );
            }

            if media_is_iso {
                if let Some(iso) = cfg.media.as_ref() {
                    check_path(iso)?;
                    push2(&mut a, "-cdrom", iso.display().to_string());
                }
            }
        }
        Arch::Aarch64 => {
            let fw = engine.firmware("edk2-aarch64-code.fd");
            if !fw.is_file() {
                bail!("缺少 ARM64 UEFI 固件：{}", fw.display());
            }
            push2(&mut a, "-machine", "virt,highmem=on".into());
            push2(&mut a, "-cpu", "cortex-a72".into());
            push2(&mut a, "-bios", fw.display().to_string());
            if !cfg.headless {
                push2(&mut a, "-device", "virtio-gpu-pci".into());
            }
            push2(&mut a, "-device", "qemu-xhci".into());
            push2(&mut a, "-device", "usb-kbd".into());
            push2(&mut a, "-device", "usb-tablet".into());

            if let Some(disk) = cfg.disk.as_ref() {
                check_path(disk)?;
                push2(
                    &mut a,
                    "-drive",
                    format!(
                        "file={},format={},if=none,id=hd0,cache=writeback",
                        disk.display(),
                        image_format(disk)
                    ),
                );
                push2(&mut a, "-device", "virtio-blk-pci,drive=hd0".into());
            } else if let Some(image) = cfg.media.as_ref().filter(|_| !media_is_iso) {
                check_path(image)?;
                push2(
                    &mut a,
                    "-drive",
                    format!(
                        "file={},format={},if=none,id=hd0,cache=writeback",
                        image.display(),
                        image_format(image)
                    ),
                );
                push2(&mut a, "-device", "virtio-blk-pci,drive=hd0".into());
            }

            if media_is_iso {
                if let Some(iso) = cfg.media.as_ref() {
                    check_path(iso)?;
                    // ARM64 走 virtio-scsi 光驱：edk2 的 UEFI 能识别 virtio-scsi 里的 CD，
                    // 比 usb-storage 更容易在启动项里出现
                    push2(&mut a, "-device", "virtio-scsi-pci,id=scsi0".into());
                    push2(
                        &mut a,
                        "-drive",
                        format!(
                            "file={},media=cdrom,if=none,id=cd0,readonly=on",
                            iso.display()
                        ),
                    );
                    push2(&mut a, "-device", "scsi-cd,drive=cd0,bus=scsi0.0".into());
                }
            }
        }
    }

    // 附加数据盘
    for (i, disk) in cfg.extra_disks.iter().enumerate() {
        check_path(disk)?;
        if cfg.arch.is_x86() {
            let idx = i + 1;
            if idx > 3 {
                break;
            }
            push2(
                &mut a,
                "-drive",
                format!(
                    "file={},format={},if=ide,index={},cache=writeback",
                    disk.display(),
                    image_format(disk),
                    idx
                ),
            );
        } else {
            let id = format!("hd{}", i + 1);
            push2(
                &mut a,
                "-drive",
                format!(
                    "file={},format={},if=none,id={},cache=writeback",
                    disk.display(),
                    image_format(disk),
                    id
                ),
            );
            push2(&mut a, "-device", format!("virtio-blk-pci,drive={}", id));
        }
    }

    if has_disk {
        push2(&mut a, "-boot", format!("order={boot}"));
    } else {
        push2(&mut a, "-boot", "order=d".into());
    }

    Ok(a)
}

/// 完整命令的可读形式（写进日志，便于排错）
pub fn command_line(exe: &Path, args: &[String]) -> String {
    let mut s = format!("\"{}\"", exe.display());
    for a in args {
        if a.contains(' ') {
            s.push_str(&format!(" \"{a}\""));
        } else {
            s.push(' ');
            s.push_str(a);
        }
    }
    s
}

/// 新建虚拟机时的默认系统盘路径
pub fn default_disk_path(cfg: &VmConfig) -> PathBuf {
    VmConfig::disks_dir().join(format!("{}.qcow2", cfg.id))
}
