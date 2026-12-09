# Trames for Windows

Windows/amd64 宿主，使用 Windows Hypervisor Platform（WHPX）直接执行同架构
Linux amd64 指令。`trames-whpx::Cpu` 已接入原有 Runtime：ELF、Linux ABI、调度、
fork/COW、信号与 VFS 均由共享 Runtime 提供。

已接入原有 Runtime 的完整 Session 路径和原生 Win32 文件、网络、IPC、共享内存与
执行等待。命令行提供 ELF 执行及发行版创建、前台运行、常驻启动、命令执行、停止、
冷配置预览/保存。WinUI 3 启动器提供环境列表、创建、启动/停止、设置、终端和应用入口。
每个环境有独立原生呈现进程，窗口标题直接采用 Wayland 标题，直接 SHM 图标转为 HICON。

真机已通过 Alpine amd64、常驻重启/持久化、并发进程、包管理、foot 和 GTK 3 Demo
原生窗口呈现/关闭。RTX 4070 SUPER 与 Intel UHD 770 的 GPU 计算和窗口验收见
[Windows GPU](docs/validation/win32-gpu-20261207.md)。Windows 锁屏阻挡的 OS 键鼠注入与已通过的协议输入检查分别记录在验收文档。
现已接入 Windows 原生 Vulkan 计算、Wayland GPU 图像和 WinUI 窗口的 Vulkan 合成。
GPU 与 SHM 平面可混合呈现，默认优先独显，并按设备身份匹配跨进程显存。
Debian 原版 systemd 的 PID 1 启动、D-Bus、服务和正常关机已接入，见
[应用兼容修复](docs/validation/windows-app-fixes-20261208.md)。
音频、hostfs 授权和 Android 产品启动仍待接入，
尚未达到 Mac 产品全部功能对等。架构见 [原生桌面](docs/architecture/native-desktop.md)。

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

WinUI 还需要 .NET 8 SDK。构建可直接运行的自包含桌面目录：

```powershell
./scripts/build-gui.ps1 -Release -Install
& "$env:LOCALAPPDATA\Programs\Trames\dev\Trames.WinUI.exe"
```

安装分为两套：

| 通道 | 程序 | 数据 | 入口 |
| --- | --- | --- | --- |
| Stable | `%LOCALAPPDATA%\Programs\Trames\stable` | `%LOCALAPPDATA%\Trames` | Trames Stable / `trames` |
| Dev | `%LOCALAPPDATA%\Programs\Trames\dev` | `%LOCALAPPDATA%\TramesDev` | Trames Dev / `trames-dev` |

普通桌面构建和安装默认 Dev，后续开发、CUDA/GPU/CLI/GUI 验收直接使用已安装 dev
及其数据，不再创建第三套程序或临时 registry。`target/dev` 是构建产物，测试入口是
已安装 dev。Stable 保留已验收的可用版本；只有明确升级时才使用
`-Channel Stable -PromoteStable`。开始菜单和桌面均有独立快捷方式。
安装器把 CLI 入口放入用户 PATH；已有终端需要重新打开。

GPU SDK 构建见 [guest/README.md](guest/README.md)。设置中的 Vulkan 支持自动、启用和
禁用；自动模式使用当前 guest libc 的已打包或已安装 ICD。首版 GPU 窗口每帧有一次
GPU 内部复制，生产路径不回读 GPU 像素。架构见 [Windows GPU](docs/architecture/windows-gpu.md)。

发行版和应用示例：

```powershell
./target/release/trames.exe env create alpine --distro alpine
./target/release/trames.exe env start alpine
./target/release/trames.exe env exec alpine -- /bin/sh -c 'apk update && apk add foot font-dejavu gtk+3.0-demo'
./target/release/trames.exe env exec alpine -- /usr/bin/gtk3-demo
./target/release/trames.exe env stop alpine
```

打开 WinUI 启动器后，可用“打开终端”和“运行应用…”运行已安装应用。数据按安装通道自动选择上表目录。`TRAMES_HOME` 仍可显式指定目录；本项目开发和验收使用 dev 本身，不建立额外隔离目录。`env run` 提供
前台原始字节管道和原生 Unicode 控制台。`env run NAME --pty -- COMMAND` 显式创建
guest PTY，`--no-pty` 保留字节管道，默认自动检测原生控制台。`env exec` 和 `env shell` 支持常驻环境的标准输入与 guest PTY。`env put NAME HOST GUEST [--executable]` 在环境停止时导入新文件，
拒绝覆盖现有文件。

WHP DLL 从系统目录按需加载；help/version 不会初始化 hypervisor。验收脚本保留
stdout、stderr、退出状态、耗时和二进制 SHA-256，每个命令有 30 秒超时。

## 架构

- `crates/trames-whpx`：单进程 partition、独立线程所属 vCPU、原有 Runtime
  HardwareStorage 的 GPA 映射、完整上下文、checkpoint 收敛和原生取消。
- `runtime/crates/trames-x86_64`：共享 monitor、页表和 checkpoint 契约。
- `runtime`：原有 Linux 内核、Memory、共享资源、网络、Wayland 与 Session。
- `crates/trames-windows`：原生产品生命周期、控制台、内存压力、配置与呈现能力传输。
- `apps/Trames.WinUI`：原生环境管理器、每环境呈现进程和 Wayland 场景/输入适配。

