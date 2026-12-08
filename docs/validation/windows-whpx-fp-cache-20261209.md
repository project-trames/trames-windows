# WHPX Phase 1D Step 1 · 2026-12-09

基于 Phase 1C `36c3a89` / Runtime `af703e1d`，只缓存停止 vCPU 的寄存器写回；
尚未实现 Step 2 懒惰读取。现有 dev、Alpine `alpine-native`、cpus=all（20）；不创建
第三套部署或 registry。稳定版未参与构建/运行。

## 实现与边界

完整 checkpoint 后缓存实际 FP、FS/GS selector/base、CR2；恢复时只提交变化字段。
进入 guest 或任何显式寄存器写入先撤销缓存，不按任务地址/ID 猜测相等。认证的
不可变 CPL0 OUT 证明 resume 栈和 DF 已就绪，省去 CS/SS/RSP/RFLAGS 重置；不假定
异常入口 SS=16 或 RFLAGS=2。冷启动、显式改写及不完整捕获保留完整恢复。

FS/GS 隐藏 limit/attributes 可被 WHP 规范化；本产品的既有 LP64 模式只比较
selector/base。依据 [Intel SDM 3A §3.4.4](https://www.intel.co.uk/content/dam/www/public/us/en/documents/manuals/64-ia-32-architectures-software-developer-vol-3a-part-1-manual.pdf#page=97)：
64 位 FS/GS 访存使用 base，不做 limit/attribute 检查。没有开放兼容模式或放宽
原有 restorable 校验。公开 CPU 状态仍完整，所有对外 handoff 仍读取 FP/TLS。

## 验证

Windows release 单测 44 passed / 1 ignored；profiler 开/关分别通过，strict clippy
通过（vendor smoltcp 既有 warning 保留）。新增交替任务 FP/TLS、显式 FS 写入后
撤销缓存测试。复用同次原生套件的 x87/XMM/MXCSR、信号、fork/COW、取消和多核
回归；Apple/Linux cfg cargo check 通过。共享 Runtime 未变，复用 Phase 1C 的
三平台 x86_64 测试，不重复跑不相关 Memory/网络/CTS 全套。

1000 次热 syscall：get=1000、set=1000，读取 32000 个寄存器，写入 **1000** 个
（之前 34000）。普通模式 set=0.099ms、总用时=10.351ms；旧热路径总用时约
15.95ms，硬件计时存在波动。单次严格断言只写 RIP；完整读取尚待 Step 2。

## Firefox 对照

普通 Firefox、原生可见窗口、RTX 4070 SUPER GPU plane、WebGL2 12 帧像素验证，
两种模式均正常 WM_CLOSE、CLI exit=0。页面暴露的 GTX 980 文本是隐私 renderer
字符串，设备证据来自宿主 GPU plane，不据此误判显卡。

| 指标 | Phase 1C | Step 1 |
|---|---:|---:|
| 普通热启动 PAGE PASS | 18.805s | 18.565s |
| profiler PAGE PASS | 25.320s | 24.832s |
| profiler 运行总跨度 | 47.186s | 47.803s |
| restore 次数 / 累计 | 197311 / 1976.489ms | 215346 / 648.239ms |
| restore 均耗 | 10.017µs | 3.010µs |
| checkpoint 累计 | 1801.937ms | 2054.594ms |
| get / set 次数 | 见 Phase 1C 证据 | 870974 / 821134 |
| map / unmap 累计 | 2424.111 / 7975.130ms | 2693.879 / 7612.186ms |

restore 均耗减少约70%；整体墙钟差距不足以证明稳定加速。累计 API 时间有嵌套且
跨 worker，不能相加当作墙钟。profiler 会明显扰动运行；普通模式才是用户时间。
内部分页仍保留三个事件寄存器检查，未宣称实现 0-get；Phase 1 的全部验收指标
尚未达到。Phase 1A/B 首轮 profiler 的退出超时仍保留为未查明记录；本轮两次
关闭通过不能单独证明该问题已修复。

[原始证据、源码 SHA-256、脚本和 profiler](windows-whpx-fp-cache-20261209/evidence.zip)。

安装：本次先以已核对三文件 SHA-256 的开发构建验收，再以正式提交元数据安装；
最终 clean-dev 核验另行记录，避免把脏工作树测试冒充已提交制品。

正式安装核验：clean dev `4638f2a71a3c9ec3455564dff9e9801a722914a9` / Runtime
`af703e1d405289873cf142a01b38505c7b05030b`；EGL 为 RTX 4070 SUPER zink，60 帧
Vulkan 与 guest timer probe 通过，cpus=all、所有环境已停止、stable 组件 SHA-256
与原基线一致。见本目录 installed-smoke/components JSON 与 timer CSV。
