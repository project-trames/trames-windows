# Windows 应用支持修复 · 2026-12-08

在 `192.168.2.2` Windows 11 / amd64 真机的现有 dev 安装和数据上验收。
未增加第三套安装、registry 或 guest 克隆；Stable 未升级。
Runtime：`505bb385ce0d2bdd61b3251922dc3c00b34a1380`。

## 已修复

- 共享 VFS 的调度 lookahead 原先提前穿过尚未解析的 indexed component，
  把 `/run/nscd/socket` 等不存在的路径错误返回为 EIO。现在由真实路径查找
  返回 ENOENT / ENOTDIR，未做全局错误码转换。musl getgrouplist 与原版 D-Bus
  的正常 fallback 已恢复。
- Windows 接入共享 systemd 容器准备、PID 1 认证通知、终端 launcher 与关机
  信号。`env config set NAME boot.mode systemd` 可选择启动模式；镜像必须先安装
  systemd。READY=1 之前不报告启动成功。
- Windows 通过原生系统时间事件订阅给原有 executor 提供可等待对象，补齐
  timerfd ABSTIME | CANCEL_ON_SET。未新增协调线程、消息窗口或定时轮询。
- 原客户端只等待 30 秒关机，可能在真实服务或存储仍正常收尾时误报失败。
  现在保留已认证的原进程句柄等待最多 120 秒，并单独报告 Win32 等待错误。
- 原生 Vulkan 呈现等待源图像读取 fence 并提交 swapchain 后，直接确认 Wayland
  帧，不再依赖透明 XAML 输入层的 Rendering 事件。软件 XAML 呈现保留原事件确认。
- WinUI 可选诊断 PNG 使用原生文件流与替换，修复 StorageFile.MoveAsync 的
  UnauthorizedAccessException。Vulkan 子窗口的画面使用 GPU 读回验收，不能把
  XAML RenderTargetBitmap 的黑色 underlay 占位当成窗口画面。

## systemd 与 D-Bus

在原有 `cts` Debian 13 dev guest 内安装原版 systemd 257.13 与 D-Bus 1.16.2。
未替换 systemd ELF，也未额外 mask unit；复用共享容器策略，包括只读 sysfs、
撤销 CAP_SYS_MODULE 和容器内跳过 logind。

| 实测 | 结果 |
| --- | --- |
| PID 1 | 原版 systemd |
| 初次 multi-user.target | 7.360 秒，running，0 个 failed unit |
| 原版 system bus | busctl 列出 D-Bus 与 systemd 服务 |
| systemd-run transient service | 成功，463 ms，真实进入 /system.slice/trames-acceptance.service |
| 正常停止 / 重启 / 再次停止 | 2.726 s / 6.279 s / 2.853 s，均返回 0 |
| 长 ExecStop 回归 | 原版 unit 的 `/bin/sleep 35` 正常完成；host stop 37.715 s 返回 0 |
| 管理器默认服务停止时限 | 实测 DefaultTimeoutStopUSec=1min 30s |

Alpine 的原版 dbus-run-session + ListNames 通过；getgrouplist 返回 12 个组，
/run/nscd/socket 与 /var/run/nscd/socket 均为 ENOENT。小型真实 amd64 程序的
pipe poll、带阻塞线程的 fork/exec 管道读出与 EOF 通过。

## Firefox 与窗口

使用 Alpine 原版 Firefox 142.0-r0 与 gtk+3.0-demo 3.24.50-r0。
未关闭 Firefox 内容沙箱，也未改 Firefox ELF 或图形偏好。

先前脚本指定了不存在的 profile，实际进入 Profile Missing 对话框；已修正为
先创建目录。原生窗口枚举也改用实际应用标题，并绑定 presenter 生命周期和
Vulkan 子窗口，排除测试脚本过期或错误标题匹配导致的假失败。

Firefox 默认 headless 在 4 vCPU 下 67.30 秒退出 0，真实生成 960×640 PNG。
页面 JavaScript 显示 sum=5050；Canvas 精确包含 112,000 个绿色像素与 107,779 个
蓝色像素。PNG SHA-256：
`299836a4c4faa04d2a2f9f555ac31eb9fab6007bf067009c2da4454dffb49f58`。

