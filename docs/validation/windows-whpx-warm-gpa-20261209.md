# WHPX Phase 2A · 2026-12-09

基于 Windows `1c0741d` / Runtime `70bebc2741b92ccde9690de4b53afe42ebb1af42`。
Private/Dense 槽位在最后 owner 释放后保留已提交的 GPA 注册，下一次分配以原始指针
清零，省去单页 decommit/commit 与 native unmap/map；不创建 guest 字节 Rust 引用。
每个现有 allocator 最多保留64MiB warm空闲槽位（两类合计128MiB）。整个2MiB arena
空闲后整块撤销/释放；超水位仍使用原64页退役合并批次，不改成逐页 native unmap。
最终槽位与并发分配竞态回退在 allocator 锁外撤销；撤销失败保留 owner/GPA，禁止复用。

活动 frozen View 保留实际 HardwareStorage Arc；映射删除/替换经 Runtime journal 与
持久 chunk stamp 在旧 root 重入前同步，journal 过期有回退。控制页表由旧 Tables/
retired_spaces 保留至实际 Full-TLB ACK。未依据 Weak 过期单独认定所有 shadow 已失效。
Imported owner 仍立即释放；relocation、未完成/失败 host byte gate 不进入 warm pool。
新增 gpa_mapped 状态沿用原 hosts Mutex，只在实际注册成功后成立，不增加生产原子计数。

## 验证

Windows release 普通/profiler 两次均56 passed / 1 ignored；strict clippy通过。
新增原生回归确认：1000次warm复用零native map/unmap并逐次清零，空arena整块一次unmap；
2-slot缓存上限下64个冷页仍合并成一次unmap，冷复用重新map且清零；warm空闲不计live。
活动旧View阻止GPA复用；旧root缓存指向的GPA被新owner实际复用后，原地址仍正确缺页，
分别覆盖正常journal和40次更新后的journal过期；撤销/relocation/异常gate不会误报premapped。
原COW/fork、1/20核真实ELF信号XMM/x87/MXCSR/rt_sigreturn、TLB退役回归仍通过。

Apple/Linux WHPX非Windows cfg检查通过；共享Runtime源码和pin未变，复用已验证的
Memory Apple364/Linux350/Windows315通过（另3 ignored）与跨平台worker79通过结果。
未因日志/文档调整重复完整验收。

## 同机 Firefox

既有dev Alpine，cpus=all（20），普通可见原生窗口，无自动化prefs；两轮WebGL2
12帧/目标像素通过，实际宿主plane为RTX4070SUPER，正常关闭exit=0，wrapper停止guest。

| 指标 | Phase 1D最终 | Phase 2A |
|---|---:|---:|
| 普通热启动PAGE PASS | 18.302s | 17.063s |
| 普通首次窗口 | 13.039s | 12.303s |
| profiler PAGE PASS | 25.315s | 23.413s |
| profiler总跨度 | 51.167s | 41.372s |
| map次数 / 累计 | 61631 / 2970.695ms | 20591 / 538.560ms |
| unmap次数 / 累计 | 106359 / 9020.755ms | 57012 / 4558.396ms |
| synchronize次数 / 累计 | 208486 / 3958.611ms | 182140 / 3570.657ms |
| admission次数 / 累计 | 607344 / 7609.107ms | 561748 / 3266.623ms |
| warm复用 | 无 | 37168 / 13.007ms |

最终profiler PID42200。余下unmap分类：borrow7487/125.973ms，retire49444/4416.459ms，
range_drop61/15.662ms。map分类：borrow_restore7487/125.657ms，Imported11633/285.563ms，
cold_reuse1238/104.802ms，range_new214/27.656ms（分类含包装开销，不强求与API严格相加）。

map次数下降66.6%，unmap下降46.4%；两项累计native耗时合计从11.991s降到5.097s。
profiler有明显扰动，累计时间跨worker/可嵌套、运行跨度不同，不能当作墙钟收益相加。
普通热启动单轮快约1.24s；250ms轮询、无统计置信区间，不宣称稳定倍率。
仍未达到Phase2的<5000次或3–5s目标。已确认Imported本身11633次，不通过延迟外部
GPU owner回收来凑门槛；后续继续审计实际borrow路径和局部range退役。

计划指向hardware_shared.rs约501行的read/write现在属于测试fixture，生产SharedPage
copy_read/copy_write已经走raw_lock；不会修改fixture冒充生产借用优化。Phase2B尚未
实施。Phase1A/B首次退出超时仍是未查明遗留，本轮正常关闭不能宣称根因已修复。

[源码SHA-256、测试/构建日志、完整profiler、Firefox JSON和脚本](windows-whpx-warm-gpa-20261209/evidence.zip)。
以上为核对5份源码SHA后的dev构建测试；正式clean提交安装将在独立凭据补充。
只使用既有dev数据，stable未更新，无第三套部署/registry。

正式安装核验：clean dev `03d5e46d388bf535b396d9860b96cc81c16196b8` / Runtime70，
5份源码SHA与Mesa recipe/files相符；EGL/RTX、60帧Vulkan、timer probe通过。
cpus=all、全部guest已停止，stable组件SHA-256未变。见installed-smoke/components与timer CSV。
