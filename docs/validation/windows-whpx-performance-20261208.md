# WHPX 内存、寄存器与计时诊断修复 · 2026-12-08

本批修复 Windows 内存准入/影子映射、寄存器 API 放大，以及共享 VFS 文件缓存的
重复扫描。普通 syscall 从 7 Get + 4 Set 降到 1 Get + 2 Set；本机当前测试没有
15.6 ms 的定时下限。Firefox 本轮首启页面就绪降至 22.835 s，但随后保留 profile
的启动仍为 29.602 s，**尚未达到所有者要求的约 3 s**。

实机 i7-12700K / 20 逻辑 CPU、64 GiB、RTX 4070 SUPER，沿用现有 dev 与 guest。
所有性能测量使用 20 vCPU，不限制亲和性。Alpine 主环境永久设为 `cpus=all`；CTS
探针运行时临时设为 20 vCPU / memory=auto，结束恢复原 4 vCPU / 4096 MiB / systemd。
Stable 不更新，不创建第三套安装、registry 或 guest。基线与输入见
[此前诊断](windows-geekbench-diagnosis-20261208.md)。配套 Runtime pin 为
`80840e69acbe9c08b5ebb17cd1e236b20ee45450`。

## 实现与责任边界

- 已通过 Runtime `hardware_block_range` 证明的 2 MiB 私有 RW 匿名范围，一次建立
  512 个 4 KiB 影子叶；`export_hardware_range` 本身不作为权限/COW 证明。范围版本
  或 COW 状态改变时撤销整段。宿主字节借用仍逐页撤销 GPA；未放宽执行权限。
- 精确预算路径按 2 MiB 预留和登记 VA/GPA，仅为获准的 4 KiB 槽提交、计费。
  空槽不产生 Runtime 页/物理提交。回收槽先解除映射并 decommit，复用后保证零页；
  保留原 64 页退休批处理及逐页字节门，不绕过 cgroup 或硬限额。
- 缓存持久的 2 MiB chunk 版本，日志过期只复查改变的块。只读页不收集写入令牌，
  同一 owner/后备、权限未变时不重写 PTE。worker 迁移仅补入邻近 64 KiB 内已经驻留、
  已导出且 VMA 为只读的页面，不加载新页或引入额外计费/COW。
- FP、TLS、CR2、控制状态合并传输，快照同时完成 pending-event 校验。仅在同一停止
  区间复用事件校验，`run` 或事件寄存器修改会撤销证明；OUT RIP 推进仍单独 Set。
  保留 x87 / XMM0–15 / MXCSR 的 syscall 和抢占语义。
- 新增默认关闭的宿主 `TRAMES_WHPX_PROFILE` JSONL：API/阶段累计计时与 syscall
  频次，由现有调用线程报告，不增加采样或服务线程。阶段包含内部 API，多 worker
  时间可以重叠，不能相加成墙钟时间；开启诊断的启动不计入普通性能对照。

