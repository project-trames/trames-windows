# WHPX Phase 1D Step 2 · 2026-12-09

基于事件快路径 `511633c`（安装凭据 `9f511c5`），接入共享 Runtime
`70bebc2741b92ccde9690de4b53afe42ebb1af42`。在明确的 worker 批次内保留 live
FP/TLS，不改变原有公开 CPU 执行方法的完整状态保证。

## 实现边界

Runtime 新增 run_scheduled_deferred 与 materialize_execution_state；其他后端
默认使用原 scheduled entry/no-op。WHPX 仅在同一 engine、同一 bounded assignment
的明确 GPR-only syscall allowlist 上从 MAILBOX 读取整数状态，无寄存器 get；
恢复只写 RIP，不覆盖仍在 vCPU 中的 FP/TLS。按完整 byte-bank/selector-base 值
检测宿主替换，先物化再保留被替换的字段；部分 FP 编辑必须先物化，完整 FP bank
替换按完整值处理。

一次分配的 engine identity 拒绝错 worker；没有用 Cpu/state 指针充当任务身份，
也没有每指令原子计数、服务线程或新的内存串行化。原公开 run、run_parallel、
run_scheduled、run_quiesced 仍补齐状态。显式 lease 未补齐时 whole-state getter/
clone/TLS setter fail-fast，避免旧 FP 悄悄进入信号帧或另一个核。

在 trace snapshot 实际执行的闭包中同步，覆盖并发 ptrace attach；在状态替换、
信号投递/恢复、arch_prctl、sigreturn、worker assignment 结束（包括 panic）补齐。
真实异常、wait/park、Yield、NativeCall、unknown/context syscall 均完整 handoff。
RAX 等 Runtime 完成的整数结果和 logical-fault metadata 不被物化覆盖。内部 PF
继续写 RIP+CR2，保留既有异常语义。

## 验证

- Windows release 51 passed / 1 ignored，profiler 开/关、strict clippy 均通过。
- 真实 ELF 的 1/20-core Runtime：信号帧直接检查 guest 刚写入的 XMM0/XMM15/
  x87/MXCSR，handler 改写这些寄存器后 rt_sigreturn 恢复；fork 父子再次检查 FP。
  该 fixture 在最终普通模式/profiler 性能结果之后增强，只修改测试输入与 CPU
  case 数量，未修改生产执行代码，故复用原性能结果。
- 冷页/真实降权故障、FP/TLS、错 worker、未同步 clone、宿主 bank/TLS 替换、
  0 budget、取消、跨 vCPU 迁移等原生回归通过。显式 FS 描述符加载后 arch_prctl
  走完整捕获，TLS 值来自实际硬件，不按旧 task snapshot 猜测。
- Apple：session 默认/guest-amd64 check、产品 workspace check；worker conformance
  79 passed / 2 ignored。Linux 原生 root@pve.lan 同一 worker conformance 79/2，
  Linux GNU guest-amd64 cfg check 通过。该 Linux conformance 使用既有 AArch64
  interpreter，不冒充 KVM amd64 或 WHPX Linux 运行测试。
- 初次 musl check 缺少 C 交叉编译器，改用已有 GNU sysroot/toolchain 成功；未改
  产品依赖、未安装节点工具链。Native 最初修复测试 trait import 与固定 nightly
  Atomic API 名称；未出现真实 FP 状态断言失败。

1000 次显式同 worker syscall：get=0、set=1000、写寄存器=1000，普通4.100ms，
profiler5.098ms。原公开完整状态方法仍 get=1000/32000寄存器、set=1000/1000寄存器，
普通10.787ms。两种状态契约分别测试；未为计数删掉公开方法的完整快照。

## Firefox 同机量化

现有 dev Alpine、cpus=all（20）、普通可见原生窗口，无自动化 prefs；WebGL2
12 帧目标像素通过，宿主 plane 确认为 RTX 4070 SUPER，两轮正常关闭 exit=0。

| 指标 | 事件快路径 | 最终完整计时 |
|---|---:|---:|
| 普通热启动 PAGE PASS | 18.317s | 18.302s |
| profiler PAGE PASS | 24.582s | 25.315s |
| profiler 总跨度 | 45.271s | 51.167s |
| get 次数 / 累计 | 251431 / 1898.635ms | 172303 / 1355.405ms |
| set 次数 / 累计 | 768085 / 2622.828ms | 828552 / 2893.248ms |
| 完整 checkpoint 次数 / 累计 | 199085 / 1899.459ms | 115902 / 1288.674ms |
| 全部 restore 次数 / 累计 | 199097 / 593.909ms | 213928 / 652.131ms |
| 其中 live restore | 无 | 98025 / 43.669ms |
| GPR-only MAILBOX capture | 无 | 165148 / 16.377ms |
| 物化次数 / 累计 | 无 | 67133 / 791.862ms |
| 其他完整 handoff | 见 checkpoint | 48769 / 540.223ms |
| map / unmap 累计 | 2272.158 / 6929.313ms | 2970.695 / 9020.755ms |

checkpoint+restore 总量约 **1.941s**（之前2.493s）；GPR-only capture16.377ms
另列。物化/handoff 时间已包含 checkpoint，不额外相加。首次试验发现 live restore
尚未记入原 restore 总计，随后补齐，并增加 materialize/full_handoff 等分类重新
采样；保留首次证据，不用旧口径宣称达标。

get API 总数仍为17.2万次，未达到计划<5万：6.7万次来自必须交还执行槽/整体访问的
物化，4.9万次来自其余完整 handoff，另有取消/位置/事件读取。内部 PF 仍需两寄存器
恢复，因此也不宣称95%单寄存器目标已达成。不通过保留阻塞 worker、迁移陈旧状态或
改计数口径来凑数字。等待/切换的安全物化保留，后续按计划减少映射/缺页开销。

窗口/title 观察按250ms轮询；首轮普通18.067s与最终18.302s相差约一次轮询，不是
重大回退或稳定加速的证据。profiler 扰动明显，累计时间嵌套且跨 worker，不求和作
墙钟；本阶段尚未实现3–5s目标。本轮unmap仍约9.0s累计，是后续主要优化对象。
Phase 1A/B 最初的退出超时仍保留为未查明遗留；本轮多次关闭成功不冒充已修复。

[最终原始证据、13份源码 SHA-256、脚本和 profiler](windows-whpx-deferred-fp-20261209/evidence.zip)。
[完整计时补齐前的首轮数据](windows-whpx-deferred-fp-20261209/attempt-before-complete-counters.zip)。
[共享 Runtime 跨平台记录](https://github.com/project-trames/trames-runtime/blob/70bebc2741b92ccde9690de4b53afe42ebb1af42/docs/validation/worker-deferred-state-20261209.md)。

正式提交 clean-dev 安装来源/稳定版哈希核验将在独立安装凭据中记录；这些运行首先
以经 SHA-256 核对的 dev 构建验收，不把 dirty 元数据冒充已提交制品。未建第三套
部署、TRAMES_HOME 或 registry，未修改 stable。

正式安装核验完成：clean dev `9b012b318711dfa422dcc79a0ee6eb657fb5a6c8` / Runtime
`70bebc2741b92ccde9690de4b53afe42ebb1af42`；13份源码与Mesa recipe/files哈希一致，
EGL/RTX、60帧Vulkan、timer probe通过；cpus=all、全部guest已停止、stable组件
SHA-256未变。见 installed-smoke/components JSON 与 timer CSV。
