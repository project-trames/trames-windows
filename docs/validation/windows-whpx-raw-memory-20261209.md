# WHPX Phase 2B · 2026-12-09

基于warm-GPA `03d5e46`（安装凭据47e19fb），配对Runtime `0c98478d49693667e03fdb309600a2aabd3299c9`。
amd64 raw copy新增64字节SSE2循环；硬件View的具名1/2/4/8字节AtomicOp使用原region
ownership与LOCK CMPXCHG，不再仅为这些算子进入native host-byte gate。
16字节可选ISA、opaque一次性回调、Rust切片、软件exclusive reservation、DMA、
relocation及cold export保持原借用，不扩展任何权限、访存范围或guest执行模式。
生产SharedPage read/write/snapshot本已raw；计划指定的约501行属于测试fixture，未伪改。

## 验证

三平台Memory全量库单测：Apple366、Linux原生353、Windows release318，均另3 ignored；
Apple产品workspace check，Apple/Linux native-code库strict clippy通过。
Windows WHPX release普通/profiler均57 passed /1 ignored，strict clippy通过。
新增真实vCPU LOCK ADD与宿主Typed Add各20000次，最后40000；热映射期间实际native
map/unmap调用增量均0。vCPU保持原宿主线程归属，不因测试移到其他线程。
真实ELF信号XMM/x87/MXCSR/rt_sigreturn、fork/COW、借用waiter/TLB退役回归仍通过。
新增保护页、失败CAS、readonly/未映射地址、原生竞争/无host-borrow用例见Runtime记录。

Windows初次库测试命令触发既有Unix-only examples编译失败，改为明确--lib范围；
并发fixture初稿违反Executor的非Send线程归属，由编译器拒绝后修正，未改生产Send约束。
最终源码SHA与上述全绿结果一致；Memory未变时未因fixture修正重跑已通过的318项。

同机旧/新raw copy固定128MiB、4轮交错顺序，source+1/destination+3，-O/x86-64：
64B、256B、4KiB、64KiB中位数分别快1.997×、1.094×、1.792×、1.259×。
这是重复cache工作量的单函数结果，不代替应用墙钟，也未限制guest全局核心。

## Firefox量化

既有dev Alpine、cpus=all（20）、普通可见窗口、无自动化prefs。两轮WebGL2目标像素/
12帧通过，宿主实际plane RTX4070SUPER；两轮正常关闭exit=0。

| 指标 | Phase2A | Phase2B |
|---|---:|---:|
| 普通热启动PAGE PASS | 17.063s | 17.821s |
| 普通首次窗口 | 12.303s | 12.307s |
| profiler PAGE PASS | 23.413s | 23.337s |
| profiler跨度 | 41.372s | 42.713s |
| map次数 / 累计 | 20591 / 538.560ms | 20551 / 503.694ms |
| unmap次数 / 累计 | 57012 / 4558.396ms | 58047 / 4768.789ms |
| borrow unmap次数 / 累计 | 7487 / 125.973ms | 7544 / 112.405ms |
| Imported map次数 | 11633 | 11642 |
| synchronize次数 / 累计 | 182140 / 3570.657ms | 214046 / 3777.271ms |
| admission次数 / 累计 | 561748 / 3266.623ms | 610025 / 3499.995ms |
| publish次数 / 累计 | 251998 / 1261.452ms | 293522 / 1333.644ms |

最终profiler PID30676。具名算子优化的正确性和bulk吞吐有独立证据，但本轮Firefox没有
可确认应用加速；普通PAGE单轮慢0.758s，profiler差0.076s，250ms轮询/运行量波动下不
归因为确定回退或宣称重大收益。borrow只占新unmap累计约2.4%，不再是主要耗时来源。
仍未达到<5000map/unmap或3–5s目标；Imported自身超过1.16万，保持外部owner立即释放。
下一阶段按顺序处理局部range退休、shadow缺页与synchronize。最初退出超时遗留仍未查明。

[源码SHA、Windows完整日志/计数与Firefox结果、拷贝对照源码](windows-whpx-raw-memory-20261209/evidence.zip)。
[共享Runtime三平台记录](https://github.com/project-trames/trames-runtime/blob/0c98478d49693667e03fdb309600a2aabd3299c9/docs/validation/raw-hardware-transfers-20261209.md)。
正式clean dev安装核验另补；以上是经6份源码SHA核对的dev验收，无第三套部署，未更新stable。

Geekbench 6.7.1额外首项诊断：既有CTS/systemd、cpus=all（guest实际20）、memory=auto。
60.057s到期由guest timeout退出124，只观察到File Compression，未完成首项，无完整分数。
未据此宣称Geekbench已恢复；按计划继续映射/CPUID/扩展状态阶段。CTS正常停止且原4核/
4096MiB配置逐字段恢复，全部guest停止，无强制backend终止。原始JSON/脚本在证据包内。

正式安装核验：clean dev `52aa92e6fc51e30c65a53d534949c19fef8cbe85` / Runtime
`0c98478d49693667e03fdb309600a2aabd3299c9`；6份源码SHA与Mesa recipe/files一致。
EGL/RTX、60帧Vulkan、timer probe通过；Alpine cpus=all、全部guest已停止，stable组件
SHA-256未变。见installed-smoke/components JSON与timer CSV。