原有 guest 页保持 canonical ownership；宿主借用只撤销对应物理页的硬件别名，
同一原生文件的别名共享原有资源门。生产路径不增加协调线程或轮询总线。
上下文支持 FS/GS、x87/SSE，以及宿主与 WHP 共同支持的 AVX/AVX2 和 FSGSBASE；
不广告 AMX/CET。Ring 0 邮箱保存完整 FP/TLS，普通 syscall 不读取 WHP 寄存器或 XSAVE，
没有 syscall 白名单或延迟状态所有权。冷中断才读取原生完整状态；变化的 FP/TLS 由
monitor 恢复。布局与 checkpoint 契约见 [共享 x86 monitor](runtime/docs/architecture/x86-monitor.md)。
标准 vDSO 时钟复用 Runtime 的宿主样本，Windows 电源通知使休眠前样本失效、恢复后重采样。

证据：[原生桌面验收](docs/validation/win32-desktop-20261207.md)、
[完整 Runtime Session](docs/validation/whpx-runtime-session-20261207.md)、
[多核 partition](docs/validation/whpx-shared-partition-20261207.md)、
[最初硬件验收](docs/validation/whpx-amd64-20261206.md)。
[gVisor 与双显卡 Vulkan CTS](docs/validation/win32-gvisor-vulkan-cts-20261207.md)；
[修复、原生驱动对照与部署](docs/validation/win32-compatibility-repairs-20261207.md)
记录固定选择、未通过项、原始 XML/QPA 和 WHPX 对齐修复。
Apple/Linux 构建检查不能代替 WHPX 真机验收。项目按 GPL-3.0-or-later 发布；
原生契约参见 Microsoft [WHP 文档](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/hypervisor-platform)。


WHPX 私有 RAM 以 2 MiB 区域预留并一次登记宿主地址；精确预算路径仍逐 4 KiB
提交、计费和处理字节借用，未使用槽不提交物理页。
最多 63 个已无人持有的私有页可等待下一批相邻 GPA 解除映射；解除成功后才释放宿主
内存并复用 GPA。文件/GPU 导入映射即时释放，避免小页延迟保留整个驱动分配。
共享 Runtime 在原有匿名页分片锁外按 guest 地址释放回收对象，保留 View 与 COW 的
生命周期规则。

统一私有 RW 匿名范围通过 Runtime 准入后，批量建立 4 KiB 影子叶映射。迁移到另一
worker 时，只补充 64 KiB 范围内已驻留且已导出的只读相邻页面；不加载或计费未访问页面。持久的
2 MiB chunk 版本用于日志过期后的增量复查；只读页不收集写入令牌，未变的 PTE 权限不重复写入。
COW、权限修改与宿主逐页字节门保持原有责任。
普通 syscall 的寄存器传输合并为 1 次 Get / 2 次 Set，保留完整 FP/TLS 与 pending-event 校验。停止区间内复用已完成的事件校验；运行或修改事件寄存器时失效。

amd64 vDSO 提供六类标准入口及别名：clock_gettime、clock_getres、gettimeofday、time、
getcpu、getrandom。单调时钟直接读取校准的 guest TSC；getcpu 读取当前 Runtime slot，
小块 getrandom 使用原宿主 CSPRNG 缓存。WHPX 的墙钟/boottime 保留原 syscall 回退。
计数域仅在冷初始化通过公开 RDTSC exit 校准，随后关闭拦截。验收与边界见
[标准 vDSO 记录](docs/validation/windows-vdso-20261208.md)。

需要诊断 WHPX 时，可在**启动尚未运行的 dev 环境之前**设置宿主环境变量
`TRAMES_WHPX_PROFILE` 为已有目录下的绝对 JSONL 文件路径。默认关闭；启用时原有调用线程
每秒追加累计 API / 内存准入 / 映射同步计时及原始 syscall 编号频次，worker 退出时补记，不创建采样线程。
记录包含 PID 和进程内耗时；多 worker 的耗时可重叠，阶段计时包含其内部 API，不能相加
作为墙钟时间。syscall 的 511 桶包含更大或无效编号。测量启动性能时关闭该变量，
环境已运行时设置不会改变其采样状态。

`tests/windows_gvisor.py` 默认使用 4 GiB，以容纳原始超过 2 GiB 的 readv vector。
Windows 的 readv 大缓冲区和 5,000 次 fork/reap 竞态分别保留 600 秒、60 秒等待时限，
写入每次计划。PTY 套件继承 guest PTY 的 fd 3；外部 UDP 套件仅在私有 guest 网络
命名空间创建 bridge eth0（192.0.2.1/24、2001:db8::1/64），不代表宿主网络透传。
`--test-on-gvisor` 使用上游已有兼容模式，单独记录，不替换默认模式结果。

## 命令行终端与配置

常驻环境可以直接在 Windows Terminal 或系统控制台使用；交互输入、Ctrl+C 与尺寸变化
通过原有 Runtime 协议送到 guest PTY。CLI 复用原有控制台适配，不包含新的终端模拟器。
重定向时默认使用独立的二进制 stdin/stdout/stderr；命令结束会取消仍在等待的输入操作。

```powershell
trames env start alpine
trames env shell alpine
trames env exec alpine --pty -- /bin/sh
trames env exec alpine --no-pty --cwd /tmp --env MESSAGE=hello -- /bin/sh -c 'printf "%s\n" "$MESSAGE"'
trames env config fields
trames env config get alpine
trames env config get alpine resources.cpus
trames env config set alpine resources.cpus 4 --preview
trames env config set alpine resources.cpus 4
```

`env exec` 未指定命令时也打开 `/bin/sh -l`。`--user` 选择 guest 用户，`--env` 可重复。
`env config set` 接受 JSON 值或普通字符串；使用 `--revision HASH` 防止覆盖其他编辑者
的修改。预览、验证、原子保存与 WinUI 共用同一实现；修改在下次启动环境时生效。
`trames env --help`、`trames env exec --help` 和 `trames env config --help` 可离线查看。

CLI 收尾与系统控制台验收：[验证记录](docs/validation/win32-cli-completion-20261207.md)。
