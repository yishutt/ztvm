//! 极简 RFB（VNC）客户端：用于在 egui 里内嵌显示虚拟机画面并转发键鼠。
//!
//! 只实现 QEMU 作为服务端时必须的部分：RFB 3.8 / 无密码 / Raw + CopyRect 编码 /
//! DesktopSize 伪编码 / PointerEvent / KeyEvent。够用、稳定，不做扩展。

use anyhow::{bail, Context, Result};
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const VNC_CONNECTING: u8 = 0;
pub const VNC_CONNECTED: u8 = 1;
pub const VNC_CLOSED: u8 = 2;

/// 服务端画面（RGBA，按客户端请求的像素格式：字节序 R,G,B,X）
pub struct Framebuffer {
    pub w: u32,
    pub h: u32,
    pub data: Vec<u8>,
    /// 每次更新自增，界面据此决定是否重传纹理
    pub seq: u64,
}

impl Framebuffer {
    fn resize(&mut self, w: u32, h: u32) {
        if self.w == w && self.h == h {
            return;
        }
        self.w = w;
        self.h = h;
        self.data = vec![0u8; (w * h * 4) as usize];
        // 初始画面填不透明黑，避免整屏透明看不出边界
        for p in self.data.chunks_mut(4) {
            p[3] = 255;
        }
        self.seq += 1;
    }

    fn blit(&mut self, x: u32, y: u32, w: u32, h: u32, src: &[u8]) {
        if x + w > self.w || y + h > self.h {
            return;
        }
        let stride = self.w as usize * 4;
        let src_stride = w as usize * 4;
        for row in 0..h as usize {
            let dst_off = (y as usize + row) * stride + x as usize * 4;
            let src_off = row * src_stride;
            let dst = &mut self.data[dst_off..dst_off + src_stride];
            dst.copy_from_slice(&src[src_off..src_off + src_stride]);
            // 服务端 32bpp 但不用 alpha 字节（恒为 0），这里补成不透明
            for p in (0..src_stride).step_by(4) {
                dst[p + 3] = 255;
            }
        }
        self.seq += 1;
    }

    fn copy_rect(&mut self, dst_x: u32, dst_y: u32, w: u32, h: u32, src_x: u32, src_y: u32) {
        if src_x + w > self.w || src_y + h > self.h || dst_x + w > self.w || dst_y + h > self.h {
            return;
        }
        let stride = self.w as usize * 4;
        let mut tmp = Vec::with_capacity((w * h * 4) as usize);
        for row in 0..h as usize {
            let off = (src_y as usize + row) * stride + src_x as usize * 4;
            tmp.extend_from_slice(&self.data[off..off + w as usize * 4]);
        }
        for row in 0..h as usize {
            let off = (dst_y as usize + row) * stride + dst_x as usize * 4;
            let s = row * w as usize * 4;
            self.data[off..off + w as usize * 4].copy_from_slice(&tmp[s..s + w as usize * 4]);
        }
        self.seq += 1;
    }

    fn fill(&mut self, x: u32, y: u32, w: u32, h: u32, rgba: [u8; 4]) {
        if x + w > self.w || y + h > self.h {
            return;
        }
        let stride = self.w as usize * 4;
        for row in 0..h as usize {
            let mut off = (y as usize + row) * stride + x as usize * 4;
            for _ in 0..w {
                self.data[off..off + 4].copy_from_slice(&rgba);
                off += 4;
            }
        }
        self.seq += 1;
    }
}

/// 一个 VNC 会话
pub struct Vnc {
    pub fb: Arc<Mutex<Framebuffer>>,
    pub state: Arc<AtomicU8>,
    pub error: Arc<Mutex<Option<String>>>,
    tx: Sender<Vec<u8>>,
    pub port: u16,
}

impl Vnc {
    /// 连接 QEMU 的 VNC 端口（127.0.0.1:port）
    pub fn connect(port: u16) -> Vnc {
        let fb = Arc::new(Mutex::new(Framebuffer {
            w: 0,
            h: 0,
            data: Vec::new(),
            seq: 0,
        }));
        let state = Arc::new(AtomicU8::new(VNC_CONNECTING));
        let error = Arc::new(Mutex::new(None));
        let (tx, rx) = channel::<Vec<u8>>();

        let fb2 = fb.clone();
        let state2 = state.clone();
        let err2 = error.clone();

        std::thread::spawn(move || {
            if let Err(e) = session(port, fb2, state2.clone(), rx) {
                *err2.lock().unwrap() = Some(format!("{e:#}"));
                state2.store(VNC_CLOSED, Ordering::Relaxed);
            }
        });

        Vnc {
            fb,
            state,
            error,
            tx,
            port,
        }
    }

    pub fn connected(&self) -> bool {
        self.state.load(Ordering::Relaxed) == VNC_CONNECTED
    }

    pub fn closed(&self) -> bool {
        self.state.load(Ordering::Relaxed) == VNC_CLOSED
    }

