# WHPX Phase 3C · 2026-12-09

基于3f3040e / Runtime3f920785，配对Runtime
`2104bc7b2c107db1b8c8210b361642d5a96e7d8d`。

## 发布路径

私有脏标志先relaxed load，已为true时不再store，避免各worker反复写同一缓存行。
原snapshot/join约束下，执行期间该位单调，joined commit清除；未增加RMW或屏障。
Writes在标记私有脏位之后，对words/epochs均空直接返回，新增publish_empty分类。
内部shadow缺页早已由Phase1绕过发布，真实Syscall/Yield/Fault/NativeCall保留出口发布。
同步阶段的发布暂保留：mark_hardware_write_word原接口明确要求before-run元数据
时序，不能在未证明共享provider缓存/代码失效通知等价前删除这项契约。

## 同条件测量

现有dev Alpine、20逻辑核、同一Firefox profile与WebGL2页面，无自动化prefs；
12帧/目标像素/无contextLost/RTX4070SUPER宿主plane均通过，正常关闭exit0。
D-Bus前置检查发现旧测试只看socket存在，重启guest后会遗留拒绝连接的socket。
新脚本先ListNames探活，失败时重启任务专用测试bus，并在计时前确认可用。警告
消失，但启动等待未解决。该改动属于测试准备；两端基线使用同一修正脚本。
此外新profiler两端显式--keep-profile；此前阶段profiler使用默认profile准备，会清理
prefs/sessionstore，而普通计时一直保留profile。新旧累计跨度不得直接当成优化倍率。

| 指标 | f0196e3同条件基线 | 本次源码 |
|---|---:|---:|
| 普通PAGE PASS/首次窗口 | 17.565s/12.051s | 17.072s/12.309s |
| profiler PAGE PASS/首次窗口 | 17.068s/12.056s | 17.817s/12.302s |
| profiler PID/跨度 | 47952/26.576s | 87660/28.178s |
| publish次数/累计 | 181952/890.756ms | 183693/877.242ms |
| publish_empty次数/累计 | 无分类 | 79161/3.433ms |
| synchronize次数/累计 | 143418/2056.867ms | 142710/2418.647ms |
| admission次数/累计 | 315534/2303.596ms | 335176/2680.812ms |
| map次数/累计 | 16376/304.076ms | 16207/326.476ms |
| unmap次数/累计 | 42955/2396.456ms | 43029/2471.433ms |

发布累计下降1.5%，但跨度和工作量不同，普通与profiler墙钟方向也不同；没有稳定
应用加速结论。约43.1%的发布为空集合。<300ms发布/<1.5s同步/<100k缺页/3–5s
目标均未达到。累计项跨worker且可嵌套，不求和凑墙钟目标。

Geekbench6.7.1在现有CTS/systemd临时all/auto条件下，60.149s返回124，仍停在
File Compression，没有完整分数；正常停止并逐字段恢复原4核/4096MiB配置，全部
guest停止。仍需Phase4及进一步诊断，不以单项超时声称已修好Geekbench。

## ETW归因校准

另一次profiler关闭的CPU诊断，PID55660，PAGE18.814s/首次窗口13.048s，22806个
目标进程采样，40个无栈。分段显示启动后约1.5–6.5s仅每500ms约9–30个CPU采样，
存在约5秒低CPU区间，原因未定；不能从总CPU热点推断纯计算导致全部启动延迟。

原serde标签无法用于归因：DbgHelp对80个地址都只返回size=0的公共近邻符号，
全部与对应.pdata unwind函数起点不同，最大偏移95703字节；该Owner visitor标签
甚至出现在worker执行/暂停内存函数的调用者位置。不能据此认定JSON占比或优化
Wayland/WinUI序列化。ScenePixels字段是文件/offset/length元数据，不是JSON像素数组；
Wayland shm里的10秒deadline是测试fixture。此次不改无证据的GUI热路径。

证据只保留目标进程JSON/脚本/日志；原始710934528字节系统ETL及NGENPDB留在真机
私有target目录，没有进入仓库。保留未能证明的假设，不把D-Bus警告消失当等待已修复。

## 验证与安装

内存单元Apple366/Linux原生353/Windows318通过，各3ignored，四项集成1/2/4/1
通过；Apple产品check及Apple/Linux native-code库strict clippy通过。
Windows WHPX release普通/profiler各60passed/1ignored，strict clippy通过。
不含本次改动的纯页表/分配器测试复用Phase3B结果。初始Windows命令误选Unix示例、
Apple clippy未启native-code触发现有unused项，修正目标/生产特性后通过，未改无关实现。

[3份源码SHA、完整回归/对照/过滤ETW/Geekbench结果](windows-whpx-publication-20261209/evidence.zip)。
正式clean dev安装凭据另补；上述首先验证的是SHA核对源码构建，stable未被替换。

正式安装：clean dev `cc5f686ba7492260268d0f7e2d35e139bf256c55` / Runtime
`2104bc7b2c107db1b8c8210b361642d5a96e7d8d`。3份源码SHA、Mesa recipe/files一致；
EGL/RTX、60帧Vulkan、timer probe通过；Alpine cpus=all，全部guest停止，stable组件
SHA-256与既有基线相同。见同目录installed-smoke/components JSON和timer CSV。
