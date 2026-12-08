# Windows 全核 Geekbench 与内存路径诊断 · 2026-12-08

所有者指出 Firefox 约 50 s 的页面就绪时间仍严重异常，要求先与宿主 Geekbench
对比；随后要求全部使用核心，并在 guest 首项长期未完成时转诊断、停止等待全套。
本记录是诊断结果，**没有宣称 Firefox 已达到 3 s，也没有完整 guest Geekbench 分数**。

## 条件与已完成成绩

实机 192.168.2.2，i7-12700K，12 个物理核心 / 20 个逻辑 CPU，64 GiB DDR4。
现有 Windows dev：产品 `e6eb27d19b1b38dd1a8814a04e33f781612fb48c`，Runtime
`599c5467ee46d5a96022a550d6ab06ea1706917c`，dirty=false。源码记录提交为
`8be4466ca8eaf07cac7a82d3a6f3cf4d8fc159a2`，生产源码未改。

Geekbench 两侧均为官方 6.7.1 / Build 603632。所有有效测试均不限亲和性，
Windows 实际 mask=0xfffff；guest 使用原有 CTS / Debian 13.8，20 vCPU，
memory=auto，报告 63.7 GB。测试不创建第三个安装、registry 或 guest。
电源计划保持原有“平衡”，准备阶段宿主 2 s CPU 忙碌采样为 5.82%；这不是全程
负载/温度控制实验。Windows 与 Linux 的平台差异也不等于纯 hypervisor 开销。

