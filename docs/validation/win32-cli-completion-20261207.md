# Windows CLI completion · 2026-12-07

公开配置与常驻环境交互入口已接通，最终 Release 已安装到真机 `target/desktop/trames.exe`。
Windows 代码为 [`4d8c876`](https://github.com/project-trames/trames-windows/commit/4d8c876d07d720c661cc71fb084bad4411bc5b6e)，
Runtime pin 为 [`79496c84`](https://github.com/project-trames/trames-runtime/commit/79496c843bc279fd50df5a52170110bc2288e5ed)。
iPad 主仓也已同步 Runtime pin（`9a74cfb5`）。

## 公开接口

```powershell
trames env start alpine
trames env shell alpine
trames env exec alpine --pty -- /bin/sh
trames env exec alpine --no-pty --cwd /tmp --env KEY=value -- /bin/sh
trames env config fields
trames env config get alpine
trames env config get alpine resources.cpus
trames env config set alpine resources.cpus 4 --preview
trames env config set alpine resources.cpus 4 --revision HASH
```

`exec` 未给命令时使用 `/bin/sh -l`，支持 `--user`、`--cwd`、可重复 `--env`。
真实控制台默认选择原有 guest PTY，重定向默认使用独立二进制管道；可显式覆盖。
`--` 之后的 argv 保持字面值。ENOENT/ENOTDIR 返回 127，其他启动错误返回 126，
普通退出和信号保留 shell 退出码规则。

配置修改与 WinUI 复用同一字段描述、manifest 校验、revision 检查和原子保存。
预览不写入；运行期间保存的冷配置在下次启动时生效。
子命令帮助和语法检查在打开 registry、加载 WHPX 或启动环境之前完成。
原有 `_manager` 接口继续供 WinUI 使用。

## 终端与关闭流程

本轮没有实现新的终端模拟器。CLI 使用已有 Windows 控制台字节/Unicode/按键适配，
画面和 VT 处理由 Windows Terminal 或系统控制台负责；Linux PTY、前台进程信号、
行规程和窗口尺寸仍由原 Runtime 提供。WinUI 的终端入口继续运行 guest foot。

`TRMEXEC1` 消息格式未变。CLI 用已有 HostWait 等待 socket 和控制台资源就绪，
保留有限队列、背压、取消与模式恢复；宿主阻塞 I/O 使用 Windows 原生 threadpool，
未增加 Rust 协调/服务线程或正常路径轮询。

真机暴露了既有服务端退出边界：命令不消费 stdin 就退出时，直接关闭仍有未读数据的
AF_UNIX socket 会使客户端收到 Winsock 10054，覆盖最终 wait status。现在服务端先
发完最终响应并半关闭输出，释放已结束任务资源，再排空迟到 stdin 直到客户端断开。
已完成进程不再参与完成就绪订阅。新增真实 socket 回归覆盖状态 37、输出 EOF、迟到
stdin 和客户端断开后的 peer 回收；原 32-peer 额度与任务语义保留。

## 验证

最终 CLI SHA-256：
`637ed1021e125b0480a4525b2f7e7f19e056eba8f276c0ac0868bd260f13d886`。
测试使用独立 registry、4 CPU / 1 GiB、禁用宿主互操作的 Linux amd64 rootfs，经真机
WHPX 执行。现有用户环境不参与测试。

- 公共配置：读取、字段类型、预览、保存、过期 revision、不可变身份字段与无效值拒绝。
- 1 MiB 全字节 stdin（含 NUL、0x03）、EOF、独立 Unicode stdout/stderr、退出 37。
- stdin 保持打开时命令退出；1 MiB 输入未消费就提前退出；最终状态均保留。
- 字面 argv/环境变量、guest cwd、ENOENT 127、显式 PTY、shell 输入和退出 23。
- 三个并发 exec、运行时冷配置保存、stop/sync/restart 持久化。
- 独立的 Windows 系统控制台验证五个断言：初始 guest PTY 尺寸、Unicode 按键、
  viewport resize/SIGWINCH、Ctrl+C 到 guest 前台任务，以及退出后的控制台模式恢复。
  通过原生控制台输入记录注入，不需要桌面前台焦点；不替代先前尚待解锁的 GUI OS 输入验收。
- 原有 `tests/manager.py` 与 `tests/resident.py` 在私有环境回归通过。

脚本记录 20 个检查标记，含五项控制台断言及其汇总标记，不能扩大解释为 20 个独立
上游测试。最终结果与初始 Winsock 10054 失败、中间编译/验证尝试均分别保留。

Apple 与 Windows 的 Host 协议各 9 项全通过。Windows CLI 单元测试为 8 Pass / 1 helper
Ignore，集成检查 2 Pass；原有 helper 由拥有独立控制台的父测试执行。Apple 的参数与
帮助检查为 4 Pass。Linux amd64 Host 与产品 stub 编译、Apple 产品 stub 编译、受影响
Host/platform/CLI Clippy，以及项目边界检查通过。共享 CPU/GPU 实现未改，不重复运行
完整 gVisor 或 1,601 项 CTS 选择。

## 部署与证据

旧 CLI 保存在 `target/compat-binaries/cli-finish-20261207/trames.exe`。
安装后另行验证 shell stdin / exit 37；两块 GPU 各自原始 CTS info 组均为
22 Pass / 1 NotSupported。原生 GPU DLL、WinUI DLL、glibc/musl ICD 哈希均未变。
`alpine-native` 保持停止，配置 revision 为
`74422caeceba1928071e46454760e2b94f1c8e30843684dadcb7893258f64f1c`。

[JSON](win32-cli-completion-20261207.json) 保存最终检查、构建身份和部署记录。
[证据归档](win32-cli-completion-20261207/evidence.tgz) 共 69,787 字节、73 个带哈希文件，
SHA-256：`dd78f8a400e633494ff792b034511acd7cda9a3d55a42e458b00b6e1d1d48034`。
使用 [审计脚本](win32-cli-completion-20261207/audit-evidence.py) 可离线核对源码、产物身份、
最终结果、原始 GPU QPA 与用户环境保持情况：

```sh
python audit-evidence.py --archive evidence.tgz --output audit.json
```

音频、宿主目录授权挂载、bridge 管理、systemd/Android 产品启动仍为后续功能。
高级终端鼠标/application-cursor 模式未新增；本轮完成的是公开配置和既有终端协议的 CLI 接入。
