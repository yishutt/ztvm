//! 智特 VM 内核库：虚拟机配置模型、QEMU 引擎定位、参数生成、进程与串口/QMP 通道。
//!
//! 设计原则：
//! - 只调用 QEMU，不修改 QEMU，随包分发时附 GPLv2 许可文本与源码地址。
//! - 配置为纯 JSON 文本，落在 %APPDATA%\ZtVM\vms\<id>.json，可直接备份。
//! - 引擎必须来自内置目录，运行期不依赖用户另外安装的 QEMU。

pub mod engine;
pub mod model;
pub mod qemu;
pub mod runtime;
pub mod vnc;

pub use engine::{Engine, Snapshot};
pub use model::{now_string, Arch, PortForward, VmConfig};
pub use qemu::LaunchPorts;
pub use runtime::{Console, RunningVm};
pub use vnc::Vnc;
