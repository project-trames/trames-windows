# Windows Firefox 启动与后台任务修复 · 2026-12-08

既有 Windows dev / alpine-native，Alpine Firefox 142.0-r0，4 vCPU；Stable 不更新。
图形链路和配对 Mesa 沿用 [硬件渲染验收](windows-firefox-hardware-20261208.md)。
Runtime：`599c5467ee46d5a96022a550d6ab06ea1706917c`。

## 结果

| 项目 | 修复前 | 本次实际结果 |
| --- | --- | --- |
| Marionette NewSession | 后台 idle-startup 等待 150 s 超时 | 会话请求 40.512 s 完成；socket 连接另耗 16.56 s |
| about:support#graphics | 300 s 内仍空白 | readyState=complete，读取完整 27,919 字符 |
| 合成与驱动 | 未取得内部状态 | DOM Compositing=WebRender；WebGL 1/2 均为 Mesa Zink / RTX 4070 SUPER |
| nsIGfxInfo | 未取得 | compositor=webrender；hwCompositing、webrender、openglCompositing=available |
| 普通 Firefox WebGL2 | 绘制/采集/关闭总计 160.48 s | 连续三次 72.45 / 74.21 / 68.25 s，均自然退出 0 |
| 普通页面就绪 | 原先未单列 | 上述三次 51.657 / 53.652 / 49.408 s（包含采集前 2 s 等待） |

自动化浏览器的 firstPaint 相对 process 时间约 33.896 s；完整 DOM 采集、关闭与
guest 停止总计 74.05 s。这些时钟起点不同，不把会话请求时间或整个测试时间当作
单独的应用启动时间。旧版本正常标题曾约 90–100 s 才出现，新版约 50 s；启动仍需优化。

内容沙箱等级仍为 6。六项检查的图形强制偏好均 user=false、value=false：
gfx.webrender.all / software / force-disabled、layers.acceleration.force-enabled、
webgl.force-enabled / disabled。没有修改 Firefox ELF 或伪造启动完成通知。
`wrCompositor` 的 FEATURE_FAILURE_WEBRENDER_COMPOSITOR_DISABLED 是另一个原生
compositor 模式的状态；实际 WebRender 由上面的 DOM 和 nsIGfxInfo 单独验证。

![实际 GPU 上的 about:support](windows-firefox-startup-20261208/about-support.png)

## 定位与实现

原生启动栈在窗口出现前后多次命中 WHvMapGpaRange / Storage::new，另有 Runtime
View 克隆开销。这是采样证据，没有把少量栈误作完整耗时占比。

amd64 MemoryLimits::host_managed 原来以较低的 ABI 地址上限标记预算，而共享 Memory
按自身存储计数上限判断 native_allowed，导致本应启用的匿名范围路径被关闭。
现使用共享内存计数标记；CPU / ABI 地址边界和显式有界预算保持独立。
Apple AArch64 的标记值不变，新增两个 ABI 的策略回归。

WHPX 接入 Runtime 既有 HardwareRange，在一次 API 调用中登记 2 MiB demand-zero
匿名范围；准入发生在首次逐页检查物化匿名页之前。stage-one 仍为 4 KiB 权限、
COW 与原来的写入发布路径。宿主借用只撤销实际页面，重叠的整段/逐页借用分别
保留门禁和等待者；working-set 查询提供真实逐页驻留信息。受限预算、cgroup、
userfault、非统一范围等继续由 Runtime 拒绝范围准入。

宿主管理模式的文件/代码私有页也使用 2 MiB 登记区中的独立 4 KiB 槽，减少首次
映射调用。重用槽仍先撤销、decommit，再提交零页并登记；不暴露旧私有字节。
Storage 原来的逐页门禁、COW 迁移和 64 页退休批处理保留。有界预算继续使用
原来的分配器。未增加协调线程或全局执行锁。

微软 [Map](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/whvmapgparange)
与 [Unmap](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/whvunmapgparange)
契约及本机重叠撤销回归作为原生接口依据。

## 回归与证据

- Windows WHPX：26 项通过；含真实 CPU 范围准入、独立页面借用、原值 COW、
  局部权限撤销、运行中借用、文件/驱动别名、取消、完整 Runtime ELF，以及
  私有槽登记复用、逐页门禁和旧值归零回归。