    pub fn error_text(&self) -> Option<String> {
        self.error.lock().ok().and_then(|e| e.clone())
    }

    /// 鼠标位置与按键掩码（bit0 左 / bit1 中 / bit2 右）
    pub fn pointer(&self, x: u16, y: u16, mask: u8) {
        let mut m = vec![5u8, mask];
        m.extend_from_slice(&x.to_be_bytes());
        m.extend_from_slice(&y.to_be_bytes());
        let _ = self.tx.send(m);
    }

    /// 滚轮：向上 4，向下 5
    pub fn wheel(&self, x: u16, y: u16, mask: u8, up: bool) {
        let b = if up { 4u8 } else { 5u8 };
        self.pointer(x, y, mask | b);
        self.pointer(x, y, mask);
    }

    /// X11 keysym 按键
    pub fn key(&self, keysym: u32, down: bool) {
        let mut m = vec![4u8, if down { 1 } else { 0 }, 0, 0];
        m.extend_from_slice(&keysym.to_be_bytes());
        let _ = self.tx.send(m);
    }
}

fn session(
    port: u16,
    fb: Arc<Mutex<Framebuffer>>,
    state: Arc<AtomicU8>,
    rx: std::sync::mpsc::Receiver<Vec<u8>>,
) -> Result<()> {
    let stream = connect_retry(port).context("连接 VNC 端口失败")?;
    stream.set_nodelay(true)?;
    let mut reader = Reader {
        stream: stream.try_clone()?,
    };

    // 版本协商
    let mut ver = [0u8; 12];
    reader.read_exact(&mut ver)?;
    if !ver.starts_with(b"RFB ") {
        bail!("不是 VNC 服务端");
    }
    let mut w = stream;
    w.write_all(b"RFB 003.008\n")?;
    w.flush()?;

    // 安全类型
    let n = reader.u8()?;
    let mut types = vec![0u8; n as usize];
    reader.read_exact(&mut types)?;
    if !types.contains(&1) {
        bail!("服务端要求密码认证（本程序暂不支持 VNC 密码）");
    }
    w.write_all(&[1u8])?;
    w.flush()?;

    // 无认证时服务端仍会回 SecurityResult
    if reader.u32()? != 0 {
        bail!("VNC 认证被拒绝");
    }

    // ClientInit
    w.write_all(&[1u8])?;
    w.flush()?;

    // ServerInit
    let sw = reader.u16()? as u32;
    let sh = reader.u16()? as u32;
    let _pf = reader.take(16)?;
    let name_len = reader.u32()? as usize;
    let _name = reader.take(name_len)?;

    // SetPixelFormat：32bpp，R 在最低字节 → 内存里正好是 RGBA
    let mut spf = vec![0u8, 0, 0, 0];
    spf.extend_from_slice(&32u8.to_be_bytes());
    spf.push(24); // depth
    spf.push(0); // big endian
    spf.push(1); // true colour
    spf.extend_from_slice(&255u16.to_be_bytes()); // red max
    spf.extend_from_slice(&255u16.to_be_bytes()); // green max
    spf.extend_from_slice(&255u16.to_be_bytes()); // blue max
    spf.push(0); // red shift
    spf.push(8); // green shift
    spf.push(16); // blue shift
    spf.extend_from_slice(&[0, 0, 0]);
    w.write_all(&spf)?;

    // SetEncodings: Raw(0), CopyRect(1), DesktopSize(-223)
    let encodings: [i32; 3] = [0, 1, -223];
    let mut se = vec![2u8, 0];
    se.extend_from_slice(&(encodings.len() as u16).to_be_bytes());
    for e in encodings {
        se.extend_from_slice(&e.to_be_bytes());
    }
    w.write_all(&se)?;
    w.flush()?;

    {
        let mut g = fb.lock().unwrap();
        g.w = sw;
        g.h = sh;
        g.data = vec![0u8; (sw * sh * 4) as usize];
        g.seq += 1;
    }
    state.store(VNC_CONNECTED, Ordering::Relaxed);

    // 写线程
    std::thread::spawn(move || {
        let mut sock = w;
        while let Ok(bytes) = rx.recv() {
            if sock.write_all(&bytes).is_err() {
                break;
            }
            let _ = sock.flush();
        }
    });

    // 首次全量请求
    request_update(&mut reader.stream, false, sw, sh)?;

    loop {
        let msg = reader.u8()?;
        match msg {
            0 => {
                reader.u8()?; // padding
                let nrect = reader.u16()?;
                for _ in 0..nrect {
                    let x = reader.u16()? as u32;
                    let y = reader.u16()? as u32;
                    let rw = reader.u16()? as u32;
                    let rh = reader.u16()? as u32;
                    let enc = reader.i32()?;
                    match enc {
                        0 => {
                            let len = (rw * rh * 4) as usize;
                            let data = reader.take(len)?;
                            fb.lock().unwrap().blit(x, y, rw, rh, &data);
                        }
                        1 => {
                            let sx = reader.u16()? as u32;
                            let sy = reader.u16()? as u32;
                            fb.lock().unwrap().copy_rect(x, y, rw, rh, sx, sy);
                        }
                        -223 => {
                            // DesktopSize：分辨率变化
                            let (cw, ch) = {
                                let g = fb.lock().unwrap();
                                (g.w, g.h)
                            };
                            let _ = (cw, ch);
                            fb.lock().unwrap().resize(rw, rh);
                            let (nw, nh) = {
                                let g = fb.lock().unwrap();
                                (g.w, g.h)
                            };
                            request_update(&mut reader.stream, false, nw, nh)?;
                            continue;
                        }
                        other => {
                            bail!("不支持的 VNC 编码 {other}");
                        }
                    }
                }
                let (w2, h2) = {
                    let g = fb.lock().unwrap();
                    (g.w, g.h)
                };
                request_update(&mut reader.stream, true, w2, h2)?;
            }
            1 => {
                reader.u8()?;
                let first = reader.u16()?;
                let n2 = reader.u16()?;
                let _ = (first, n2);
                reader.take(6 * n2 as usize)?;
            }
            2 => {}
            3 => {
                reader.take(3)?;
                let len = reader.u32()? as usize;
                reader.take(len)?;
            }
            other => bail!("未知的 VNC 消息类型 {other}"),
        }
    }
}

