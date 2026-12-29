# 智特 VM（ZtVM）v0.3.0

图形化虚拟机管理器：Rust + egui 外壳，内置 QEMU 引擎（只调用，不修改）。不绑定任何开发板或特定镜像，通用虚拟机软件。

## 当前状态：v0.1.1 可用

已完成：

- 虚拟机列表（左侧卡片，搜索，运行状态圆点）
- 三步新建向导：名称/架构/介质 → CPU/内存/硬盘/加速 → 端口转发 + 确认
- 架构：x86_64（默认，WHPX 加速可选）+ arm64（内置 edk2 UEFI 固件）
- 启停：ACPI 关机（QMP `system_powerdown`，12 秒超时强杀）、强制关闭、进程自然退出检测
- 串口控制台：TCP 双向通道，可看输出、发命令、清屏
- 端口转发：user 模式 NAT + hostfwd，运行中一键打开 `http://127.0.0.1:端口`
- 日志：QEMU 原始输出 + 完整启动命令行
- 浅色卡片风界面，注入系统中文字体（等线/黑体/雅黑/宋体依次回落）
- GPLv2 合规：随包附带 `engine\qemu\COPYING` 与 `引擎许可说明.md`

## 编译

本机没有 MSVC 链接器，用 rustup 自带的 gnu 工具链（已配好 `rust-lang/rust` 自带 mingw 组件，不需要额外装 MinGW）：

```powershell
cd D:\ZtVM
cargo build --release          # 默认目标已在 .cargo\config.toml 固定为 x86_64-pc-windows-gnu
```

产物：`D:\ZtVM\target\x86_64-pc-windows-gnu\release\ztvm-gui.exe`

调试版允许回落到系统安装的 QEMU（`C:\Program Files\qemu`），发布版只认程序目录下的 `engine\qemu`。

## 便携版

`D:\ZtVM\build\ZtVM-0.1.1-20261229\`

```
ZtVM.exe            主程序
engine\qemu\        内置 QEMU 引擎（含 GPLv2 COPYING）
使用说明.md
引擎许可说明.md
```

整个目录拷走即可用，双击 `ZtVM.exe` 启动。

## 数据位置

`%APPDATA%\ZtVM`：`vms\<id>.json` 配置、`disks\<id>.qcow2` 系统盘、`logs\<id>.log` 日志。

## 目录

```
crates\ztvm-core    lib.rs / model.rs / engine.rs / qemu.rs / runtime.rs
crates\ztvm-gui     main.rs / app.rs / wizard.rs / theme.rs
engine\qemu         内置 QEMU 11.2（x86_64 + aarch64 + qemu-img + share）
images              放 ISO / 磁盘镜像
downloads           下载缓存（本次装了 MinGW 工具链，未用上可删）
build               便携版与后续安装包
logs                临时测试输出
docs                使用说明、引擎许可说明
```

## 下一步（未做）

- v0.2.0：镜像转换（raw/vmdk → qcow2）、快照、克隆
- v0.3.0：内嵌 VNC 图形（egui 里直接画帧缓冲，不用 noVNC/WebView）
- v1.0.0：Inno Setup 安装包 + 图标 + 打磨

## v0.3.0 更新（界面对标 VirtualBox）

- 左侧图标导航栏：虚拟机器 / 介质 / 网络 / 资源监视 / 关于，五个页面独立切换
- 虚拟机列表：搜索框、架构徽标（x64 / ARM）、运行状态着色、选中高亮
- 明细页重排为分组卡片：系统 / 存储 / 网络 + 右侧实时预览缩略图 + 运行状态（PID、串口、VNC、CPU、内存）
- 标签页：明细 / 快照 / 显示 / 控制台 / 网络 / 日志
- 介质管理器：系统盘、数据盘、ISO/IMG 一览，标出虚拟容量与实际占用，一键打开磁盘/镜像目录
- 网络管理：按虚拟机汇总端口转发，运行中可一键打开
- 资源监视：主机 CPU / 内存环形仪表（每秒刷新）+ 虚拟机总数 + 运行中虚拟机 CPU/内存/时长
- 关于页：版本、功能说明、完整版权信息、内置引擎许可
- 修正：内嵌显示画面透明（VNC 32bpp 不含 alpha 导致整屏看不见），现在正常显示
- 微调：窗口默认 1280×830，卡片统一宽度与阴影，轻提示条
