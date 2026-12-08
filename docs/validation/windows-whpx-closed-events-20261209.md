# WHPX Phase 1B 事件快路径补全 · 2026-12-09

基于 `4638f2a`（安装凭据 `b2df5a7`）/ Runtime `af703e1d`。本次只改 Windows
WHPX 事件检查；Runtime 源码/pin 未变，后续懒惰状态接口仍在开发，不包含于此提交。

## 为什么现在可以省掉 get3

[Microsoft exit context 定义](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/whvexitcontextdatatypes)
只提供 InterruptionPending/InterruptShadow 等位，不能单独证明 PendingEvent 和
NmiMasked 为零。本次补上封闭来源不变量：首次完整读取必须验证三个事件寄存器
均为空；Api 不暴露 RequestInterrupt，Partition 未配置 LAPIC/SynIC/设备/NMI
注入者；唯一宿主寄存器写入口 Machine::set 在任何事件寄存器写入前撤销该不变量。
clock 的原始 API 写入只用于另一个未发布 bootstrap vCPU；取消仅中断宿主执行。

在这个不变量成立时，只有来自不可变 RX monitor 的认证 CPL0 标量 OUT、精确的
long-mode execution profile（CR0.AM 可有可无）、无 DebugActive/interruption/
shadow/未知位且 TF/DF 已清，才重新建立停止状态证明。此时同步异常已经经过
monitor，用户态不能修改私有 monitor/GDT/IDT，也不能自行注入 NMI。未知条件
保留完整 get3 回退。未来添加任何注入来源必须撤销/替换该证明，不能直接复用。

[Microsoft TLFS 中的 PendingEvent](https://learn.microsoft.com/en-us/virtualization/hyper-v-on-windows/tlfs/datatypes/hv-x64-pending-event)
与 [interrupt register 定义](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/whvvirtualprocessordatatypes)
用于核对边界；本实现没有把 exit flags 误当成这些完整寄存器。

## 验证

物理 Windows release：45 passed / 1 ignored，profiler 开/关各通过，strict clippy
通过。新增 NmiMasked=1 时恢复被拒绝、清零后完整检查重新成立；显式事件寄存器
写入撤销证明；未知/保留 exit 位、debug、pending、shadow、TF/DF 均拒绝快路径。
64 个 RO 冷页含 FP/TLS 与真实权限故障用例现在读取总数 <=40 个寄存器（仅初始化
和最终 handoff），不再按缺页重复 get3。未移除真实故障、信号或取消的完整捕获。
共享 Runtime/跨平台 cfg 路径未变，复用前阶段已通过的 Apple/Linux 检查和 x86_64
验证；无额外完整图形/网络/Memory 验收。

## Firefox 同机对照

现有 dev Alpine、cpus=all（20），普通 Firefox 原生窗口，无自动化 prefs。两轮
WebGL2 12 帧及目标像素通过，宿主 GPU plane 为 RTX 4070 SUPER，WM_CLOSE、CLI
exit=0，最终停止 guest；没有把退出 timeout 当作通过。

| 指标 | 写回缓存阶段 | 本次 |
|---|---:|---:|
| 普通热启动 PAGE PASS | 18.565s | 18.317s |
| profiler PAGE PASS | 24.832s | 24.582s |
| profiler 总跨度 | 47.803s | 45.271s |
| get 次数 / 累计 | 870974 / 4244.761ms | 251431 / 1898.635ms |
| set 次数 / 累计 | 821134 / 2607.391ms | 768085 / 2622.828ms |
| checkpoint 次数 / 累计 | 215328 / 2054.594ms | 199085 / 1899.459ms |
| restore 次数 / 累计 | 215346 / 648.239ms | 199097 / 593.909ms |
| admission 次数 / 累计 | 599318 / 5819.414ms | 562463 / 5148.342ms |
| map / unmap 累计 | 2693.879 / 7612.186ms | 2272.158 / 6929.313ms |

get 次数减少约71%，累计耗时减少约55%。运行工作量/退出数量有波动，普通墙钟
差距很小，不作稳定提速结论。累计时间嵌套且跨 worker，不能求和充当墙钟。
内部 PF 仍写 RIP+CR2 两个寄存器，以保留 Linux logical-fault metadata；没有为
满足计划中的单寄存器比例而丢掉 CR2。普通 syscall 仍完整读取 FP/TLS，Step 2
懒惰读取未在此阶段宣称完成；Phase 1 的全部量化门槛尚未达到。

Phase 1A/B 首轮 profiler 的退出超时仍是未查明遗留；后续成功关闭不等于已修复。
[原始证据、脚本、源码 SHA-256 与 profiler](windows-whpx-closed-events-20261209/evidence.zip)。

正式安装核验：clean dev `511633cbc88fac2afa62eb70510e385d4a7e90ed` / Runtime
`af703e1d405289873cf142a01b38505c7b05030b`，EGL/RTX、60 帧 Vulkan、timer probe
通过；20 逻辑核、所有 guest 已停止、stable 哈希未变。见 installed-smoke/components
JSON 与 timer CSV。后续懒惰 FP/TLS 开发改动不包含在这些安装结果中。