原版 GTK Demo 的 Application Class 标题、画面和关闭已通过。实际 GPU 合成输出
来自 RTX 4070 SUPER，guest 为 SHM 平面；这不代表 guest 应用自身使用硬件渲染。
Firefox 原生白页的根因已修复：Windows 原先每次调用 `Server::presented` 都传
时间戳 0。新图像不断重置共享帧时钟的基准时间，Firefox 的 vsync 无法推进。
现在使用每个 control server 的单调 epoch，按 Wayland 规则自然进行 32 位回绕。
独立真实客户端交替提交两个 SHM buffer，8 次回调为 2133、2170、2210、2247、2285、
2328、2365、2406 ms，验证了跨新图像呈现的时间推进。

修复后的原生 Firefox 已加载受控页面，窗口标题直接继承
`Trames Firefox JS 5050 — Mozilla Firefox`，窗口关闭通过。实际 Vulkan 合成输出为
2024×1384，确认到 445,842 个绿色像素与 425,638 个蓝色像素；页面显示 JavaScript
sum=5050 与完整 Canvas 棋盘。不是用浏览器外壳或黑色 XAML underlay 判定通过。
最初成功组在 133.14 秒内完成加载、像素采集与关闭检查。最终独立收尾组在
259.91 秒内完成页面加载、采集、原生窗口关闭与 CLI 自然退出，返回 0，stderr 为空。
这些时间包含整个验收流程，不当作纯页面加载基准。

真实 vkcube 的 60 个 guest 帧在 3.84 秒内正常返回 0；最终采集的 host 第 59 帧
包含 1 个 GPU 平面，设备为 NVIDIA GeForce RTX 4070 SUPER。

已有 guest HTTPS curl 验收复用：example.com 返回 577 字节。浏览器网页验证使用
受控离线 HTML，不将其扩展为任意联网网站、视频或 OS 键鼠输入验收。

## 最终 dev 安装

使用正常 `scripts/build-gui.ps1 -Release -Install` 构建并安装到既有 dev。
安装记录为 product `67486d5b95e95de93bbaa327008ceaecb37cc074`、Runtime
`505bb385ce0d2bdd61b3251922dc3c00b34a1380`，channel=dev，dirty=false。
后续只有验收记录更新，不为文档提交重复重建已验收源码。

正式安装后的真实 Wayland fixture 再次通过，8 次回调时间为 2201、2236、2273、
2311、2347、2384、2421、2457 ms，返回 0。Stable 的 CLI、WinUI exe/DLL、GPU DLL
与 build record 哈希均与修复前相同。测试 presenter 和一次性计划任务已清理，
现有两个 dev guest 均已正常停止；其镜像、已装软件与本轮配置保留。

[安装组件哈希](windows-app-fixes-20261208/installed-components.json)、
[最终冒烟结果](windows-app-fixes-20261208/installed-smoke.json)、
[验证脚本](windows-app-fixes-20261208/installed-smoke.py) 与
[构建安装日志](windows-app-fixes-20261208/installed-build.log) 可复核。

## 回归与限制

Windows namespace 146 项通过，最终四路径回归另 1 项通过；timer_io 8 项及原生
时钟订阅 1 项通过。Apple namespace 144 项通过，其余 2 项在修正 fixture 和放开
网络权限后定向通过；path position 2 项、distro systemd 4 项通过。Apple 与
x86_64 Linux musl 的 trames-host 检查通过。WinUI Release 构建 0 warning / 0 error。
源码未变的 CPU、gVisor 和 Vulkan CTS 结果复用。

本轮最终验收固定为 4 vCPU。原 all 配置的候选运行超出过早期观测预算，
但修复版本和缓存状态也不同，未完成全核心性能复测，不据此归因或计算加速比。
先前的 32 核说法是把实现上限误当实测；真机实际报告 20 个逻辑核，已更正。
Firefox 仍报告 glxtest 探测超时与无 PCI GPU；guest Firefox 当前使用软件渲染，
宿主窗口由 RTX 的 Vulkan 合成。启动仍较慢，未宣称浏览器硬件加速验收完成。
主机系统时间未被修改，因此未实测真实时钟跳变通知的交付延迟。

![Firefox 原生页面](windows-app-fixes-20261208/firefox-native.png)

[结构化结果](windows-app-fixes-20261208/summary.json) 与
[原始证据和脚本](windows-app-fixes-20261208/evidence.zip)。
