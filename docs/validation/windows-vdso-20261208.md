# 标准 amd64 vDSO 与 WHPX 时钟快路径 · 2026-12-08

接入标准六类 amd64 vDSO 入口及无前缀别名，配套 Runtime
`d503645caf9742469212ab24a2749bef4b76d906`。实现已在现有 dev / Alpine、20 vCPU
上完成真实 guest 验收；没有创建第三套安装、registry 或 guest，也没有接 getpid
等非标准扩展。完整 ABI/共享实现与跨平台记录见
[Runtime 验证](https://github.com/project-trames/trames-runtime/blob/d503645caf9742469212ab24a2749bef4b76d906/docs/validation/amd64-vdso-20261208.md)。

## 能力与正确性边界

| 标准入口（另有无前缀别名） | WHPX 行为 |
| --- | --- |
| `__vdso_clock_gettime` | MONOTONIC / RAW / COARSE 使用共享校准与 guest RDTSC；无效、过期、CPU/其他 clock ID 走原 syscall |
| `__vdso_clock_getres` | 原 Runtime 支持的非动态 ID 直接返回原分辨率；其他 ID 回退 |
| `__vdso_gettimeofday`、`__vdso_time` | 入口完整；当前保留原墙钟 syscall |
| `__vdso_getcpu` | LSL 读取当前 Runtime 执行槽，NUMA node=0；未启用能力时回退 |
| `__vdso_getrandom` | 复用宿主 CSPRNG 的 per-thread opaque 缓存；大请求、特殊参数或失效状态回退 |

WHPX 的墙钟/boottime 回退是有意的正确性边界：当前 counter 未声明跨保存、系统
挂起的墙钟性质。没有为了“全部无退出”而伪造时间，也没有执行真机系统睡眠/唤醒
验收。条件性的 SGX 与 futex robust-unlock 扩展不属于当前可用硬件/Runtime 能力。

WHPX 冷初始化通过公开 RDTSC exit 上下文获取同一时刻的 TSC / ReferenceTime，
使用 ProcessorClockFrequency 建立计数域；之后删除 bootstrap vCPU、关闭拦截。
普通读取直接在 guest 内执行 RDTSC，没有新生产线程或定时刷新 actor。对照尝试中
Reference TSC 页 seq=0，故不使用无效页面；未调用私有 Hyper-V 接口。

API property 的最短采样窗口约 1.6–1.7 us，WHPX 显式设置 10 us 准入上限，其他
后端仍为 1 us。正常重校准避免单调时间倒退；pause/resume observer 保留原暂停
语义。getcpu 使用原 worker 的实际 slot，停止后的私有 GDT 更新不增加寄存器传输，
并预置 Accessed 位以保持 GDT 只读。预热 syscall 仍为 1 Get / 2 Set。

## 真实 guest 验收

原始 C fixture 在 Runtime 的 `tests/abi/vdso-amd64.c`，不依赖 libc：从运行中 auxv
解析 vDSO ELF，核对 12 个版本符号，调用全部六类入口，检查错误/回退、fork 熵、
20 个 affinity slot 和过期 snapshot。其子进程预热后用 seccomp 对原
clock_gettime/getcpu/getrandom 返回 ERRNO(77)，确认原调用被拒绝后，10,000 次
时钟/getcpu 和八次缓存随机读取仍成功。这是实际 guest 执行，不是模拟返回值。

fork peers 共享只读时钟页，一个持续执行原 syscall 刷新，另一个读取；最终原生
回归完成 24,588,545 次读取，没有观察到倒退。安装候选在现有 Alpine 中又完成
25,758,609 次。两次均检查 fork 后随机数不同，原 opaque WIPEONFORK/DONTDUMP、
清零消耗字节、generation 与信号重入回退责任保留。

| 检查 | 结果 |
| --- | --- |
| Windows Release WHPX 定向回归 | 37 通过；既有计时诊断 1 项默认 ignored |
| 实际 20 个 vCPU 的 TSC / 参考时间 bracket | 通过；额外 bracket error=0 ticks |
| getcpu selector 装载与 slot 迁移 | 0/7/19/1 及 guest 20 核 affinity 通过 |
| WHPX clippy `-D warnings` | 通过；共享依赖的既有警告仍保留 |
| Apple AArch64 Linux vDSO 单元测试 | 8 / 8，含只读、fork、重校准及 observer 重绑定 |
| Apple / Linux amd64 musl Linux+Session 构建 | 通过；Linux 是跨编译检查 |
| ELF EXEC / DYN、版本与独立生成代码 oracle | 通过；未重复无变化的 UAPI 结构检查 |
| 标准 WinUI Release dev 安装构建 | 通过，WinUI 0 警告 / 0 错误 |

共享 Engine/Linux/Session 定向 clippy 通过；仅豁免既有 DXG enum 的
`clippy::large_enum_variant`，没有为此更改 DXG/CUDA 或装箱布局。

安装候选中，20,000 次 vDSO 单调时钟读取为 0.435 ms，1,000 次原 syscall 为
34.007 ms。循环次数不同、样本为单次，包含计时与调度成本；不能将其换算为 Firefox
或全程序同倍加速。原生回归中的对应值为 0.436 ms / 35.553 ms。

## 普通 Firefox / RTX 验收

沿用原普通 Firefox 流程，不使用 Marionette 或强制 prefs。Alpine 主环境保持
`cpus=all`、memory=auto、Vulkan auto。相同 WebGL2 页面校验 12 帧、像素
`[255,127,0,255]`、GL error=0、无 context loss；native capture 显示 RTX 4070 SUPER、
gpu_planes=1。两次均正常关闭、CLI 自然退出 0。

| 关闭 profiler 的单对观察 | 此前共享缓存修复 | 本次 vDSO |
| --- | ---: | ---: |
| 本轮首个窗口 | 14.563 s | 14.307 s |
| 本轮首启 PASS 标题 | 22.835 s | 28.094 s |
| 随后保留 profile，PASS 标题 | 29.602 s | 29.588 s |

没有观察到明确的整机启动改善，**3 s 目标仍未达到**。这些不是多轮中位数、冷磁盘
或严格受控的 A/B 实验，不能用首启单点反向声称稳定退化，也不能只用微测试宣布
Firefox 问题解决。a11y DBus 与 Zink border-color 警告仍保存于 stderr。

另一次仅用于诊断的完整 profile：clock_gettime 退出 12,747 次，记录长 55.103 s；
此前相同脚本的完整记录为 243,870 次、56.139 s（此前提到的近 20 万是中途快照）。
退出减少确认快路径实际用于 Firefox，但这些是包含准备/启动/关窗的累计计数，
不是单独的启动区间或可直接换算的墙钟收益。本次诊断 PASS 标题 30.852 s，
不与关闭 profiler 的普通性能混算。

[结构化摘要](windows-vdso-20261208/summary.json)、
[已安装候选的 guest 结果](windows-vdso-20261208/installed-vdso-probe.json)、
[筛选日志、脚本、源码哈希](windows-vdso-20261208/evidence.zip)。证据不含程序二进制、
原始 BGRA 截图或完整系统 ETW。各实现源文件以 normalized-LF SHA256 对齐已测试候选；
最终干净安装仅更新提交/pin 身份，不重复完整 gVisor、Vulkan CTS 或 Geekbench。


## 最终干净 dev 安装

标准入口安装产品 `d75aa5a03155045b7c09be82657921ad5a0eea7c` / Runtime
`d503645caf9742469212ab24a2749bef4b76d906`，channel=dev、dirty=false。
同步前后逐文件核对已测试源码内容与时间戳，WHPX/Runtime 内容与候选一致。
最终构建复用已验证产物（Cargo 0.35 s），没有重跑完整验收。

安装后 EGL 明确报告 zink Vulkan / RTX 4070 SUPER，Wayland vkcube 60 帧自然退出 0
（1.226 s），六条 guest 等待路径通过。Mesa 产物和配方哈希核对通过；Stable
组件与原记录逐字段一致。现有 guest 全部停止，presenter 任务注销，Alpine 保持
`cpus=all`。此处追加的是安装回执，生产源码/pin 不再变化。

[安装烟测](windows-vdso-20261208/installed-smoke.json)、
[组件与 stable 哈希](windows-vdso-20261208/installed-components.json)。
