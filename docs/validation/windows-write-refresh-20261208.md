# WHPX 写令牌刷新 · 2026-12-08

在性能方案 Phase 0 的细分结果后，按所有者要求先修复写入令牌刷新热点。
这项改动不代表方案 Phase 1–4 或 Firefox 3–5 s 目标已经完成。

Runtime 增加独立的发布成员版本：完整 Snapshot 创建新身份，原地 frame 增删推进
代数，纯数据提交保留版本；不持有 Snapshot/guest RAM 引用，不影响 Arc::get_mut，
不增加访存锁或逐指令原子。WHPX 保留原来的映射/COW/权限校验，只有发布成员版本
改变时才全量刷新保留的 provider/code 令牌。Writes::replace 更新检查后的令牌时，
若 epoch 与 dirty-word 成员相同，则保留现有分组，避免重复移除和重建三棵树。
原有写入发布时机不变。

同一实机、现有 dev、Alpine、cpus=all；没有第三个安装、registry 或 guest。
以下是 profiler 累计 worker 时间，可以重叠或嵌套，不能相加或当作墙钟收益。
前样本 PID24992 / 105.398 s，后样本 PID79596 / 113.777 s。

| 指标 | Phase 0 次数 / ms | 优化后次数 / ms |
| --- | ---: | ---: |
| synchronize | 724583 / 19744.299 | 856970 / 9092.713 |
| sync_write_refresh | 724583 / 14355.555 | 856970 / 3456.662 |
| sync_page_scan | 61390 / 1889.339 | 68815 / 2533.503 |
| publish | 795123 / 4114.667 | 939411 / 7120.788 |
| map | 62241 / 5132.218 | 66351 / 6611.113 |
| unmap | 106860 / 12870.746 | 119654 / 16621.696 |

写令牌刷新累计时间下降75.9%，每次 synchronize 所计入的刷新时间从19.81 us降至
4.03 us。其他阶段尚未优化；不同样本工作量与宿主负载有差异。

带 profiler 的 Firefox 页面 PASS=58.763 s、首窗25.613 s、退出0，触发原有关闭等待
诊断。普通首次=48.188 s，热启动=38.115 s，均12帧WebGL2数值通过、RTX4070SUPER
原生GPU平面呈现、窗口正常关闭退出0。这一组墙钟没有优于旧vDSO普通热启动29.588 s，
不宣称整体启动收益。同期短时采样发现宿主FlightSimulator2024约占37%总CPU；保留
该应用运行，另做同机A/B，不能将此前空闲基线与本次共负载结果直接作因果比较。

关闭/开启profiler的WHPX回归均38通过、1原计时诊断ignored；strict clippy通过。
新增测试重复替换10000次而不重建成员组，同时验证epoch替换与移除；扩展的真机测试
确认32次数据提交不增加写令牌查询，共享provider发布仍推进，撤销写权限后停止发布。
Windows Memory315通过/3ignored、x86 5通过。Apple Memory364通过/3ignored、x86 5通过；Linux Memory350通过/3ignored、x86 5通过。
Linux最初的一项硬件注册fixture失败在原Runtime d503645c同样复现，补齐原本缺失的
prepare_hardware后保留全部退役断言并通过。生产native-buffer行为没有改变。

源码归档保留的跨主机mtime曾导致Cargo复用旧测试产物；最终WHPX验证强制更新本机
源码mtime后重编译，并保存SHA-256身份。早期测试构造/旧产物失败不作为最终结果。

[采样摘要](windows-write-refresh-20261208/summary.json)、
[原始验收证据](windows-write-refresh-20261208/evidence.zip)。

## 同机 A/B

两侧均使用同一 workspace 构建参数、相同当前 Runtime（包括发布版本字段），只将
engine.rs / writes.rs 热路径切回 e42d0c0 对照。GUI、GPU DLL、guest、cpus=all不变，
只切换现有dev的CLI，finally核验恢复优化CLI哈希；没有另外部署环境。
基线曾误用单CLI构建参数，已在测量前取消并改成与dev相同的workspace参数。

| 当前共负载下普通 Firefox | 旧刷新路径 | 优化路径 |
| --- | ---: | ---: |
| 首次 PASS | 57.724 s | 46.576 s |
| 热启动 PASS | 52.715 s | 52.236 s |

四次均12帧WebGL通过、RTX原生平面、窗口正常关闭、退出0。测量顺序为旧路径两次再
优化路径两次，不是随机/多轮统计实验。两组前3秒采样分别看到FlightSimulator约28.0%
和23.6%总CPU，且后台负载可变；因此不把首次差值当作确定收益，热启动也未见明显
改善。确认的结果是令牌查询/成员组重建减少以及profiler累计刷新成本下降。完整
Firefox 3–5 s和后续方案阶段仍未完成。

## 干净 dev 安装补验 · 2026-12-09

暂停前已完成的正式dev构建为产品2ad29e1 / Runtime036dc533，dirty=false。
恢复后从已安装dev核验14个源码哈希、Mesa产物与配方哈希；Firefox EGL识别RTX4070SUPER，
60帧Wayland Vulkan正常退出，时钟探针通过，cpus=all，所有dev guest最终停止。
stable组件与原先哈希完全一致。记录见同目录installed-smoke.json、
installed-components.json、installed-guest-timers.csv。未因暂停/恢复重跑完整验收。
