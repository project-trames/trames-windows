# WHPX Phase 4A · 2026-12-09

基于0c957a5 / Runtime2104bc7b，配对Runtime
`2f52cb1958b0a79ced3ca68632f9e5248ce6a94c`。本批仍为512B FXSAVE状态，
未开放XSAVE、AVX、AVX2、FMA、F16C或任何新的扩展寄存器状态。

## CPU能力与标识

Optional ISA先取宿主CPUID与WHP ProcessorFeatures能力的交集，CPUID退出时再与
该vCPU的DefaultResult相交。开放SSE3/PCLMUL/SSSE3/CX16/SSE4.1/SSE4.2/MOVBE/
POPCNT/AES/RDRAND、BMI1/BMI2/ADX、LAHF/LZCNT/RDTSCP；procfs特性名来自同一选择。
Brand透传宿主，缓存保留硬件几何，但拓扑由Runtime实际CPU集合描述。无新私有寄存器
或额外控制/协调线程；原FP保存边界不变。

Runtime现有Snapshot.cpus与slot通过新默认兼容hook传给CPU；其他后端继续调用原
set_processor。WHPX缓存slot/count，只有变化才更新LSL描述符和RDTSCP TSC_AUX。
CPUID leaf1初始APIC/count、leafB的每核1线程/每包count核心、leaf4的私有L1/L2及
共享末级缓存相互一致。leaf16上报硬件base/max/bus MHz，不当作即时turbo速率。
amd64 cpuinfo使用已有cpu_counter_hz生成nominal MHz，缺失时仍为0，不硬编码频率。

这描述20个Runtime逻辑执行槽，不宣称物理i7-12700K有20个物理核心（宿主为12核20线程）。
无亲和性限制、未把可用CPU降为4。基本CPUID最大leaf0x16；未实现leaf返回0，
leaf0xD仍全0。扩展最高0x80000004以提供完整brand。

[WHP能力位定义](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/whvgetcapability)；
[CPUID DefaultResult契约](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/cpuidaccess)。

## 验证

Windows WHPX release普通/profiler各62 passed、1 ignored；strict clippy通过。
新用例验证实际guest CPUID与选择掩码一致、brand、无XSAVE，1/20槽leafB，以及
20个slot的RDTSCP编号。实际Linux ELF按guest公布位执行16类指令并检查数值，
包括AES、CRC32、POPCNT、PCLMUL、BMI及ADX；AES计算出的XMM15经已有1/20核
信号/rt_sigreturn、fork/COW及线程调度回归保持。既有完整FP/TLS、降权/映射、vDSO
与计时器回归继续通过。

共享engine库3项、amd64 procfs频率1项在Apple/Linux真机/Windows均通过。
Apple产品workspace check和Linux GNU-target amd64 session check通过。Apple/Linux
WHP专属cfg隔离检查通过。纯页表和Memory未改，复用前阶段已通过结果。
Linux最小musl配置缺C编译器，procfs测试改用既有GNU工具链后在真机通过。

## 应用量化与元数据校正

现有dev Alpine all=20、同一warm profile和存活D-Bus前置检查；WebGL2 12帧/目标
像素/无contextLost/RTX4070SUPER宿主plane均通过，正常关闭exit0。profiler与普通
均--keep-profile；不是之前阶段清prefs的profiler准备口径，不跨口径计算加速倍数。

| 指标 | Phase3C | 初轮仅ISA | 最终ISA+拓扑/频率 |
|---|---:|---:|---:|
| 普通PAGE PASS | 17.072s | 17.577s | 18.319s |
| 普通首次窗口 | 12.309s | 12.311s | 13.305s |
| profiler PAGE PASS | 17.817s | 20.076s | 17.569s |
| profiler PID/跨度 | 87660/28.178s | 74972/30.584s | 91104/27.511s |
| synchronize次/累计 | 142710/2418.647ms | 147339/2694.628ms | 137631/1990.955ms |
| admission次/累计 | 335176/2680.812ms | 337092/2709.122ms | 312392/2279.938ms |
| publish次/累计 | 183693/877.242ms | 194593/1221.661ms | 177904/857.517ms |
| map次/累计 | 16207/326.476ms | 16330/339.092ms | 15865/295.904ms |
| unmap次/累计 | 43029/2471.433ms | 42671/2557.738ms | 41991/2263.858ms |

最终get90741/678.187ms、set457160/1357.894ms。普通首次窗口多约1s，profiler
方向不同；样本存在波动且工作量不同，没有稳定应用墙钟加速结论。3–5s、<100k
缺页等门槛仍未达到。不能把CPU型号识别正确当作跑分完成或性能问题已修复。

初轮Geekbench已识别i7-12700K及SSE3/PCLMUL/SSE4.1/AES，但基础频率仍0Hz，L3
误报25MB×20，故补齐Runtime拓扑和频率接口后重验。最终6.7.1 sysinfo为i7-12700K、
GenuineIntel Family6 Model151 Stepping2、1Processor/20Cores、3.61GHz、单份25MB L3，
不再是0Hz或20份L3。现有CTS/systemd all/auto、20逻辑核、63.7GB；60.180s返回124，
仍只有File Compression，无完整分数。原4核/4096MiB配置逐字段恢复，全部guest停止。
继续Phase4B完整XSAVE/YMM与后续诊断，未通过的Geekbench没有隐藏或记为PASS。

[最终9份源码SHA/日志/CPU描述/应用数据](windows-whpx-scalar-isa-20261209/evidence.zip)。
[首轮ISA已通但元数据未完善的记录](windows-whpx-scalar-isa-20261209/attempt-before-topology.zip)。
正式clean dev安装凭据另补；本阶段量化首先以SHA核对的源码构建完成，stable未替换。

正式安装核验：clean dev `e6a9eb716e29319398750342337968f3033476fc` / Runtime
`2f52cb1958b0a79ced3ca68632f9e5248ce6a94c`，9份源码SHA与Mesa recipe/files一致。
EGL/RTX、60帧Vulkan与timer probe通过，Alpine cpus=all、全部guest停止；stable组件
SHA-256未变。凭据为同目录installed-smoke/components JSON与timer CSV。
