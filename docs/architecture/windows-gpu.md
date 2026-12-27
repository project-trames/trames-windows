# Windows Vulkan 与原生窗口合成

Windows 产品继续使用原有 Linux ICD、amd64 native-call marker、Runtime Vulkan
对象图和 Wayland WSI。WHPX 执行同架构 guest CPU 指令，原有 Vulkan 后端在原调用
worker 上提交真实 Windows Vulkan 驱动。GPU 计算可独立于 WinUI 运行。

每个会话仍暴露原有的一个物理设备。Windows 优先独显，其次集显，排除 CPU 类型的
软件 Vulkan 设备。`TRAMES_VULKAN_DEVICE` 可在启动 Runtime 前按设备名称子串选择
适配器。窗口合成器按 device UUID、driver UUID 和 adapter LUID 匹配同一设备，
不把跨适配器内存当成可直接导入的资源。

## 显存与窗口帧

Windows 普通 buffer 保留原生驱动的 memoryTypeBits，不自动增加 HOST_ALLOCATION_EXT
导入标记；NVIDIA 的该标记会排除 CPU 可见的 device-local BAR 类型。CPU 可见的 Vulkan
分配继续由原有 Allocation 保留。满足完整页和对齐条件的原生
映射可直接导入 WHPX，按宿主虚拟页复用 canonical GPA 和原有硬件借用门；文件别名
仍按原生文件身份及偏移合并。重复映射共享原有 SharedPage 借用域，缓存不形成
Allocation 的强引用环。Vulkan 应用原有 CPU/GPU 同步责任保持不变。

Wayland GPU 帧保留原生图像、完成 fence、设备及 GPU budget。Windows 首版在原
producer queue 上进行一次 GPU 内部快照复制，把独立快照转换为 GENERAL 并释放给
`QUEUE_FAMILY_EXTERNAL`。快照用 dedicated OPAQUE_WIN32 NT 内存句柄导出，发布前
确认复制 fence 完成。快照发布后不再改写，因此无需把消费端队列所有权交回 guest
交换链。它仍随原有帧租约和预算回收；生产呈现不回读 GPU 像素。

Runtime 将句柄复制到已认证且保留的呈现进程。呈现端先取得自己的独立副本，再让
Runtime 用 `CompareObjectHandles` 对照原始 GPU 对象验证。只有验证通过才进行
Vulkan 导入，避免断连后的数字句柄复用替换资源。接收方保留 NT 句柄所有权，并用
源分配的精确 size、memory type 和 image 创建参数导入。

这些约束对应 Khronos 的 [Win32 内存导入规则](https://docs.vulkan.org/spec/latest/chapters/memory.html)
与 [external queue 所有权规则](https://docs.vulkan.org/spec/latest/chapters/synchronization.html)。

## WinUI 呈现

`trames-win-gpu` 是由现有调用者线程池使用的原生 Rust DLL。合成逻辑与着色器源自
Linux 产品的 Vulkan 场景合成器，Windows 增加 NT 内存导入和 Win32 WSI。WinUI
窗口内的原生 child HWND 持有 Vulkan swapchain；parent Window 继续负责 Wayland
标题、直接 SHM 图标、窗口管理和输入。原生 child 返回 HTTRANSPARENT，XAML 输入
根节点保持透明背景以参与命中测试。消息泵在后台 GPU 调用期间保持运行，遵循
[Win32 WSI 的消息泵要求](https://docs.vulkan.org/refpages/latest/refpages/source/vkCreateWin32SurfaceKHR.html)。

合成器采样导入 GPU 图像，仅对 SHM 平面上传像素，支持现有场景顺序、viewport
裁剪、八种变换、buffer scale 和预乘透明度。GPU WSI 的 opaque 语义保留；纯 SHM
应用在 Vulkan 不可用时可复用软件合成。GPU 场景不会转换为 CPU 像素回退。
消费 GPU fence 完成后释放导入对象，随后按原有 GUI ack 退还帧租约。窗口缩放或
swapchain 过期会重建并请求重绘。没有新增 Rust 协调线程或轮询消息总线。

`TRAMES_GPU_CAPTURE_DIR` 仅用于验收：在最终 GPU 合成目标上增加显式 readback 并
保存 BGRA、设备元数据和输入命中信息；正常运行不会进入该路径。

## 配置与边界

WinUI 设置提供 Vulkan 的“自动 / 启用 / 禁用”。自动模式按当前 guest libc 选择
已打包或已安装的 ICD；没有 SDK 时仍可启动普通环境。显式启用要求可验证的 SDK，
禁用撤销 guest 能力并保留已安装文件。构建与打包见 `guest/README.md`。

当前提供 Runtime 原有 Vulkan profile 的计算、图形和 Wayland WSI，不承诺完整
Vulkan conformance。真机验收覆盖 Alpine amd64/musl；glibc SDK 已构建并验证 ELF。
可选的 amd64 musl Mesa EGL/Zink 配对库复用共享补丁，经原有 Vulkan profile 执行
OpenGL。冷启动将它们安装到 guest 的 `/usr/local/lib/trames/graphics`，只有 Vulkan
启用时才加入会话的库搜索路径与 Zink/Wayland WSI 环境。关闭加速时继续使用原版
发行版 Mesa；未修改 Firefox 的图形偏好或内容沙箱。构建见 `guest/README.md`。

视频解码和 Windows 原生 ImageFds 扩展尚不包含在这条渲染路径中。GPU 内复制
与每帧导入的性能优化可在保持现有租约契约的基础上继续推进。

## 实验性 CUDA

Windows amd64 上的 Hosted 和 WHPX Guest 都可以显式启用 `/dev/dxg`。
两者共用 Runtime 的 Linux DXG 实现，Guest 通过现有的 GPU 通道访问
Windows 原生 D3DKMT。无头会话也能使用这条路径，开关与 Vulkan 独立。
应用使用本机驱动提供的 Linux CUDA 和 NVML 文件，安装包不附带这些文件。

为已准备好的环境运行 `trames-dev env run NAME --cuda -- /usr/bin/env nvidia-smi`。
`run`、`start` 和 `restart` 都可以在环境名后加 `--cuda`。也可以紧跟在
`--kernel hosted` 或 `--kernel guest` 后。启动时会将 `/usr/lib/wsl/lib`
追加到 Linux 的 `PATH` 和 `LD_LIBRARY_PATH`。`env exec` 使用本次启动已有的设备权限。
此开关不写入启动配置。没有设置旧版 Windows 环境变量
`TRAMES_DXG_EXPERIMENTAL=1` 时，重启省略 `--cuda` 即可关闭。

目前已在 RTX 4070 SUPER 和驱动 610.88 上验证 NVML 只读指标、CUDA Runtime
12.9、显存虚拟地址映射、PyTorch 2.7 和 Qwen3 embedding 推理。
此功能默认关闭，仅供独立环境中的可信应用使用。同一 Windows 进程中的
Linux 进程共用 GPU 地址空间。准备步骤、验收和限制见
[Windows CUDA](../../tests/gpu/README.md) 和
[Runtime DXG](../../runtime/docs/architecture/dxg.md)。
[最初的可行性研究](../research/dxg-cuda-20261207.md)记录了早期接入过程。
