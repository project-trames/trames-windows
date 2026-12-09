# WHPX 有界懒惰回收（2026-12-09）

所有者要求避免释放页面时立即撤销映射和修改属性。本批在AVX正式dev
`16678e10ac6a40a7a56657e1f40c8a4d245eb618`之后单独实现；Runtime保持
`ce1f251410102086be023281a76ed9ccbeb1d939`，不修改Memory/页表/ABI，不建第三套环境。

## 回收策略

原策略保留少量零散warm slot，但arena全空立即释放、超水位逐页撤销后decommit，
在Geekbench多核压缩的15秒区间出现约14.6秒native unmap。现在普通Storage最终释放
只更新既有allocator对象的空闲元数据；页面保持commit和GPA注册，空arena也能留存
并整批复用。重用先清零，无需修改页属性。guest计费仍在原逻辑所有权释放时归还。

每个private/dense缓存最多64MiB空闲committed页（合计128MiB）；dense新arena尚未
使用的committed槽也计入，而非只算已释放页。dirty和commit分开，初始OS零页无需
额外CPU清零。空闲arena的VA/GPA数量另外限制为每pool32个，避免只留少量热页却
无限累积大reservation。

超过64MiB时降到48MiB，形成16MiB滞回。优先选择完整空闲arena批量退役，WHP
unmap和最终MEM_RELEASE都在allocator锁外。仍有压力才按物理连续段合并free slots
的MEM_DECOMMIT，保留source VA/GPA注册；分配时OS demand-zero recommit。
空闲列表LIFO不被压力排序破坏，只排序本轮候选索引。片段操作仅包含已无所有者的
槽，既有allocator对象锁排除其同时重用，不覆盖WHP调用、guest执行或普通访存。
没有新协调器、服务线程、忙等或普通读写屏障。

源VA重新提交无需重新GPA注册：独立公开API探针在20个vCPU上做40轮decommit /
recommit、1600次真实guest读取，正确观察零值和新值，只有初始2次map、清理前0次
unmap。正式Runtime用例再次验证相同条件。原byte gate、COW、旧根/join/FullACK的
storage保留条件没有弱化；未知/已撤销/迁移的owner继续原冷回退，不能伪称premapped。
生产Partition原本就是进程生存期OnceLock<Arc>，idle lease未新增生命周期服务。

## 验证

Windows WHPX release普通/profiler各67 passed、1 ignored，strict clippy通过。
首次clippy指出被新策略替代的retire_page已成为死代码，删除后最终4文件复核通过，
未抑制警告。Apple/Linux WHP cfg隔离及4份修改Rust的fmt/diff检查通过。
Runtime未改，复用上一阶段跨平台execution/kernel/Memory/页表已通过结果。

新/更新回归实际验证：三轮完整512页working set复用，GPA相同、旧A5字节被清零，
没有native map/unmap或lazy_decommit；压力优先撤销完整512页idle arena。2页cache
强制水位时VirtualQuery观察恰好2页commit，其余为reserve，GPA注册不变，重用为零，
live计数立即归还。20个独立真实vCPU在10轮压力后均读到零/713+cycle，旧PTE已在
全20CPU执行monitor ACK后再释放owner；退出缓存的提交确已取消。原撤销/中断gate
回退、fork/COW、降权、信号/YMM、vDSO/计时器和窗口测试继续通过。

## Firefox同口径样本

原Alpine cpus=all=20，warm profile、存活D-Bus，WebGL2 12帧/目标像素/RTX4070SUPER
宿主plane/无contextLost/正常关闭exit0均通过。普通与profiler均不重置prefs。

