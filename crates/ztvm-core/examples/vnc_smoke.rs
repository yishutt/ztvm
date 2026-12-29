//! VNC 内嵌显示冒烟测试：启动一台无盘虚拟机，连上 VNC 拿到真实画面帧。
//!
//!   $env:APPDATA="D:\ZtVM\logs\testappdata"; cargo run --release --example vnc_smoke -p ztvm-core

use std::time::{Duration, Instant};
use ztvm_core::{Arch, Engine, VmConfig, Vnc};

fn main() -> anyhow::Result<()> {
    let engine = Engine::resolve()?;
    let mut cfg = VmConfig::new("smoke-vnc", Arch::X86_64);
    cfg.cpus = 1;
    cfg.mem_mb = 512;
    cfg.disk = None;
    cfg.media = None;
    cfg.embedded = true;
    cfg.headless = false;
    cfg.accel = false;
    cfg.port_forwards.clear();
    cfg.save()?;

    let mut vm = ztvm_core::runtime::launch(&cfg, &engine)?;
    println!("启动 PID {} vnc 端口 {}", vm.pid(), vm.ports.vnc);

    let vnc = Vnc::connect(vm.ports.vnc);
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut frames = 0u64;
    let mut size = (0u32, 0u32);
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(200));
        let (w, h, seq) = {
            let g = vnc.fb.lock().unwrap();
            (g.w, g.h, g.seq)
        };
        if w > 0 && seq > 1 {
            size = (w, h);
            frames = seq;
            if seq >= 3 {
                break;
            }
        }
    }
    println!("画面：{}x{}，帧序号 {}", size.0, size.1, frames);
    println!("状态：connected={} closed={} err={:?}", vnc.connected(), vnc.closed(), vnc.error_text());

    // 试试鼠标和键盘能不能发出去（不校验效果，只验证不报错）
    vnc.pointer(10, 10, 0);
    vnc.key(0xff0d, true);
    vnc.key(0xff0d, false);

    let ok = vm.powerdown(Duration::from_secs(5));
    if !ok {
        vm.force_kill();
    }
    let _ = cfg.remove(false);
    println!("清理完成");
    Ok(())
}
