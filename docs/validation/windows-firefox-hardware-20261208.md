# Windows Firefox 硬件渲染 · 2026-12-08

在 192.168.2.2 的既有 Windows dev / Alpine amd64 guest 上验收，4 vCPU。
Firefox 为 Alpine 原版 142.0-r0；没有修改 ELF、强制 GL 版本或关闭内容沙箱。
Runtime：`bc5c4e850efca4bea0f6758b62fe6d26a8575c40`。

## 接入与修复

路径为 Firefox → OpenGL/EGL → Mesa Zink → 原有 Vulkan NativeCall → Windows
NVIDIA Vulkan 驱动 → WinUI 原生 GPU 窗口。原版 `glxtest --wayland` 从 llvmpipe
变为 `zink Vulkan 1.2(NVIDIA GeForce RTX 4070 SUPER (NVIDIA_PROPRIETARY))`，
报告 OpenGL 3.2 Compatibility Profile / Mesa 25.1.9。

amd64 musl 的 EGL 与 Gallium 使用共享 Mesa 25.1.9 补丁配对构建，构建记录包含
原始归档、补丁、SDK 包、工具与产物哈希。冷启动经共享 Runtime 安装到 guest 的
`/usr/local/lib/trames/graphics`；仅在 Vulkan 启用时加入会话库路径和 Zink WSI
环境。关闭 Vulkan 时，发行版原有库与软件路径保持可用。

最初硬件浏览器退出 139，Zink 报 vkMapMemory ERROR_UNKNOWN。真实驱动对照发现
Runtime 自动加入的 HOST_ALLOCATION_EXT 标记把普通 buffer 的 memoryTypeBits
从原生 `0x1f` 缩窄到 `0xf`，排除了 type 4 的 CPU 可见 device-local BAR 显存。
Zink 因此降级到不可映射的 device-local 类型。Windows 现在保留原始 buffer 契约，
并由既有 Allocation 路径保留和共享驱动映射。没有把不可映射显存伪报成可映射。

独立原生回归在旧实现上以 15 != 31 失败；修复后两种 buffer usage 均恢复 `0x1f`，
BAR type 4 映射与 guest 写入检查通过，direct=true。原生 coherent 映射仍直接共享。

## 真机结果

| 验收 | 实测 |
| --- | --- |
| 普通 Firefox，无 Marionette 参数 | WebGL 2.0 shader 三角形，12 次动画回调 |
| gl.readPixels | `[255,127,0,255]`；GL error=0，无 context loss |
| 像素规则 | RGB/alpha 端点精确，半值绿色允许一档 UNORM 量化差 |
| 原生窗口 | Wayland 原标题含真实页面 JSON；GPU planes=1 |
| 实际 GPU 输出 | RTX 4070 SUPER，2024×1384，第 68 帧；786,432 个橙色像素 |
| 正常关闭 | 窗口关闭、CLI 自然退出 0；整段加载/采集/关闭 160.48 s |
| vkcube | 60 个 guest 帧，2.85 s，退出 0，原版驱动识别 RTX 4070 SUPER |
| 关闭 Vulkan | 6.76 s 内完成原版 EGL 探测，llvmpipe / MESA_ACCELERATED=FALSE |
| 恢复配置 | 既有 guest 已恢复 components.vulkan=auto |

页面的标准 WebGL renderer 返回 `GeForce GTX 980, or similar`。显卡型号验收以
原版 EGL probe 与宿主 GPU 元数据为依据。正常验收复用同一个任务测试 profile，
清理先前自动化偏好和恢复标签页；没有设置图形强制开关。

## 回归与明确边界

Distro SDK：Apple AArch64 9、Apple amd64 ABI 9、Windows amd64 8 项通过。
Vulkan：Apple 83 项通过/36 ignored，Windows 83 项通过/22 ignored；真实 Windows
BAR 回归单独显式运行并通过。Linux amd64 musl 的 Distro/Vulkan 检查与 Apple
受影响包 Clippy 通过。WinUI Release 构建通过。CPU/gVisor 与未变的其他 CTS 结果复用。

Marionette NewSession 的后台 idle-startup 等待未通过；`about:support#graphics`
虽然创建了正常 GPU 窗口，但 300 秒内内容仍为空。这两项保留为未通过，未取得
nsIGfxInfo 的完整特性 JSON，不把它们写成 WebRender 内部状态验收成功。
硬件渲染通过项来自原版 EGL 驱动、真实 shader 读回、原生 GPU 图像与正常退出。

原始 Mesa 的 VK_EXT_custom_border_color 缺失警告仍存在；当前 Vulkan profile
没有扩展为完整 OpenGL/Vulkan conformance。启动仍较慢。视频解码不在此批支持内。
Stable 的原有组件哈希保持一致；未创建第三套安装、registry 或 guest 克隆。

## 后续启动修复

[启动与后台任务修复](windows-firefox-startup-20261208.md) 已取得完整 about:support、
Marionette 会话和实际 WebRender 内部状态；上节的失败是本记录当时的历史结果。
后续报告另保留一次尚未归因的退出等待超时及连续三次自然退出复测。

## 最终 dev 安装复验

已从干净源码构建并安装到既有 dev：产品 `01fc460795b36938e5f9e4ee9e5a7a6848554155`，
Runtime `bc5c4e850efca4bea0f6758b62fe6d26a8575c40`，构建元数据 dirty=false。
最终包与上面的 Firefox 验收使用相同生产源码和配对 Mesa 产物；纯记录提交不重建。
安装后的原版 EGL 探测 0.693 s、退出 0，仍识别 RTX 4070 SUPER；vkcube 请求
60 帧，1.261 s、退出 0。冷启动安装的 Mesa 库和随包构建配方哈希核对通过。
Rust 构建保留既有依赖告警；WinUI 构建 0 警告、0 错误。

Stable 原有组件逐项哈希一致；测试后两个既有 dev guest 均已停止，
任务专用交互 presenter 已停止、计划任务已移除。
[最终安装组件](windows-firefox-hardware-20261208/installed-components.json)、
[安装后复验](windows-firefox-hardware-20261208/installed-smoke.json)、
[构建安装日志](windows-firefox-hardware-20261208/final-build-install.txt) 与
[复验脚本](windows-firefox-hardware-20261208/final-install-check.py) 保留供复核。

![普通 Firefox 的实际 GPU 输出](windows-firefox-hardware-20261208/firefox-gpu.png)

[结构化结果](windows-firefox-hardware-20261208/summary.json)、
[Mesa 构建记录](windows-firefox-hardware-20261208/mesa-build.json) 与
[原始证据/脚本](windows-firefox-hardware-20261208/evidence.zip) 可复核。