| 指标 | AVX基线 | lazy |
|---|---:|---:|
| 普通PAGE PASS / 首窗 | 16.073s / 12.315s | 15.804s / 12.295s |
| profiler PAGE PASS / 首窗 | 16.060s / 12.300s | 17.813s / 12.298s |
| profiler PID / 跨度 | 46832 / 25.679s | 111352 / 25.620s |
| map次数/累计 | 11268 / 213.688ms | 11780 / 223.750ms |
| unmap次数/累计 | 35269 / 2194.743ms | 11595 / 190.440ms |
| unmap_retire次数/累计 | 29527 / 2100.297ms | 5842 / 110.286ms |
| unmap_borrow次数/累计 | 5676 / 82.231ms | 5721 / 80.662ms |
| whole range unmap次数/累计 | 44 / 9.826ms | 12 / 0.727ms |
| 即时冷页释放次数/累计 | 36636 / 63.438ms | 0 / 0ms |
| warm页重用次数/累计 | 19718 / 6.379ms | 24075 / 8.557ms |
| warm页归还次数/累计 | 53916 / 4.221ms | 93841 / 55.880ms |

lazy_trim共10次/51.793ms，合并lazy_decommit14735段/48.653ms。碎片空闲段在压力
路径仍会出现单页范围，已移出普通释放热路径；无法声称所有情况都无属性操作。
普通PAGE略改善、profiler更慢，工作量也不同，未声称稳定墙钟加速或已达3秒。
首窗仍约12.3秒，存在其他原因；synchronize142278/1695.881ms、admission326790/
2564.526ms、publish186500/327.001ms。保留host borrow和外部资源即时释放责任，
不能为追求0 unmap破坏同步。

## 全核Geekbench

官方6.7.1、现有CTS/systemd、all=20、memory=auto、无亲和性限制，687.027s完成
单核16项+多核16项，exit0、上传成功。env stop正常返回，未强制终止backend，
原CTS配置逐字段恢复，全部guest停止；上轮900s不完整且stop120s失败的记录仍保留。

| 平台 | 单核 | 多核 | 墙钟 |
|---|---:|---:|---:|
| [Linux AVX2 / WHPX](https://browser.geekbench.com/v6/cpu/19575759) | 1291 | 2978 | 687.027s |
| [同机Windows AVX2](https://browser.geekbench.com/v6/cpu/19572622) | 1907 | 11883 | 305.456s |

宿主复用12月8日已完成样本，未因Runtime改动重复跑宿主；官网两个页面均通过现有
Firefox/CUA实读核对。网页工具和普通HTTP取页403，未以403当作上传失败，也未
触碰claim URL。guest约为宿主单核67.70%、多核25.06%；OS、编译器、ISA检测细节、
profiling与虚拟拓扑不同，比例是端到端结果，不能称为纯WHP指令执行开销。

本轮gb后台跨度699.835s（包含sysinfo/结束管理，非687.027s基准墙钟）；全部工作中
native map14771次/715.079ms、unmap13852次/249.634ms，其中retire32次/1.270ms，
borrow12554次/198.304ms、whole range1246次/51.319ms。即时cold_page_release=0；
lazy_trim2240次/18455.123ms，lazy_decommit5472893段/17329.985ms，17.3秒是整个
32项运行的累计压力回收时间，不能与前轮某15秒区间的14.6秒相混。计数有嵌套和
跨worker并发，不能相加当作墙钟总时间。

仍有14997608次shadow admission、3070790次synchronize（分别累计149752.264ms和
261748.034ms），尚有明显结构开销。Clang多核16680/24491、Ray Tracer20922/30697，
而PDF Renderer多核492/13929、Object Detection649/6492，差异不能用单一CPU倍率
解释。这里只完成懒惰回收与完整跑分门禁，未声称全程序接近原生或Firefox达3秒。

[4份源码SHA、67项回归、公开探针、应用/计数/全核跑分证据](windows-whpx-lazy-reclaim-20261209/evidence.zip)。

正式安装核验：clean dev `36c8791d2070e1de0fc7b0cc07437d6832701252` / Runtime
`ce1f251410102086be023281a76ed9ccbeb1d939`，4份源码SHA与Mesa recipe/files一致。
EGL/RTX4070SUPER 0.466s、Vulkan60帧0.853s、timer probe通过；Alpine cpus=all、
全部guest停止，stable组件SHA-256未变。正式凭据在同目录installed-smoke/components
JSON及installed-guest-timers.csv，复用已验证源码不重复完整CPU/GPU验收。
