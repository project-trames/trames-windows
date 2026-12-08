# WHPX Phase 3B · 2026-12-09

基于38c50b7 / Runtime0c98478d，配对新Runtime `3f920785154586458a27ca079795566dfe9e6e0f`。

## 实现与边界

Runtime通过原uniform private RW/COW/quota证明的2MiB extent，真正安装PS PDE，少
一级PT与512个叶写。局部更改通过新allocator范围接口拆为4KiB；新PT完整初始化后才
替换PDE，保留邻页物理地址、W/U/NX、A/D与cache/PAT。分配失败不留下半张新表。
替换旧PT和空父表仍保留至实际Full-TLB ACK；取消/未进入monitor不能回收。

RO/RX预映射上限512KiB，RW上限64KiB；均只使用原retained_hardware_page证明的
已驻留/已导出字节。最终实现从故障页向两侧连续延展，在首个未保留、权限不同、
owner失效或RW未获write-ready/需要provider-code-epoch发布的页停止。使用原View
逐页权限/EOF证明，无额外IO、byte borrow、resident charge或COW；不引入新的VMA
策略/全局权限层。RW token只查询一次后交给bind_page；可选neighbor失去准入则停止。

三个同步临时集合改成worker复用Vec，sort/dedup后复查唯一页/块；数据不拥有guest RAM。
Writes的点查/遍历表改std HashMap，原epoch/word分组与回收责任保留。pages/chunks
保留BTree有序索引，因为精确journal要做区间查询，改成无序表反而需要全扫描/第二份索引。
没有为照搬容器建议引入重复索引或整体访存锁。未暴露新ISA，现代CPUID/xstate在后续阶段。

## 验证

Windows最终release普通/profiler均60 passed /1 ignored，strict clippy通过。
三平台页表库均10 passed（新增5项），Apple all-targets strict clippy/产品workspace
check通过；Linux原生KVM旧4KiB smoke兼容。共享Memory未变，复用366/353/318（另3ignored）。
真实WHP用例检查PS、局部split、合并退休旧PT、取消时保留、实际ACK后释放；既有partial
madvise/RO、旧root/journal过期Sparse孔洞、fork/COW、byte gates、XMM/x87/MXCSR信号
仍通过。只读预映射由8页扩到96页跨64KiB，只需一次数据缺页；RW8页加已导出的外部
allocation-epoch邻页，迁移者只映射8页RAM+CODE、外部epoch不增加、未驻留页不计费。

## Firefox量化与回退校准

现有dev Alpine，cpus=all（20），无亲和性限制/自动化prefs。每次WebGL2目标像素/
12帧通过，实际宿主plane RTX4070SUPER，正常关闭exit=0。两轮普通/profiler的profile
生命周期与前阶段相同，不建第三套环境，不改stable。

| 指标 | Phase3A | 首轮宽扫描 | 最终连续扫描 |
|---|---:|---:|---:|
| 普通PAGE PASS | 17.069s | 18.054s | 17.307s |
| 普通首次窗口 | 12.306s | 11.788s | 12.044s |
| profiler PAGE PASS | 23.081s | 23.582s | 21.323s |
| profiler跨度 | 40.592s | 43.928s | 38.235s |
| synchronize次/累计 | 181868/3314.892ms | 213550/4037.016ms | 176201/2853.885ms |
| admission次/累计 | 554912/3088.436ms | 351126/4486.755ms | 402086/2998.134ms |
| neighbor安装数 | 见前阶段 | 1235178 | 733382 |
| publish次/累计 | 249927/1200.771ms | 290825/1418.212ms | 240592/1018.249ms |
| map次/累计 | 18565/408.451ms | 20549/509.384ms | 19464/399.991ms |
| unmap次/累计 | 52377/4240.906ms | 58752/4978.692ms | 58809/4642.739ms |

首轮虽然缺页下降，但散布预映射多装了大量叶子，准入成本明显增加，故没有直接发布。
收紧连续性后，neighbor下降40.6%，admission累计从4.487s降到2.998s，保留原始回退证据。
最终PID38152：page_scan55131/1250.868ms、write_refresh61763/1070.602ms，
get136347/1023.396ms、set587993/1838.090ms，2MiB bulk admission11次/0.817ms。

相较Phase3A缺页减少27.5%，同步累计下降13.9%；仍未达到<100k缺页/<1.5s同步或3–5s。
普通热启动慢0.238s，约一次250ms轮询，没有可确认普通应用加速；profiler明显下降也
不能当作稳定墙钟倍率。累计耗时跨worker/可嵌套且工作量不同，不求和或挑单项凑目标。
原始首次窗口约12s的剩余时间尚待分段CPU/IPC诊断；不凭其稳定性直接认定固定等待。
最初Phase1退出超时根因仍未查明；本轮成功关闭不冒充已修复。

[最终6份源码SHA、完整日志/profiler/Firefox结果](windows-whpx-large-pages-20261209/evidence.zip)。
[首轮额外安装导致回退的证据](windows-whpx-large-pages-20261209/attempt-before-contiguous-prefill.zip)。
[Runtime页表实现与三平台/KVM记录](https://github.com/project-trames/trames-runtime/blob/3f920785154586458a27ca079795566dfe9e6e0f/docs/validation/large-user-pages-20261209.md)。
正式clean dev提交安装凭据另补；上述验收首先以源码SHA核对的dev构建完成。

正式安装核验：clean dev `f0196e391a6c768d7b9945d5bd63b641873f8326` / Runtime
`3f920785154586458a27ca079795566dfe9e6e0f`，6份源码SHA与Mesa recipe/files一致。
EGL/RTX、60帧Vulkan、timer probe通过；Alpine cpus=all、全部guest停止，stable组件
SHA-256未变。见installed-smoke/components JSON与timer CSV。