fn request_update(s: &mut TcpStream, incremental: bool, w: u32, h: u32) -> Result<()> {
    let mut m = vec![3u8, if incremental { 1 } else { 0 }];
    m.extend_from_slice(&0u16.to_be_bytes());
    m.extend_from_slice(&0u16.to_be_bytes());
    m.extend_from_slice(&(w as u16).to_be_bytes());
    m.extend_from_slice(&(h as u16).to_be_bytes());
    s.write_all(&m)?;
    s.flush()?;
    Ok(())
}

fn connect_retry(port: u16) -> Option<TcpStream> {
    let deadline = Instant::now() + Duration::from_secs(90);
    while Instant::now() < deadline {
        if let Ok(s) = TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            Duration::from_millis(300),
        ) {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    None
}

struct Reader {
    stream: TcpStream,
}

impl Reader {
    fn read_exact(&mut self, buf: &mut [u8]) -> Result<()> {
        self.stream.read_exact(buf).context("VNC 连接中断")?;
        Ok(())
    }

    fn u8(&mut self) -> Result<u8> {
        let mut b = [0u8; 1];
        self.read_exact(&mut b)?;
        Ok(b[0])
    }

    fn u16(&mut self) -> Result<u16> {
        let mut b = [0u8; 2];
        self.read_exact(&mut b)?;
        Ok(u16::from_be_bytes(b))
    }

    fn u32(&mut self) -> Result<u32> {
        let mut b = [0u8; 4];
        self.read_exact(&mut b)?;
        Ok(u32::from_be_bytes(b))
    }

    fn i32(&mut self) -> Result<i32> {
        let mut b = [0u8; 4];
        self.read_exact(&mut b)?;
        Ok(i32::from_be_bytes(b))
    }

    fn take(&mut self, n: usize) -> Result<Vec<u8>> {
        let mut v = vec![0u8; n];
        self.read_exact(&mut v)?;
        Ok(v)
    }
}

/// 常用键位 → X11 keysym
pub fn keysym_for_char(c: char) -> u32 {
    c as u32
}

pub fn keysym_named(name: &str) -> u32 {
    match name {
        "Return" => 0xff0d,
        "BackSpace" => 0xff08,
        "Tab" => 0xff09,
        "Escape" => 0xff1b,
        "Delete" => 0xffff,
        "Insert" => 0xff63,
        "Home" => 0xff50,
        "End" => 0xff57,
        "PageUp" => 0xff55,
        "PageDown" => 0xff56,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "Space" => 0x0020,
        "Shift" => 0xffe1,
        "Control" => 0xffe3,
        "Alt" => 0xffe9,
        "F1" => 0xffbe,
        "F2" => 0xffbf,
        "F3" => 0xffc0,
        "F4" => 0xffc1,
        "F5" => 0xffc2,
        "F6" => 0xffc3,
        "F7" => 0xffc4,
        "F8" => 0xffc5,
        "F9" => 0xffc6,
        "F10" => 0xffc7,
        "F11" => 0xffc8,
        "F12" => 0xffc9,
        _ => 0,
    }
}

/// 给界面用的空帧保险：未连接时也不崩
pub fn blank_frame(w: u32, h: u32) -> Vec<u8> {
    vec![0x20u8; (w * h * 4) as usize]
}

pub fn fill_color(fb: &mut Framebuffer, rgba: [u8; 4]) {
    let (w, h) = (fb.w, fb.h);
    if w > 0 && h > 0 {
        fb.fill(0, 0, w, h, rgba);
    }
}
