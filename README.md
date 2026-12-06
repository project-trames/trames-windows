# Trames for Windows

Windows/amd64 命令行硬件执行底座，使用 Windows Hypervisor Platform（WHPX）。
guest amd64 指令直接在 amd64 CPU 上执行；共享 `trames-runtime` 的 long-mode
monitor、四级页表和 `X86_64UserState`，不引入新的解释器。

当前命令是 `doctor` 和 `smoke`。`smoke` 在真实 CPL3 执行 amd64 测试代码，
经共享 monitor 返回 Windows 宿主，验证 syscall、完整基础上下文、页权限和异常。
Hello 的 `write/exit` 由明确限定的验收代码处理。此阶段尚未接入完整的 Linux
syscall/session、ELF 启动、发行版管理、网络、终端或图形界面，不能运行普通 Linux 应用。

## 构建

需要 Windows x86_64、启用固件虚拟化与 **Windows Hypervisor Platform**，以及
MSVC/Windows SDK、Rust 和 LLVM clang。启用系统功能后需要重启。
脚本可发现 PATH、LLVM、Visual Studio 或 Android NDK 中的 clang；也可显式设置
`TRAMES_X86_CLANG`。WHP DLL 从系统目录按需加载，`--help` / `--version`
不会初始化 hypervisor。

```powershell
git clone --recurse-submodules https://github.com/project-trames/trames-windows.git
cd trames-windows
rustup toolchain install nightly-2026-10-16 --profile minimal --component rustfmt --component clippy
./scripts/build.ps1 -Release
./target/release/trames.exe doctor
./target/release/trames.exe smoke
./scripts/validate-whpx.ps1 -Release
```

验证脚本分别保留 stdout、stderr、退出状态、耗时和可执行文件 SHA-256，
每个进程有 30 秒超时，任何硬件失败都会失败退出。机器证据见
[首轮真机验收](docs/validation/whpx-amd64-20261206.md)。

## 边界与后续工作

- `crates/trames-whpx`：Windows API、partition/vCPU 生命周期、GPA 映射、
  停机寄存器转换、出口校验及直接取消运行。`Machine` 保留创建线程归属。
- `runtime/crates/trames-x86_64`：原有 monitor、页表和 checkpoint 规则。
  Windows 的 OUT 出口须显式推进 RIP；不能套用 KVM 的 pending-I/O 完成方式。
- `crates/trames-windows`：命令行与有限的硬件验收。验收时的取消辅助线程只属于
  测试，后端没有新增协调线程、资源服务线程或轮询总线。

当前 RAM 是有限的 bring-up arena；后续正式 session 接入必须绑定 Runtime 原有
`Memory` / `HardwareStorage`，保持原有共享、COW、权限和资源生命周期。
还需移植 Runtime 宿主层的 Unix 文件/映射、时钟、socket/readiness 与终端接口，
然后复用其 amd64 Linux ABI、ELF、调度、信号和发行版功能。不要在 Windows 产品内
复制一套 Linux 内核或 ELF ABI。

每个命令使用一个 partition。任意取消出口不是完整用户 checkpoint：本阶段允许
继续运行原 vCPU，拒绝在不完整 monitor 快照上替换任务。后续生产调度接入须完成
Runtime checkpoint 分类、部分保存收敛和硬件事件协调，再承诺时间片切换。
当前没有广告 AVX/XSAVE/AMX/CET 状态支持。

## 检查

```powershell
./scripts/build.ps1 -Check
rustup run nightly-2026-10-16 cargo test --workspace --locked
```

Apple/Linux 可检查非 Windows 构建与命令行解析，不能用它们代替 WHPX 真机验收。
项目按 GPL-3.0-or-later 发布。API 契约以 Microsoft 的
[WHP 文档](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/hypervisor-platform)
和 `windows-sys` 生成的 SDK 类型为准。