- Apple AArch64 与 Apple 宿主 amd64 ABI：内存策略各 3 项通过。
- Linux amd64 musl：受影响 Session / 共享内存依赖构建检查通过。
- Apple 受影响 Session Clippy 通过；既有依赖告警保留。
- Windows Release / WinUI 构建通过；WinUI 0 警告、0 错误。
- CPU/gVisor、Vulkan CTS 与未改动图形实现沿用已通过结果，没有因记录或等待调整重复跑全套。

普通 Firefox 不传 Marionette 参数：真实 shader、12 次动画回调、像素
`[255,127,0,255]`、GL error=0、contextLost=false；RTX GPU planes=1。
测试复用同一个任务 profile，清理其自动化偏好和恢复标签页；不碰用户默认 profile。
未新增安装、registry 或 guest 克隆。桌面锁定环境下通过任务 presenter 验证窗口和
正常 WM_CLOSE；本批不声称人工键鼠操作验收。

匿名范围中间版本 NewSession 为 94.479 s，完整采集/关闭为 156.641 s。
首次采集在建立会话后因脚本误用 Firefox 142 不提供的 Services.idle 失败；
另一次首次 WHPX 回归发现先检查再准入实际绕过范围，调整顺序后才通过。
一次测试命令从产品 workspace 请求外部 Runtime 包 feature 被 Cargo 拒绝，是
脚本配置错误；没有把它计作 Windows 策略测试通过。以上失败日志均保留。

一次最终普通 WebGL 测试在绘制通过后，WM_CLOSE 后 CLI 等待超过 120 s，已如实
保留为失败。相同二进制带提前采栈的诊断脚本连续三次均约 19–21 s 内正常退出，
未触发 30 s 采样阈值；当时缺少卡住栈，尚不能判定根因或宣称修复了偶发退出等待。
源码检查未发现足以归因的关闭消息丢失；未据此猜测修改 WinUI / poller。

Mesa 的 VK_EXT_custom_border_color 缺失、PCI/VA-API 探测告警仍存在；没有新增
扩展声明或视频解码支持。本批解决启动后台任务与空白支持页，不宣称完整图形一致性。

![普通 Firefox WebGL2 实际 GPU 输出](windows-firefox-startup-20261208/firefox-webgl.png)

[最终浏览器数据](windows-firefox-startup-20261208/accept.json)、
[测试与源码哈希摘要](windows-firefox-startup-20261208/summary.json)、
[原始证据及诊断脚本](windows-firefox-startup-20261208/evidence.zip) 保留供复核。


## 最终 dev 安装

已从干净产品 `e6eb27d19b1b38dd1a8814a04e33f781612fb48c` 与 Runtime
`599c5467ee46d5a96022a550d6ab06ea1706917c` 构建并安装，dirty=false。
核对六份生产源码的规范化 SHA256 与浏览器验收完全一致，复用未改动构建产物；
没有为更新记录重复执行全套 Firefox 或 CPU 验收。

安装后原版 EGL 探测 0.696 s、退出 0，识别 Zink / RTX 4070 SUPER；vkcube
请求 60 帧，1.306 s、退出 0。随包 Mesa 库和构建配方逐项哈希一致。
Stable 原有组件逐项哈希不变，两个既有 dev guest 均停止；任务 presenter 已停止，
任务专用计划任务已移除。纯安装记录提交不再重建相同生产代码。

[安装组件哈希](windows-firefox-startup-20261208/installed-components.json)、
[最终安装冒烟结果](windows-firefox-startup-20261208/installed-smoke.json)、
[构建安装日志](windows-firefox-startup-20261208/final-build-install.txt) 与
[安装检查脚本](windows-firefox-startup-20261208/final-install-check.py) 可复核。


## 性能诊断跟进

50 s 级别页面就绪仍是严重性能缺口。后续[全核基准和内存路径诊断](windows-geekbench-diagnosis-20261208.md)
显示标量计算接近宿主，而32 MiB首次触碰在shell/systemd下分别约慢99/357倍；
原生范围登记仍未消除逐页影子缺页，cgroup路径另有明显退化。尚未完成性能修复或达到3 s。
