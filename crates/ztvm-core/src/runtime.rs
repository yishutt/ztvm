//! 运行期：拉起 QEMU 进程、QMP 控制（关机/暂停）、串口控制台通道。

use crate::engine::Engine;
use crate::model::VmConfig;
use crate::qemu::{self, LaunchPorts};
use anyhow::{anyhow, bail, Context, Result};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 正在运行的虚拟机
pub struct RunningVm {
    pub child: Child,
    pub ports: LaunchPorts,
    pub log_path: PathBuf,
    pub command_line: String,
    pub started_at: Instant,
    /// 请求了硬件加速但失败，已自动回落到软件模拟（TCG）
    pub fallback_tcg: bool,
}

impl RunningVm {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    pub fn is_running(&mut self) -> bool {
        match self.child.try_wait() {
            Ok(None) => true,
            _ => false,
        }
    }

    /// 请求 ACPI 关机，超时返回 false
    pub fn powerdown(&mut self, timeout: Duration) -> bool {
        if !self.is_running() {
            return true;
        }
        let _ = self.qmp("system_powerdown");
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if !self.is_running() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        false
    }

    pub fn force_kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    pub fn pause(&self) -> Result<()> {
        self.qmp("stop").map(|_| ())
    }

    pub fn resume(&self) -> Result<()> {
        self.qmp("cont").map(|_| ())
    }

    pub fn qmp(&self, cmd: &str) -> Result<serde_json::Value> {
        qmp_command(self.ports.qmp, cmd)
    }
}

/// 启动虚拟机
///
/// x86 打开硬件加速（WHPX）时，若 QEMU 因加速不可用而立刻退出，自动改走软件模拟重试一次。
pub fn launch(cfg: &VmConfig, engine: &Engine) -> Result<RunningVm> {
    match launch_once(cfg, engine, false) {
        Ok(vm) => Ok(vm),
        Err(first) => {
            if cfg.arch.is_x86() && cfg.accel {
                let tail = tail_text(&cfg.log_path(), 1500).to_lowercase();
                let accel_failed = tail.contains("whpx")
                    || tail.contains("accelerat")
                    || tail.contains("hyper-v");
                if accel_failed {
                    let mut soft = cfg.clone();
                    soft.accel = false;
                    match launch_once(&soft, engine, true) {
                        Ok(mut vm) => {
                            vm.fallback_tcg = true;
                            return Ok(vm);
                        }
                        Err(second) => return Err(second),
                    }
                }
            }
            Err(first)
        }
    }
}

fn launch_once(cfg: &VmConfig, engine: &Engine, with_flag: bool) -> Result<RunningVm> {
    let exe = engine.system_exe(cfg.arch);
    if !exe.is_file() {
        bail!("模拟器不存在：{}", exe.display());
    }

    let ports = LaunchPorts::alloc();
    let args = qemu::build_args(cfg, engine, ports)?;
    let line = qemu::command_line(&exe, &args);

    let log_path = cfg.log_path();
    if let Some(parent) = log_path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut log = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .with_context(|| format!("无法打开日志：{}", log_path.display()))?;
    let _ = writeln!(
        log,
        "\n===== {} 启动 {} =====",
        crate::model::now_string(),
        cfg.name
    );
    let _ = writeln!(log, "{line}");
    let _ = log.flush();

    let err_log = log.try_clone()?;

    let mut cmd = Command::new(&exe);
    cmd.args(&args)
        .current_dir(engine.dir.clone())
        .stdin(Stdio::null())
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err_log));
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    let child = cmd
        .spawn()
        .with_context(|| format!("启动 QEMU 失败：{}", exe.display()))?;

    // 等 QMP 端口起来，确认进程没立刻退出
    let mut vm = RunningVm {
        child,
        ports,
        log_path,
        command_line: line,
        started_at: Instant::now(),
        fallback_tcg: with_flag,
    };
    let deadline = Instant::now() + Duration::from_secs(8);
    loop {
        if !vm.is_running() {
            let tail = tail_text(&vm.log_path, 2000);
            bail!("虚拟机进程启动后立即退出。\n\n{tail}");
        }
        if TcpStream::connect_timeout(&addr(vm.ports.qmp), Duration::from_millis(200)).is_ok() {
            break;
        }
        if Instant::now() > deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(150));
    }

    Ok(vm)
}

