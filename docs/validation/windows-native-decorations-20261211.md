# 原生窗口装饰与 Stable 提升 · 2026-12-11

Windows 保留原生外框、标题栏、系统按钮和 resize。移除的是 Wayland 内容内部重复的
CSD 标题栏、活动/非活动边线与阴影留白。最终 Firefox 截图已目视检查：标签栏和地址栏
保留，内层窗口按钮及大圈黑边消失；不是裁剪应用像素或修改 Windows 非客户区。

## 实现与配对版本

共享 Runtime `aa993e6298e46ff4f85931fd13f406bfb5ad9cf8`，包括先前的标准协议提交
`0d3dceada788b5572443d9e4d726373d4ace60b9`。

- `zxdg_decoration_manager_v1` v1：宿主明确提供原生装饰时选择 server-side；
  未接原生窗口的 embedding 默认保留 client-side。配置事件与 xdg_surface.configure
  按序发送，覆盖重复构造、无效模式、迟建对象和销毁顺序错误。
- GTK3 仍读取 KDE server-decoration 的 default_mode，增加该公开兼容协议并复用同一
  宿主策略。按旧协议保留客户端明确指定 Client 和弹窗 None 的语义；没有新增工作线程。
  XML 使用上游原始规范并保留许可头。
- Firefox 在 Wayland 下有主动选择 CSD 的逻辑。原生桌面会话使用其已有的
  `MOZ_GTK_TITLEBAR_DECORATION=none` 选项，配合 GTK3 的宿主装饰能力协商。
  该值由共享常量提供，Windows/Mac/iPad 的登录环境及 systemd getty 统一引用。
  没有写入浏览器强制首选项或用户 profile 配置。嵌入式 Android 保持原策略。

参考：[GTK3 的宿主装饰判断](https://github.com/GNOME/gtk/blob/gtk-3-24/gdk/wayland/gdkdisplay-wayland.c)、
[GTK3 CSD/阴影逻辑](https://github.com/GNOME/gtk/blob/gtk-3-24/gtk/gtkwindow.c)、
[Mozilla 的装饰选择及官方环境覆盖项](https://github.com/mozilla-firefox/firefox/blob/main/widget/gtk/nsWindow.cpp)、
[KDE 协议原始规范](https://github.com/KDE/plasma-wayland-protocols/blob/master/src/protocols/server-decoration.xml)。

产品接入：Windows `61c209d71ddc238e161bf6d3d46e99d05cf370a5`，
Mac `dcba80d`，iPad `6fdf6997`，均配对同一 Runtime。
Windows 的 `GuestWindow.cs` 与修复前 `76a7f59` 完全相同；没有保留早先试验性的
DWM / focus visual 候选改动，没有修改 GPU 合成裁剪或 scene bounds。

## 验证

| 范围 | 结果 |
| --- | --- |
| Apple 共享 Wayland 库 | 52/52；原 Metal 分配用例需允许宿主图形访问，沙箱失败和单项补测保留 |
| Linux amd64 物理宿主，共享库 | 51/51 |
| Windows 原生共享库 | 51/51 |
| 其中新增真实 wire 协议回归 | 7/7，包含模式与 configure 顺序、对象生命周期、GTK3 legacy 客户端/弹窗语义 |
| 共享库严格 Clippy / 格式 | 通过 |
| Mac 产品全部目标构建检查 | 通过；未进行 Mac 真机窗口视觉验收 |
| iPad 共享 FFI Apple 宿主构建检查 | 通过；未进行 iPad 真机视觉验收 |

`foot` 真机日志确认绑定标准 decoration manager 并接受 `configure(2)`；所有者的
实际窗口截图确认只剩 Windows 原生标题栏。早期截图工具的焦点限制、数组解析失败
不计成通过，也没有声称本轮完成了自动键鼠验收。最终检查未注入键鼠输入。

Firefox 142 原生 Wayland / NVIDIA RTX 4070 SUPER：12 帧 WebGL2、像素
`[255,127,0,255]`、GL error=0、无 context loss、退出 0、原生关闭成功。
复用既有任务专用 profile，没有为本轮另建 guest 或 registry。关闭逐帧截图与 WHPX
profiler，只做一次客户端截图；读取的原生 style 确认 caption 和 resize 均保留。
1920×1280 的[客户端截图](windows-native-decorations-20261211/firefox-client.png)是正常
呈现画面，没有外圈黑色留白和内层最小化/最大化/关闭按钮。

Zink 的 EXT_custom_border_color 警告原样保留。用户已接受的启动时间不作为本轮优化门槛；
没有重复跑完整 CPU/gVisor/Vulkan CTS 矩阵，也不声明消除了之前完整报告的其他遗留问题。

## 安装与 Stable

正式 Dev 用 `scripts/build-gui.ps1 -Release -Install -TargetDirectory target` 安装成功，
构建 metadata 为 clean，产品 `61c209d…` / Runtime `aa993e62…`。

随后按所有者要求，直接执行
`scripts/install.ps1 -Channel Stable -PromoteStable -SourceDirectory target/dev`，退出 0。
Stable CLI、WinUI EXE/DLL 与 GPU DLL 的 SHA-256 和已验收 Dev 完全一致；
`--version` 显示 `trames-windows 0.1.0 (stable)`。
构建来源仍标记 dev，安装 marker 为 stable，保留原被测源码身份。

Stable doctor、原始 CLI 三组断言及真实 WinUI `--no-tray` 启动/正常关闭通过。
Stable 的 1 个、Dev 的 2 个既有环境配置保持不变，Dev 二进制未被提升操作修改。
只使用既有 Stable/Dev 安装，未创建第三套部署、TRAMES_HOME 克隆或隔离开发线。

[脱敏原始日志与安装证明](windows-native-decorations-20261211/evidence.zip) /
[SHA-256](windows-native-decorations-20261211/evidence.sha256)。归档包含最终 source/channel/hash
证明、协议测试与 Firefox 结果；不发布用户桌面截图、控制令牌、完整配置或用户浏览器数据。