| Geekbench | 单核 | 多核 | 总墙钟时间 |
| --- | ---: | ---: | ---: |
| [Windows AVX2，全核](https://browser.geekbench.com/v6/cpu/19572622) | 1907 | 11883 | 305.456 s |
| [Windows x86_64 构建，全核](https://browser.geekbench.com/v6/cpu/19572641) | 1966 | 11002 | 305.146 s |
| WHPX / Debian，20 vCPU | 未完成 | 未完成 | 464.577 s 时按所有者要求停止 |

guest 在 9.287 s 输出 Running File Compression，停止时仍未进入下一项。
因此约 455 s 的首项等待不能写成一个分数，也不能与宿主分数直接算百分比。
原控制器中已载入的四核后续步骤被取消，未完成、未上传成绩，不计入对照。
四核取消记录最早运行项为 14.173 s，结束为 14.679 s；没有把它声称为有效全核测试。

Geekbench 免费版会自动上传；所有者已明确授权本次上传。公开页面通过浏览器读取，
HTTP 工具返回的 403 不是跑分失败。Claim key 未写入保存的日志。
二进制和工作负载为原版；证据包不分发 Geekbench 专有程序、安装器或数据。

## 定向小测试

以独立的小 ELF 替代完整 Geekbench，复用同一 CTS guest，分别以 shell / systemd
启动，均为 20 vCPU、memory=auto、无亲和性限制。每次 finally 恢复原配置。
Windows 侧运行同一 C 源码的 Windows 分支；计算内核是相同标量汇编依赖链，
没有 AVX，计算校验值相同。首次访问与重复访问均对同一缓冲区按 4 KiB 步长操作。
微测试本身包含单线程单项，用于隔离成本，并未将 guest 的可用核心限制为 1 或 4。

下表前三行取三次 Windows 样本、四次 guest 样本的中位数。它们是单项测量，
不是 Geekbench 成绩，也不是浏览器启动时间。

| 操作 | Windows 原生 | WHPX / shell | WHPX / systemd |
| --- | ---: | ---: | ---: |
| 2 亿次标量计算依赖链 | 206.9 ms | 211.0 ms | 226.0 ms |
| 首次触碰 32 MiB | 3.21 ms | 317.1 ms | 1147.2 ms |
| 释放该 32 MiB | 0.95 ms | 12.0 ms | 610.6 ms |
| 同一字节输入读取 32 MiB，缓冲区已驻留，单次 | 6.35 ms | 42.0 ms | 41.7 ms |

32 MiB 首次触碰约为原生的 99 倍 / 357 倍；标量计算仅约 2% / 9% 增量。
shell 中驻留 32 MiB 后的 2 千万次计算仍约 21 ms，未观察到该规模下每个时间片
对所有已驻留页面进行全量工作造成的数量级放大。

重复触碰同一 32 MiB 的后几轮可降到约 0.1 ms。早期轮次和刚跨越宿主操作的轮次
存在明显波动，不能把一次热访问样本当作稳定值。原版数据读取的量级小于首次
页面建立和 systemd 回收，单靠顺序读取无法解释数分钟首项等待。

第三版读取各平台自带 PLAR，外层布局有差别；第四版改用 Windows 归档前 32 MiB
的同一字节输入导入现有 guest，保存 SHA256。两侧 8 / 32 MiB 校验值均为 80 / 126，
后续逐页求和也一致。第四版只改 Linux 输入路径，复用未改的 Windows 活动代码结果。

## 已证实的实现缺口

1. **原生 GPA 批量登记尚未消除逐页影子缺页。**
   `engine.rs::map_page` 已请求 Runtime 的 2 MiB 原生范围，但仍只为当前 4 KiB
   调用 `Machine::map` / `Tables::map_user`；返回的范围没有用于批量建立叶映射。
   每个冷页继续经历 guest 异常保存、Runtime 准入和再次进入。现有 Runtime
   `hardware_block_range` 已能验证统一私有 RW、无新 COW 的范围；其他宿主已有利用
   它的路径。下一步可以复用这项证明批量建立映射，同时保留部分权限修改、COW、
   host byte gates 与逐页撤销语义；不能只扩大权限或跳过原来的内存模型。

2. **宿主字节借用会撤销并恢复原生 GPA。**
   `Storage::begin/end` 和 `Range::begin_host_page/end_host_page` 保留正确的逐页排他，
   但会产生真实 WHvUnmapGpaRange / WHvMapGpaRange。卡慢处两次原生栈快照均看到
   Map 调用，包含首次 Storage 登记以及 host read-chunk / Guard 析构后的恢复。
   需要对真实连续借用范围合并操作、保留精确借用责任，而不是让其他 vCPU 与宿主
   字节引用无保护地并发。

3. **cgroup 路径有额外退化。**
   `residency.rs::native_allowed` 对活跃 cgroup、已经 cgroup-controlled 的 mm、
   userfault 和有界预算拒绝原生匿名范围；WHPX 又用同一提示选择私有页 dense 分配。
   systemd 对照的冷访问和回收明显更慢，采样栈命中原来的 Partition::page 路径。
   这条路径需要单独优化准确计费和页登记，不能通过关闭 cgroup 或忽略限额来通过测试。

直接调用 WHPX 进一步排除了“单个 API 本身就需要毫秒”的简单解释：同样登记 2 MiB，
拆成 512 次 4 KiB 调用约 6–8 ms，一次范围调用约 30–44 us。配置 64 个槽、已创建
20 个但未运行的 vCPU 时，仍约 6.6 ms / 30 us。此处没有运行 vCPU，不能外推成
有活动 CPU 时的同等成本；它证实了调用粒度的重要性，尚未提供全程序耗时占比。

另外，guest CPUID 只暴露 SSE2，Geekbench 名称误识别为 Pentium II/III，实际运行
硬件仍是 i7-12700K。Windows 的 x86_64 构建仍检测到宿主 SSE4/AES 等能力，
不能把它称为与 guest 完全相同的动态指令集。SIMD 能力缺口另需处理，但标量探针
已经表明“所有普通 CPU 执行都慢百倍”不是当前证据支持的结论。AVX 不能只改标志；
当前保存的 FP 状态是 FXSAVE64，未接 XSAVE / YMM。

## 边界与恢复

诊断已把可复现的大退化缩到 Windows 内存准入、影子映射与借用恢复路径。
尚未测得 Firefox 各启动阶段的时间占比，也未证明上述任一单点能独立解释全部
50 s 或 Geekbench 455 s。地址空间缓存抖动、worker 迁移和大规模 working set
仍需用明确计数/分段 profile 检验；没有把猜测写成已经确定的唯一根因。

两组栈不是统计 CPU profile；部分优化 Rust 地址可共享符号，不把不相干的最近
符号名解释为真实热点。被动记录的 Windows PageFaultCount 也不是 guest 影子缺页
或 Map API 调用次数。WHPX guest 运行时间可计入 Windows kernel CPU time，因此
334 s kernel / 58 s user 不能直接解释为 85% 的时间花在 hypervisor 管理开销。

停止未完成跑分时，`env stop cts` 客户端曾等待 120 s 超时。旧控制器的停止异常
跳过了后续配置恢复，最终由显式恢复脚本补完；不能以它输出的 restored 提示作为
恢复成功证据。最终已验证两个现有 guest 均停止，CTS 原 boot=systemd、4 vCPU、
4096 MiB 配置逐字段相等。后续诊断每轮使用 20 vCPU，并正常停止、恢复原设置。
Stable、dev 安装和所有生产源码均未改动。

[结构化结果](windows-geekbench-diagnosis-20261208/summary.json)、
[已完成宿主成绩](windows-geekbench-diagnosis-20261208/host-scores.json)、
[探针源码](windows-geekbench-diagnosis-20261208/probe.c)、
[原始日志、脚本及调用栈](windows-geekbench-diagnosis-20261208/evidence.zip) 可复核。
