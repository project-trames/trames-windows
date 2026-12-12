# Windows Dev 上的 Firefox 窗口与 Debian 工作台

2026-12-13。在同一台 WHPX amd64 主机、RTX 4070 SUPER、现有 Dev 数据上验证。基线为 Windows 5573ec6、Runtime 8cda2f9a。修复使用 Runtime 46b1bd71 和 [配套 ICD 源码 a22208d9](https://github.com/project-trames/trames-ipad/commit/a22208d9)。使用原 Debian cts 和 Alpine alpine-native。Stable 未参与。

## Debian ESR 153

Debian cts 已有 Vulkan ICD 和发行版 libGL，原包缺少 EGL 和 Gallium。有窗口和 Vulkan 都开启时，Firefox 仍有 SwComposite 线程且无法创建 WebGL2 上下文。[此前的实测](https://github.com/project-trames/trames-ipad/blob/a22208d9/docs/validation/desktop-timeouts-20261212.md)中，工作台花了 215.979 秒。

1. 仅加入独立 Mesa EGL 和 Gallium 后，Wayland glxtest 能读到 Zink 和 RTX，但 Firefox 的图形信息仍是 webrender_software。EGL 拒绝了需要访问保护的上下文。Zink 25.1.9 需要 robustBufferAccess 和图像访问保护才能走这条路径。
2. 通过共享能力表查询 VK_EXT_image_robustness 并按来宾请求启用原生 robustImageAccess。沿用现有 64 位扩展掩码和 128 位特性掩码，旧端不请求新增位。EGL 调用跟踪确认上下文创建与 MakeCurrent 成功，单独这一步仍是软件合成。
3. Debian 的 libGL 使用 GLVND，独立构建的 Mesa EGL 与其没有共用 GL 分发。换成 GLVND 的 EGL 加载器和 Mesa 厂商库后，Firefox 的 nsIGfxInfo 返回 webrender 和可用的硬件合成，WebGL2 清屏读回绿色 RGBA [0, 255, 0, 255]。诊断进程到自动化会话就绪从 45.785 秒降到 21.014 秒。该次诊断在临时目录选择分发库，下表用安装版重测。

构建步骤见 [来宾图形库](../../guest/README.md)。应用私有目录只在开启加速时参与查找。未替换发行版文件，未强制开启 WebRender，未降低浏览器沙箱或伪造 GPU 能力。Zink 仍提示缺少 EXT_custom_border_color，本次只覆盖以下场景。

## 测量方法

每次使用独立的 Firefox 配置和本机回环页，800 行交替底色的等宽文本，视口 1280 × 888 CSS 像素，DPR 2。从 Marionette 会话就绪开始，连续两轮各约 12 秒，在每个 requestAnimationFrame 回调滚动 32 CSS 像素，滚到 16000 像素折返。平均回调率按帧间隔数除以间隔总时长计算，P95 为第 95 百分位间隔。该指标反映页面调度，不能当作宿主实际显示帧率。各轮用时相同，但快的条件处理了更多滚动。每个条件为单次样本，存在首次着色器和进程启动波动。

| 环境 | 启动至会话就绪 (s) | 首轮回调/s | 次轮回调/s | 首轮 P95 (ms) | 次轮 P95 (ms) | WebGL2 |
|---|---:|---:|---:|---:|---:|---|
| Debian 原版 | 51.42 | 5.10 | 6.64 | 479 | 680 | 失败 |
| Debian 仅独立 Mesa | 42.38 | 6.08 | 7.03 | 434 | 484 | 失败 |
| Debian GLVND + 新 ICD | 26.14 | 16.33 | 34.39 | 296 | 40 | 通过 |
| Alpine 原版 | 15.38 | 18.19 | 53.23 | 266 | 33 | 通过 |
| Alpine 原版关闭 Gallium 提交线程 | 14.54 | 12.76 | 49.49 | 313 | 33 | 通过 |

安装版 Debian 进程加载了 libEGL_mesa.so.0、Gallium、libtrames_vulkan_icd.so。WebGL2 读回通过，未出现 SwComposite 线程。第二轮回调率是原来的 5.18 倍，最长间隔仍有 1447 ms。首轮最长间隔为 1215 ms。没有采用关闭 Gallium 提交线程的设置。

## Debian code-server 4.141.0

复用原验收计划、240 秒预算、工作区、原生窗口截图与像素检查。阶段从 Firefox 启动开始累计，工作台加载和自动化连接有重叠。

| 事件 | 原版 (s) | 安装版 (s) |
|---|---:|---:|
| 本地页就绪 | 16.398 | 19.508 |
| 首屏回执 | 22.898 | 22.310 |
| 自动化会话就绪 | 165.919 | 37.189 |
| 终端命令回执 | 191.543 | 67.009 |
| 请求退出 | 194.465 | 78.182 |
| 浏览器退出 | 215.194 | 88.339 |
| 整项完成 | 215.979 | 90.153 |

总时长缩短约 58%。首屏回执变化很小，主要改善发生在打开工作台之后。六项检查通过，包括 Monaco、目录、文件监听、终端、正常退出和原生截图。2586 × 2015 的截图包含绿色、品红和蓝色标记，三色精确像素数依次为 287118、47561、47561。浏览器和服务端均退出 0。该样本没有把网络吞吐、WHPX 文件页预填或 CPU 线程数当作原因。

原生截图能看到工作台与文件列表。截图底部有黑带，Windows 采集工具按窗口外框从屏幕复制，当前证据不足以判断是否超出屏幕范围。色块检查只验证可见区域，未验收整个窗口的边缘。90.153 秒包含应用退出，另行停止 cts 和恢复设置的时间不在该统计内。

## Alpine Firefox 142

Alpine 原本已经使用 Zink，更新驱动后仍能正确读回 WebGL2 像素。增加四轮连续滚动对照，检查新建临时配置的启动期与后续停顿。对照组只在临时配置中设置 `dom.ipc.processPrelaunch.enabled=false`，没有改动用户的 Firefox 配置。

| 配置与轮次 | 回调/s | P95 (ms) | 最大间隔 (ms) | 超过 250 ms 的次数 |
|---|---:|---:|---:|---:|
| 默认 1 | 14.94 | 262 | 1346 | 10 |
| 默认 2 | 46.76 | 37 | 462 | 2 |
| 默认 3 | 57.37 | 19 | 163 | 0 |
| 默认 4 | 56.90 | 19 | 335 | 1 |
| 关闭预启动 1 | 19.15 | 173 | 1592 | 7 |
| 关闭预启动 2 | 48.07 | 36 | 519 | 2 |
| 关闭预启动 3 | 57.31 | 24 | 101 | 0 |
| 关闭预启动 4 | 51.83 | 34 | 315 | 1 |

默认组的首轮有 10 个超过 250 ms 的间隔，第三和第四轮合计 1 个。在这张本机页面上，抖动集中于刚开窗后的前两轮。游戏、视频、复杂网页与持续交互需要各自测量。

关闭预启动后首轮回调率略高，但会话就绪从 15.87 秒延后到 19.19 秒，最长间隔从 1346 ms 增到 1592 ms。两组前两轮都出现了 31 次超过 100 ms 的停顿。维持默认设置。后续应在同一次运行中按时间对齐长间隔与进程启动、WHPX 缺页和图形提交等待，再判断预填能覆盖多少卡顿。

## 构建核验

Mac 本机交叉构建 glibc Mesa、glibc 和 musl ICD，复建的产物与测试版逐字节一致。Mac 的 trames-vulkan 单元测试通过 84 项、忽略 36 项，trames-distro 的 Vulkan 相关测试以 guest-amd64 通过 13 项。Linux amd64 对应测试目标交叉编译通过。Windows Dev 原生 Release 构建通过。测试使用的 cts 临时配置已逐字节恢复，随后在 Dev 单独启用了窗口和 Vulkan，便于直接复测。