fn addr(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

/// 执行一条 QMP 命令
pub fn qmp_command(port: u16, cmd: &str) -> Result<serde_json::Value> {
    let stream = TcpStream::connect_timeout(&addr(port), Duration::from_secs(3))
        .context("连接 QMP 失败")?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;

    // 问候语
    let mut line = String::new();
    reader.read_line(&mut line)?;

    // 握手
    writeln!(
        writer,
        "{{\"execute\":\"qmp_capabilities\"}}"
    )?;
    writer.flush()?;
    let mut handshake = String::new();
    reader.read_line(&mut handshake)?;

    let payload = format!("{{\"execute\":\"{}\"}}", cmd.replace('"', "\\\""));
    writeln!(writer, "{payload}")?;
    writer.flush()?;
    let mut resp = String::new();
    reader.read_line(&mut resp)?;
    if resp.trim().is_empty() {
        // 有些命令先回事件行，再回结果
        resp.clear();
        reader.read_line(&mut resp)?;
    }
    Ok(serde_json::from_str(resp.trim()).unwrap_or(serde_json::Value::Null))
}

/// 串口控制台通道状态
pub const CONSOLE_CONNECTING: u8 = 0;
pub const CONSOLE_CONNECTED: u8 = 1;
pub const CONSOLE_CLOSED: u8 = 2;

pub struct Console {
    pub buf: Arc<Mutex<String>>,
    tx: Sender<Vec<u8>>,
    pub state: Arc<AtomicU8>,
}

impl Console {
    /// 连接 QEMU 的串口 TCP 端口，之后双向收发
    pub fn attach(port: u16) -> Console {
        let buf = Arc::new(Mutex::new(String::new()));
        let state = Arc::new(AtomicU8::new(CONSOLE_CONNECTING));
        let (tx, rx) = channel::<Vec<u8>>();

        let buf2 = buf.clone();
        let state2 = state.clone();
        std::thread::spawn(move || {
            let stream = match connect_with_retry(port) {
                Some(s) => s,
                None => {
                    state2.store(CONSOLE_CLOSED, Ordering::Relaxed);
                    return;
                }
            };
            state2.store(CONSOLE_CONNECTED, Ordering::Relaxed);
            let _ = stream.set_nodelay(true);

            if let Ok(w) = stream.try_clone() {
                std::thread::spawn(move || writer_loop(w, rx));
            }
            reader_loop(stream, buf2, state2);
        });

        Console { buf, tx, state }
    }

    pub fn text(&self) -> String {
        self.buf.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn clear(&self) {
        if let Ok(mut s) = self.buf.lock() {
            s.clear();
        }
    }

    pub fn state(&self) -> u8 {
        self.state.load(Ordering::Relaxed)
    }

    pub fn send(&self, data: &[u8]) {
        let _ = self.tx.send(data.to_vec());
    }

    pub fn send_line(&self, line: &str) {
        let mut s = line.to_string();
        s.push('\r');
        self.send(s.as_bytes());
    }
}

fn connect_with_retry(port: u16) -> Option<TcpStream> {
    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline {
        if let Ok(s) = TcpStream::connect_timeout(&addr(port), Duration::from_millis(300)) {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    None
}

fn reader_loop(mut stream: TcpStream, buf: Arc<Mutex<String>>, state: Arc<AtomicU8>) {
    let mut tmp = [0u8; 4096];
    loop {
        match stream.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => {
                let chunk = String::from_utf8_lossy(&tmp[..n]).to_string();
                if let Ok(mut s) = buf.lock() {
                    s.push_str(&chunk);
                    const LIMIT: usize = 400_000;
                    if s.len() > LIMIT {
                        let mut cut = s.len() - LIMIT;
                        while cut < s.len() && !s.is_char_boundary(cut) {
                            cut += 1;
                        }
                        s.drain(..cut);
                    }
                }
            }
            Err(_) => break,
        }
    }
    state.store(CONSOLE_CLOSED, Ordering::Relaxed);
}

fn writer_loop(mut stream: TcpStream, rx: Receiver<Vec<u8>>) {
    while let Ok(bytes) = rx.recv() {
        if stream.write_all(&bytes).is_err() {
            break;
        }
        let _ = stream.flush();
    }
}

/// 读取日志尾部
pub fn tail_text(path: &std::path::Path, max_chars: usize) -> String {
    let text = std::fs::read(path)
        .map(|b| String::from_utf8_lossy(&b).to_string())
        .unwrap_or_default();
    if text.chars().count() <= max_chars {
        return text;
    }
    let skip = text.chars().count() - max_chars;
    text.chars().skip(skip).collect()
}

/// 进程是否还活着（按 pid，用于回收孤儿进程）
pub fn pid_alive(pid: u32) -> bool {
    let out = Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/NH"])
        .output();
    match out {
        Ok(o) => String::from_utf8_lossy(&o.stdout).contains(&pid.to_string()),
        Err(_) => false,
    }
}

/// 启动时回收上次残留的模拟器进程
pub fn kill_orphans() -> usize {
    let out = Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq qemu-system-x86_64.exe", "/NH"])
        .output();
    let mut killed = 0;
    if let Ok(o) = out {
        let text = String::from_utf8_lossy(&o.stdout).to_string();
        for line in text.lines() {
            if let Some(pid) = line.split_whitespace().nth(1) {
                if let Ok(pid) = pid.parse::<u32>() {
                    if Command::new("taskkill")
                        .args(["/PID", &pid.to_string(), "/F"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                    {
                        killed += 1;
                    }
                }
            }
        }
    }
    let out = Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq qemu-system-aarch64.exe", "/NH"])
        .output();
    if let Ok(o) = out {
        let text = String::from_utf8_lossy(&o.stdout).to_string();
        for line in text.lines() {
            if let Some(pid) = line.split_whitespace().nth(1) {
                if let Ok(pid) = pid.parse::<u32>() {
                    if Command::new("taskkill")
                        .args(["/PID", &pid.to_string(), "/F"])
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                    {
                        killed += 1;
                    }
                }
            }
        }
    }
    killed
}

/// 把 human 大小格式化
pub fn human_size(bytes: u64) -> String {
    const GB: u64 = 1024 * 1024 * 1024;
    const MB: u64 = 1024 * 1024;
    if bytes >= GB {
        format!("{:.1} GB", bytes as f64 / GB as f64)
    } else if bytes >= MB {
        format!("{:.0} MB", bytes as f64 / MB as f64)
    } else {
        format!("{} KB", bytes / 1024)
    }
}

/// 简单等待进程退出
pub fn wait_exit(vm: &mut RunningVm, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    while Instant::now() < deadline {
        if !vm.is_running() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    false
}

/// 检查磁盘镜像是否可被 QEMU 识别（信息查询，失败不影响启动）
pub fn image_info(engine: &Engine, path: &std::path::Path) -> Result<String> {
    let out = Command::new(engine.qemu_img())
        .arg("info")
        .arg(path)
        .output()
        .context("调用 qemu-img info 失败")?;
    if !out.status.success() {
        return Err(anyhow!(
            "{}",
            String::from_utf8_lossy(&out.stderr).trim().to_string()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).to_string())
}
