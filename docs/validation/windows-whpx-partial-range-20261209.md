# WHPX Phase 3A · 2026-12-09

基于Windows e5005e5 / Runtime `0c98478d49693667e03fdb309600a2aabd3299c9`，共享Runtime未变。

## 实现

NativeRange用512-bit元数据记录仍由bulk admission安装的叶子。Runtime精确mapping
journal可用、原range仍live且native accounting允许时，仅撤销相交页；未变邻页继续
使用原物理range。Runtime原Store已经在部分VMA存活时保留同一native范围，不需要
为这次优化改内存分配/清零/计费行为。这里依据journal提供的未变VA证明，不单靠Weak。

journal过期/COW、range失效或native关闭时保留完整回退。回退也只撤销本range仍拥有
的mask位：先前的孔洞可能已经由普通Sparse Page填充，不能再次整块清空它的合法PTE。
mask归零才删除range；mapped_bytes按实际bits计数，原缓存页数上限保持保守上界。

无变化synchronize直接返回，前提包括相同space/version、原publication token仍匹配，
且没有应退役的禁用native range。不会只看version而跳过新的joined publication。
所有页表修改/父表退休沿用实际Full-TLB ACK，未改FP/TLS、硬件gate或guest权限责任。

## 验证

Windows release普通/profiler均58 passed /1 ignored；strict clippy通过。
新增真实vCPU用例覆盖：inactive cached root重入，单页discard后读0，另一页RO降权写入
立即Fault，未变邻页713保持同一GPA且没有新增shadow PF，bulk mask由512变510。
再由普通页填充discard孔洞，超过32次journal更新并改变原chunk，确认完整masked
回退仍保留该普通页PTE，邻页内容不丢；最后完整unmap正确Fault。原fork/COW、byte
borrow/waiter、取消/TLB退休、信号XMM/x87/MXCSR/rt_sigreturn、共享epoch发布均通过。

首轮新增fixture只修改CODE chunk后期望DATA range消失；实际DATA stamp未变，正确
复用。校准fixture使DATA chunk也变化后，单项重试通过，再以已构建artifact完成全套。
保留首次失败/重试日志；没有为通过测试撤掉正确的未变chunk保留。
Apple/Linux非Windows WHPX cfg check通过；共享Runtime0c源码未变，复用前阶段
Memory Apple366/Linux353/Windows318通过（各另3 ignored）和产品Apple检查结果。

## Firefox同机量化

既有dev Alpine，cpus=all（20），普通原生窗口，无自动化prefs。两轮WebGL2目标像素/
12帧通过，实际GPU plane RTX4070SUPER，正常关闭exit=0，最终guest已停止。

| 指标 | Phase2B | Phase3A |
|---|---:|---:|
| 普通热启动PAGE PASS | 17.821s | 17.069s |
| 普通首次窗口 | 12.307s | 12.306s |
| profiler PAGE PASS | 23.337s | 23.081s |
| profiler总跨度 | 42.713s | 40.592s |
| synchronize次数 / 累计 | 214046 / 3777.271ms | 181868 / 3314.892ms |
| sync_noop次数 / 累计 | 见原profile | 116056 / 5.866ms |
| sync_write_refresh次数 / 累计 | 214046 / 1340.795ms | 65812 / 1206.974ms |
| admission次数 / 累计 | 610025 / 3499.995ms | 554912 / 3088.436ms |
| publish次数 / 累计 | 293522 / 1333.644ms | 249927 / 1200.771ms |
| map次数 / 累计 | 20551 / 503.694ms | 18565 / 408.451ms |
| unmap次数 / 累计 | 58047 / 4768.789ms | 52377 / 4240.906ms |

最终profiler PID120448。sync_noop现计真正提前返回，旧分类只按space/version相同
记整个函数，因此该分类耗时不当作同口径墙钟比较。同步总量包含提前返回，计数未隐藏。
本轮实际2MiB bulk admission仅12次，不能把Firefox全部shadow缺页归因于bulk退休。
单轮普通约快0.75s、profiler快0.256s，250ms轮询及运行量不同，不宣称稳定倍率或3–5s。
后续仍按顺序做大页、已驻留预映射、容器/publication与现代CPUID/扩展状态。
Geekbench首项在前阶段全核60s仍未完成，尚无新完整分数；本子步骤不重复同一首项诊断。
首次Phase1退出超时根因仍未查明，本轮成功关闭不冒充根因修复。

[两份源码SHA、原始测试/重试日志、完整profiler与Firefox结果](windows-whpx-partial-range-20261209/evidence.zip)。
以上为核对源码SHA后的dev验收，正式clean提交安装凭据另补；无第三套部署，未更新stable。

正式安装核验：clean dev `bf7ea53cef701f531b7dbe973ae4f01f90162906` / Runtime0c98478d；
两份源码SHA与Mesa recipe/files一致，EGL/RTX、60帧Vulkan、timer probe通过。
Alpine cpus=all、全部guest已停止、stable组件SHA-256未变。见installed-smoke/components
JSON与timer CSV。
