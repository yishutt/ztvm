//! 端到端冒烟测试：建配置 → 建盘 → 启动 → 观察 → ACPI 关机。
//!
//! 用法（把 APPDATA 指到临时目录，避免污染真实配置）：
//!   $env:APPDATA="D:\ZtVM\logs\testappdata"; cargo run --example headless_boot -p ztvm-core

use std::time::Duration;
use ztvm_core::{qemu, Arch, Engine, VmConfig};

fn main() -> anyhow::Result<()> {
    let engine = Engine::resolve()?;
    println!("引擎：{} @ {}", engine.version, engine.dir.display());

    let mut cfg = VmConfig::new("smoke-headless", Arch::X86_64);
    cfg.cpus = 1;
    cfg.mem_mb = 512;
    cfg.disk_gb = 1;
    cfg.headless = true;
    cfg.accel = false;
    cfg.port_forwards.clear();

    let disk = qemu::default_disk_path(&cfg);
    engine.create_qcow2(&disk, cfg.disk_gb)?;
    cfg.disk = Some(disk.clone());
    cfg.save()?;
    println!("磁盘：{} ({} 字节)", disk.display(), Engine::disk_usage(&disk));

    let mut vm = ztvm_core::runtime::launch(&cfg, &engine)?;
    println!("已启动 PID {} serial={} qmp={}", vm.pid(), vm.ports.serial, vm.ports.qmp);

    std::thread::sleep(Duration::from_secs(5));
    println!("5 秒后仍在运行：{}", vm.is_running());

    let status = vm.qmp("query-status")?;
    println!("QMP query-status：{status}");

    let ok = vm.powerdown(Duration::from_secs(8));
    println!("ACPI 关机成功：{}", ok);
    if !ok {
        vm.force_kill();
    }
    println!("日志尾部：\n{}", ztvm_core::runtime::tail_text(&vm.log_path, 600));

    let _ = cfg.remove(true);
    println!("测试配置与磁盘已清理");
    Ok(())
}