ETW CPU 采样另定位共享 VFS 的 `Cache::page → extract_if/evictable`：超过 256 页
软目标后，每个 miss 从头扫描被 mmap 钉住的前缀，随映射增长形成二次方开销。
59,109 个 resident CPU 样本中，该调用链首个 Trames 帧共 14,095 个，约 23.85%；
这是 CPU 样本比例，不是墙钟比例。修复改为滚动游标、每次普通 miss 最多检查 32 项，
写锁后重查命中；硬预算压力回收仍完整搜索。详情及跨平台结果见
[Runtime 验证记录](https://github.com/project-trames/trames-runtime/blob/80840e69acbe9c08b5ebb17cd1e236b20ee45450/docs/validation/file-cache-mapped-miss-20261208.md)。

## get/set registers 放大

同一真机、1,000 次预热 syscall 往返的 API 计数：

| 指标 | 原路径 | 最终路径 |
| --- | ---: | ---: |
| WHvGetVirtualProcessorRegisters | 7,000 | 1,000 |
| WHvSetVirtualProcessorRegisters | 4,000 | 2,000 |
| 读取字段 | 39,000 | 33,000 |
| 写入字段 | 35,000 | 35,000 |

最终读取 33 个字段、写入 34 + 1 个字段。次数减少不等于同倍性能提升；完整往返
单次诊断为 24.333 ms / 1,000 次，基线为 31.021 ms，未控制并行测试与调度噪声。
原基线日志故意运行新计数断言而失败，最终 34 项测试中计数、FP 与事件失效检查通过。
真实 shell 内 `getpid` 2,000 次的最终单次样本为 33.064 ms。

## 15.6 ms tick 排查

系统报告的 time increment 为 15.625 ms，但不能据此认定实际等待只能达到该粒度。
在未调用 `timeBeginPeriod`、未改变全局 timer resolution 的当前实机会话中：

| 请求 2 ms | 中位数 | P95 / 最大 |
| --- | ---: | ---: |
| 实际 WHPX 忙循环 vCPU，40 次截止取消 | 2.010 ms | 2.505 / 2.524 ms |
| Threadpool timer | 1.939 ms | 2.647 / 2.836 ms |
| 高精度 waitable timer + threadpool wait | 2.392 ms | 原始样本见 JSON |
| 普通 waitable timer + threadpool wait | 2.241 ms | 原始样本见 JSON |
| guest nanosleep / futex / poll / epoll / timerfd / 绝对 clock_nanosleep，各 30 次 | 2.767–3.022 ms | 最大 4.511 ms |

这些路径没有呈现固定的 15.6 ms 下限；未将这个结论外推到所有系统负载、驱动和电源
状态。计时实现保持不变。最初扩展 manual-reset probe 在 rearm 前注册 wait，误读旧
信号的样本明确保留在 `timer-resolution-invalid-manual-reset.json`，不用于结论；
修正顺序后的 `timer-resolution-complete.json` 才是有效结果。

## 内存与普通 Firefox 观察

同一探针/输入/20 vCPU，早期基线为多次中位数，最终为单次定向样本，不能按统计
稳定收益解读。systemd 启动后仍有噪声：标量计算本次 316.6 ms，而此前中位数226.0 ms。

| 操作 | shell 原基线 → 最终 | systemd 原基线 → 最终 |
| --- | ---: | ---: |
| 首次触碰 32 MiB | 317.1 → 54.023 ms | 1147.2 → 328.207 ms |
| 释放 32 MiB | 11.98 → 15.189 ms | 610.63 → 179.173 ms |

shell 释放没有改善，不能称所有内存操作均已加速。上述探针在共享缓存修复前执行，
后续共享缓存改动没有改变匿名范围算法，复用该验证，不重复完整 Geekbench。

Firefox 142.0-r0 / Alpine 3.22.6 / Vulkan auto，未用 Marionette、未强制图形 prefs。
页面运行 12 帧 WebGL2，验证像素 `[255,127,0,255]`、GL error=0、无 context loss。
原生 capture 元数据显示 RTX 4070 SUPER、gpu_planes=1；Firefox 自报 GTX 980 是
通用隐私 renderer 文本，不能当实际选卡依据。两次均正常关窗、CLI 自然退出 0。

| 关闭 profiler 的单次观察 | 共享缓存修复前 | 修复后 |
| --- | ---: | ---: |
| 本轮首启首个窗口 | 27.366 s | 14.563 s |
| 本轮首启 WebGL PASS 标题 | 44.407 s | 22.835 s |
| 随后保留 profile 启动，PASS 标题 | 30.852 s | 29.602 s |

以上是相同流程的单对观察，不是冷磁盘或多轮中位数；记录中的 `ready_seconds` 还包含
PASS 后等待/截图的约 2 s，不用它替代页面完成时刻。保留现有 a11y DBus 连接失败及
Zink custom_border_color 警告的原始 stderr，不据此声称它们解释剩余启动时间。

## 干净 dev 安装验收

标准入口 `scripts/build-gui.ps1 -Release -Install` 已安装产品
`8ee99a799c07314ae812e9db95fabf03aadf3b58` / Runtime
`80840e69acbe9c08b5ebb17cd1e236b20ee45450`，channel=dev、dirty=false。
安装前后核对全部被测 Rust 文件的 normalized-LF SHA256，均与最终候选相同；源码
同步仅向前移动 main，未替换已测试文件内容或时间戳。本节追加记录不改变生产代码。

安装后 EGL/glxtest 报告 zink Vulkan / NVIDIA RTX 4070 SUPER，vkcube Wayland
60 帧自然退出 0（1.205 s），六条 guest 2 ms 等待路径再次通过。Mesa 文件与构建配方
哈希一致；Stable 组件/元数据与修复前逐字段一致。现有 guest 最终全部停止，临时
presenter 任务注销，Alpine 保持 `cpus=all`。

[安装烟测](windows-whpx-performance-20261208/installed-smoke.json)、
[stable/dev 组件哈希](windows-whpx-performance-20261208/installed-components.json)。

## 验证与后续缺口

- 最终 Windows Release WHPX：34 通过、1 项独立计时诊断默认 ignored；该诊断另行
  单线程运行通过。覆盖512叶映射、native store/fork COW、部分 unmap/权限、硬限额、
  字节借用、精确 arena 零复用、worker 迁移、版本日志溢出、FP/抢占与 Runtime ELF。
- Windows WHPX 定向 clippy `-D warnings` 通过；共享依赖仍有既有警告。
- VFS file-cache 7 项、mapped 54 项在 Apple AArch64 与 Windows amd64 均通过；Linux
  amd64 musl 完成 tests 跨编译检查。不是 Linux 实机执行结果。
- 标准 WinUI Release / dev 安装构建通过，WinUI 0 警告/0 错误。源码哈希、原始脚本、
  各阶段日志及排除失败实验的说明随证据包保存。没有重复全套 gVisor/CTS/Geekbench。

原始 syscall 分布中 `clock_gettime` 占比突出，amd64 vDSO 源码仍是 syscall 跳板。
一次开启 profile 的启动及关窗区间累计接近 20 万次读时钟；该计数不能冒充普通启动
的纯启动区间统计。guest RDTSC 正常递增，但与宿主 TSC 起点不同；尝试用 partition
reference time × 频率换算 guest TSC 的诊断断言失败，实验已从生产与正常测试移除。
本批**没有实现 vDSO 时钟快路径**，也没有引入未经验证的计数域转换。该问题及仍受限的
SIMD、systemd 内存波动、普通 Firefox 22–30 s 启动仍需继续处理。

[结构化摘要](windows-whpx-performance-20261208/summary.json)、
[完整筛选证据与阶段说明](windows-whpx-performance-20261208/evidence.zip)、
[有效计时结果](windows-whpx-performance-20261208/timer-resolution-complete.json)。
完整系统 ETL/ETLX/NGEN 仅保留在本机 ignored target；分享包只含目标 resident 的
筛选 CPU 结果、测试日志和自有脚本，不含 Geekbench 专有输入、二进制或原始屏幕捕获。
