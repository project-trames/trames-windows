# Trames for Windows

Windows/amd64 宿主，使用 Windows Hypervisor Platform（WHPX）直接执行同架构
Linux amd64 指令。`trames-whpx::Cpu` 已接入原有 Runtime：ELF、Linux ABI、调度、
fork/COW、信号与 VFS 均由共享 Runtime 提供。

真机已通过完整 ELF Session 的单核/四核验收及 16 项 WHPX 测试。
命令行已开放 `doctor`、`smoke` 与 `run <amd64-elf> [args...]`，支持原始字节
管道和原生 Unicode 控制台，交互输入沿用 Runtime 的 Linux PTY。发行版生命周期
和 WinUI 3 启动器仍在接入，尚未完成普通 Linux 应用与原生窗口的产品验收。

## 构建与验证

需要 Windows x86_64、固件虚拟化与 **Windows Hypervisor Platform**，以及
Visual Studio C++ x64 工具、Windows SDK、Rust、LLVM clang、Python 3 和原生 Perl
（例如 Strawberry Perl，须含核心模块）。启用系统功能后需要重启。

脚本可发现 PATH、LLVM、Visual Studio 或 Android NDK 中的 clang；也可设置
`TRAMES_X86_CLANG`。Python 可用 `TRAMES_PYTHON` 指定。原生构建环境只作用于
当前 PowerShell 进程，保留 Clang 自带的 intrinsic 头文件。

```powershell
git clone --recurse-submodules https://github.com/project-trames/trames-windows.git
cd trames-windows
rustup toolchain install nightly-2026-10-16 --profile minimal --component rustfmt --component clippy
./scripts/build.ps1 -Release
./target/release/trames.exe doctor
./target/release/trames.exe smoke
./scripts/validate-whpx.ps1 -Release
./scripts/build.ps1 -Test
./scripts/build.ps1 -Check
./scripts/validate-cli.ps1
```

WHP DLL 从系统目录按需加载；help/version 不会初始化 hypervisor。验收脚本保留
stdout、stderr、退出状态、耗时和二进制 SHA-256，每个命令有 30 秒超时。

## 架构

- `crates/trames-whpx`：单进程 partition、独立线程所属 vCPU、原有 Runtime
  HardwareStorage 的 GPA 映射、完整上下文、checkpoint 收敛和原生取消。
- `runtime/crates/trames-x86_64`：共享 monitor、页表和 checkpoint 契约。
- `runtime`：原有 Linux 内核、Memory、共享资源、网络、Wayland 与 Session。
- `crates/trames-windows`：命令行；发行版生命周期和 GUI 正在接入。

原有 guest 页保持 canonical ownership；宿主借用只撤销对应物理页的硬件别名，
同一原生文件的别名共享原有资源门。生产路径不增加协调线程或轮询总线。
基础上下文支持 FS/GS、x87 与 SSE2；当前不广告 AVX/XSAVE/AMX/CET。

证据：[完整 Runtime Session](docs/validation/whpx-runtime-session-20261207.md)、
[多核 partition](docs/validation/whpx-shared-partition-20261207.md)、
[最初硬件验收](docs/validation/whpx-amd64-20261206.md)。
Apple/Linux 构建检查不能代替 WHPX 真机验收。项目按 GPL-3.0-or-later 发布；
原生契约参见 Microsoft [WHP 文档](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/hypervisor-platform)。
