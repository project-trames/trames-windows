# Windows Stable and Dev · 2026-12-07

两套正式安装与数据目录已在 `a123e@192.168.2.2` 落实。后续直接修改、重建、重启和
验收 dev，不再另建第三套部署或逐次克隆 `TRAMES_HOME`。约定已写入 AGENTS.md。

| 通道 | 程序目录 | 数据目录 | 入口 |
| --- | --- | --- | --- |
| Stable | `%LOCALAPPDATA%\Programs\Trames\stable` | `%LOCALAPPDATA%\Trames` | 桌面/开始菜单 Trames Stable；`trames` |
| Dev | `%LOCALAPPDATA%\Programs\Trames\dev` | `%LOCALAPPDATA%\TramesDev` | 桌面/开始菜单 Trames Dev；`trames-dev` |

Stable 保留已验收的 0.1.0 二进制：CLI 源码 `4d8c876d`、Runtime `79496c84`，
GUI 来源 `81b982eb`。本次没有替换其原有 CLI/GPU/GUI 位流，只复制到正式安装目录。
Stable 的 CLI SHA-256 仍为
`637ed1021e125b0480a4525b2f7e7f19e056eba8f276c0ac0868bd260f13d886`。
Alpine 原 UUID 与配置 revision 保留：
`74422caeceba1928071e46454760e2b94f1c8e30843684dadcb7893258f64f1c`。

Dev 采用当前 main 的 Runtime `94ac007c` 和本轮通道改动，CLI 显示
`trames-windows 0.1.0 (dev)`。已安装 CLI SHA-256：
`bd1eb5175d5779712007fa2bbcc11d42bcb050a26228fdd4bf0e3903ff519cc7`。
完整安装文件哈希在证据 `native/installations.json`。

## 开发与升级

```powershell
./scripts/build-gui.ps1 -Release -Install
trames-dev env list
```

构建默认 Dev，并直接更新已安装 dev；`target/dev` 仅为构建产物目录。
未标记的新构建也默认 dev 数据。正式包使用相邻 `trames-channel` 文件选通道。
GUI 标题及开发版标记、任务栏进程身份和日志目录随通道区分；GUI 拒绝连接不同
通道的后端。Guest 窗口仍直接继承 Wayland 的标题和图标，不附加 Dev 字样。

普通安装不更新 Stable，必须明确指定 `-Channel Stable -PromoteStable` 才能升级。
保护检查已实测：省略 promotion 的安装被拒绝，Stable CLI 哈希保持不变。
安装器会先停止所选通道的环境和进程，再复制文件；两个通道不共用程序目录。
用户 PATH 已加入独立 CLI 入口，并通知桌面刷新环境变量。

现有 CUDA/CTS registry 已从
`target/dxg-research/guest-baseline/registry` **迁移**到 TramesDev，原目录已不存在。
Stable Alpine 另有一份独立数据副本放在同一 dev registry，因此 dev 当前包含
`alpine-native` 与 `cts` 两个 guest。它们不是额外的第三个部署。先前的测试记录和
历史产物保留，后续不再作为运行目标。旧的 clone 型 gVisor/CTS/CLI harness 必须
先改为直接使用 dev 才可再次运行。

## 验收

- Windows：通道单元检查 1 项、CLI preflight 2 项、产品 Clippy all-targets 通过。
- Apple：通道单元检查 1 项、CLI preflight 2 项通过；Linux amd64 产品编译检查通过。
- 直接使用已安装 Stable/Dev 的 CLI 验证各自默认数据目录、独立 store/control socket。
- 在 dev Alpine 上完成常驻启动、Unicode exec、停止/重启与持久化检查；未建新 registry。
- Dev 修改期间，Stable 程序文件与环境 TOML 指纹保持不变；Stable 原有 guest 命令可运行。
- 两个已安装 WinUI 启动器同时在真实桌面 Session 1 打开，分别读取 1 个、2 个环境。
- Dev 创建真实可见 Wayland HWND，标题精确为 `Trames Wayland channel check`，关闭后
  原 CLI exec 退出码为 0。原先从构建目录运行的管理器及测试重复窗口已关闭。
- CUDA 探针已改用已安装 dev 和 TramesDev 内原 CTS guest。适配器发现与原 Win32 对照
  一致；原版库仍为 version 13030、cuInit 801，保留前一阶段明确的未完成状态。
- 一次性桌面验收任务已移除，保留正式 Stable/Dev 管理器。

桌面测试最初遇到计划任务自身 Job 的 breakaway 限制，以及 PowerShell 字符串参数
和空类名封送问题。验收工具已修正，产品的原生 spawn/窗口呈现路径未因此改变。
测试通过真实桌面 Explorer 父进程启动辅助程序，方法参考
[Microsoft 的桌面父进程说明](https://devblogs.microsoft.com/oldnewthing/20190425-00/?p=102443)。

[证据包](windows-channels-20261207/evidence.tgz) 包含安装、迁移、快捷方式、CLI、GUI、
直接 dev CUDA 结果、构建/检查日志与文件哈希清单。没有打包用户磁盘、厂商库或程序二进制。

证据包 SHA-256：
`f24ceb4587f1f428ab40a7522cde61a53749811a2024572039af36ac1ae0ff51`。
