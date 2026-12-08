# WHPX Phase 1A/1B · 2026-12-09

按方案先落地门铃续点去重、内部shadow缺页续跑。未包含条件TLB刷新、同任务懒惰FP
物化、现代CPUID/AVX或后续映射优化，不宣称整个Phase1或3–5秒目标已完成。
Runtime pin保持036dc533；四个改动文件均为Windows专用代码/测试。

认证OUT后保存续点，普通restore一次性设置RIP；不再提前额外set。公开Machine.run
不经restore继续时仍完成原OUT；异常OUT后直接run仍走原终止HLT，不重复执行故障指令。
checkpoint从认证门铃/捕获位置判断异常来源，省去读取RIP。

内部用户#PF保留vector/error/address，复用原Memory权限、COW、quota、字节租约与导出
边界。成功重试跳过FP/TLS capture/restore以及重复发布、未变版本的synchronize；交回
Runtime、时间片到期或错误时完整物化并发布。批量退役只覆盖统一私有RW页，其发布仍是
VM dirty位；provider/code成员保持冻结View中的原有检查关系。

monitor只保证DF清零，不能假定RFLAGS=2；IRET从mailbox恢复用户flags。续跑还必须恢复
Linux逻辑异常字段和CR2：真实实现每次用一个WHP set写RIP+CR2两个寄存器，而非方案中
单RIP，否则内部shadow地址会泄漏到后续syscall/信号状态。

[WHP退出结构](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/whvexitcontextdatatypes)
没有明确给出PendingEvent/NmiMasked的完整证明；实现保留三项事件寄存器的短get。
因此本次不宣称内部缺页0次get，也没有达到方案get<50k的最终门槛。

## 验证

profiler关闭/开启各40通过、1原计时诊断ignored，strict clippy通过。
单独运行2ms截止时间诊断：中位2.007ms，P95=2.502ms，max=2.600ms。
1000次热syscall为1000get、1000set（之前1000get、2000set）；读取32000、写入34000
寄存器。FP写回缓存尚未接入。新增回归验证直接run续点、几十次缺页后SSE/x87与FS/GS
保留、真实只读写故障PC、逻辑异常字段不泄漏，并约束每个内部缺页只查询3项事件状态、
写2项续跑状态。首轮回归捕获了逻辑异常泄漏，已修复后全量重编译通过，首轮日志保留。
Apple/Linux的WHPX cfg构建通过；未改Runtime的Memory/x86结果沿用上一阶段。

同机现有dev、Alpine cpus=all、GPU组件不变；不创建第三个部署或guest。
成功profile对照：旧路径PID93004 / 45.753s，优化PID61228 / 45.490s。

| 累计指标 | 旧次数 / ms | 新次数 / ms |
| --- | ---: | ---: |
| get | 758809 / 5329.022 | 796619 / 3789.340 |
| set | 1410905 / 5287.390 | 748101 / 3735.383 |
| checkpoint | 712507 / 5578.780 | 188292 / 1723.616 |
| restore | 712581 / 5492.965 | 188366 / 1886.964 |
| publish | 771878 / 2546.554 | 253600 / 1378.730 |
| synchronize | 708999 / 3214.864 | 183918 / 3370.073 |
| admission | 534407 / 4555.105 | 554476 / 5205.359 |
| map | 52535 / 1860.958 | 57369 / 2329.772 |
| unmap | 104024 / 6854.290 | 96300 / 7013.234 |

checkpoint+restore累计11.072s降到3.611s，set调用减少47%。以上时间跨worker且嵌套，
不能相加当墙钟。仍有大量真实GPA撤销/重新映射与shadow缺页，启动没有数量级改善。
普通热启动20.810s→19.055s，单组且缓存/温度可变，不作统计性收益保证。
成功profiler复测旧路径25.065s、新24.816s，均12帧WebGL正确、RTX4070SUPER平面呈现、
关闭退出0。旧复测使用此前已验收的同源码热路径构建产物，记录实际哈希；finally恢复
当前优化CLI，不声称该产物字节等同于产品2ad29e1最终构建。

首个优化profiler样本页面24.316s通过，但关闭等待超150s，最终由harness停止guest，
不算通过/完整性能样本。保留native栈、guest进程、stderr、profile和before/state记录。
现场有IndexedDB线程及宿主事件等待，不能仅凭折叠符号归因GPU/serde或断言缺页死循环。
普通复测和加窗口现场的profiler复测正常关闭，旧路径对照也正常；该单次超时原因尚未
确定，仍作为未解决验证限制，未用调整等待阈值/关闭强杀替代正常验收。

[完整原始证据](windows-whpx-phase1ab-20261209/evidence.zip)。

干净主线产品bee56eb / Runtime036dc533已按标准脚本安装dev，dirty=false。
安装后RTX EGL、60帧Wayland Vulkan、时钟探针、cpus=all检查通过，所有dev guest停止；
stable组件哈希与原基线一致。详见同目录installed-smoke.json及installed-components.json。
