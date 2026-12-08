# WHPX Phase 1C · 2026-12-09

Runtime协议在mailbox增加mode/address/protocol；只有protocol=1启用条件刷新，旧宿主
默认0仍每次reload CR3。WHPX首次补non-present叶不刷新；修改已有单页用INVLPG；多页、
父表退休、切根与退休根用完整刷新。PCID/PGE未开启。mode由monitor在实际失效后清零。

宿主分离pending/inflight，取消进入不算完成。只在观察到已执行的Full确认后回收退休
页表/根；部分monitor继续执行时保留命令，重新从RESUME开始时合并未确认的请求。
所有页表/根修改前先处理旧确认，防止用较早的确认回收较新的退休页。

WHPX关闭/开启profiler各43通过、1原诊断ignored，strict clippy通过。硬件回归涵盖
RW→RO后立即写触发真实#PF，取消前mode仍为2且退休表保持，重新执行实际Full后才释放；
另验证protocol=0即使不发条件命令也保留原完整刷新。Apple/Linux/Windows共享x86各5项
通过；Linux测试在原PVE节点执行，不声称完整KVM产品验收。Memory源码未改，沿用上阶段
各平台结果。初次编译发现guest u64布局常量与host usize索引不匹配，已显式转换后通过，
记录保留；测试同步逐文件核对哈希且保留未变文件mtime。

现有dev、Alpine、cpus=all、RTX4070SUPER。PID119828 / 47.186s诊断累计数据：

| 事件 | 次数 |
| --- | ---: |
| 不刷新请求 | 724613（93.1%） |
| 单页请求 | 30795（4.0%） |
| 完整请求 | 23038（3.0%） |
| 实际观察到的完整确认 | 19237 |

请求可能取消/重试，不能当完成次数；get/set或run返回也不独立构成确认。
checkpoint+restore=3.778s，map=2.424s，unmap=7.975s；为嵌套、多worker累计，不能相加
当墙钟。profile页面25.320s，普通热启动18.805s，均12帧WebGL数值正确、RTX原生平面、
关闭退出0。此前普通19.055s和成功profile24.816s；样本数量/工作量/缓存可变，未证明
明显墙钟收益，尚未达到3–5s目标。上一阶段的一次profiler关闭超时仍按原记录保留，
本阶段两次正常关闭不等于查明或修复那个偶发问题。

Runtime配对提交af703e1d；未引入新部署、registry、guest或服务线程。
[请求摘要](windows-whpx-tlb-20261209/summary.json)、
[完整证据](windows-whpx-tlb-20261209/evidence.zip)。

配对干净主线36c3a89 / Runtimeaf703e1d已标准安装dev，dirty=false。安装后RTX EGL、
60帧Wayland Vulkan、时钟、cpus=all和源码/Mesa哈希核验通过，guest全部停止；stable
组件哈希保持原值。记录见同目录installed-smoke.json和installed-components.json。
