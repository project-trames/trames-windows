# WHPX 标准 XSAVE / AVX2 与全核应用验收（2026-12-09）

Phase4B，继已单独发布的4A；Runtime
`ce1f251410102086be023281a76ed9ccbeb1d939`。继续使用现有dev、Alpine和CTS，
可用逻辑CPU全部20，stable未替换，没有第三套安装、TRAMES_HOME或registry。

## 公开API与完整任务现场

Optional XSAVE仅在宿主CPU、WHP能力和公开状态API均支持时启用。动态解析公开
WHvGet/SetVirtualProcessorState(XsaveState)，兼容公开旧Get/SetVirtualProcessorXsaveState；
没有虚构Ymm寄存器编号、私有接口或新增协调线程。配置CR4.OSXSAVE和SDK的
WHvX64RegisterXCr0=7，开放XSAVE/OSXSAVE/AVX、能力允许的FMA/F16C/AVX2。
CPUID leafD准确报告标准832B和XCR0=7；不开放XSAVEOPT/XSAVEC、AVX512、PKRU或CET。

[公开WHP状态API](https://learn.microsoft.com/en-us/virtualization/api/hypervisor-platform/funcs/whvgetvirtualprocessorstate)。

真机探针显示WHP API返回**872B压缩图像**，XCOMP_BV=0x8000000000001807，
包含WHP自有CET尾部；直接提交标准图像被拒绝。强设partition XSAVE mask=0x1d也
被拒绝，最终使用WHP默认配置。每vCPU缓存完整64B对齐缓冲，仅转换已启用的
x87/SSE/YMM组件；保留API自己的mask/header/尾部，不将其暴露为Linux用户状态。
Guest CR4.CET/PKE、扩展CPUID和XCR0均限制其他组件，未来开放时须补齐对应任务现场。
纯公开探针没有执行guest，恢复原状态并删除测试partition；真实YMM执行由下列用例证明。

共享Runtime保持原512B FXSAVE ABI，另加可选256B YMM上半部。标准Linux signal
图像832B+尾magic共836B；ptrace NT_X86_XSTATE为832B，软件保留字段分别遵循
signal与ptrace格式。完整状态先验证再替换，保留原sigreturn已完成标量效果及page wait
续体；FX-only恢复清空上半部，legacy PRFPREG SET保留上半部。传统KVM测试后端仍
为None并明确拒绝不能保存的Some，不把Linux无AVX机器的测试说成YMM执行成功。

## 正确性与平台回归

WHPX release普通/profiler各65 passed、1 ignored，strict clippy通过。真实guest执行
AVX2 256-bit加法、FMA、F16C、XGETBV及标准XSAVE/XRSTOR数值检查；全部16个YMM的
上下半部经信号、rt_sigreturn、fork/COW及1/20CPU运行保持；另一用例在20个同时存活的
独立vCPU和owner线程之间迁移完整现场并验证每个lane。1000次同任务普通syscall的
FP寄存器get及XSAVE get/set计数均为0，显式替换上半部时先物化原下半部再应用更新。

execution12项、kernel218项在Apple、Windows、Linux均通过（Linux另有2 ignored）。
Apple产品workspace check、Linux GNU amd64 Session check、Apple/Linux WHP cfg隔离、
共享execution/kernel targeted clippy通过；Linux旧KVM硬件冒烟通过。共享Memory、页表
逻辑未变，复用前阶段三平台通过结果。全workspace fmt check命中既有未改文件的格式
差异，本次修改的8份Runtime和9份Windows Rust文件单独fmt检查通过。

## Firefox同口径量化

warm profile、存活D-Bus、原展示脚本；普通与profiler均保留profile。WebGL2 12帧、
目标像素、无contextLost、RTX4070SUPER宿主GPU plane和正常关闭exit0均通过。

| 指标 | 4A最终 | 4B |
|---|---:|---:|
| 普通PAGE PASS | 18.319s | 16.073s |
| 普通首次窗口 | 13.305s | 12.315s |
| profiler PAGE PASS | 17.569s | 16.060s |
| profiler首次窗口 | 12.053s | 12.300s |
| profiler PID/跨度 | 91104/27.511s | 46832/25.679s |
| synchronize次数/累计 | 137631/1990.955ms | 121822/1365.754ms |
| admission次数/累计 | 312392/2279.938ms | 291412/2128.099ms |
| publish次数/累计 | 177904/857.517ms | 160368/283.872ms |
| map次数/累计 | 15865/295.904ms | 11268/213.688ms |
| unmap次数/累计 | 41991/2263.858ms | 35269/2194.743ms |

4B register get84921/515.588ms、set419579/1231.473ms；新增XSAVE独立计数
get61737/683.077ms、set15010/226.049ms。不能只比较旧register get而隐藏XSAVE成本。
checkpoint61697/1210.164ms，restore124630/392.338ms，publish_empty64603/2.690ms。
本次累计sync/publish达到方案阈值，缺页数量、unmap和3–5s仍未达到。跨度、工作量不同，
单次普通样本改善不作为稳定加速倍数；首次窗口依然反复约12.3s，固定等待根因未定。

## 完整Geekbench

官方6.7.1，CTS/systemd、all=20、memory=auto（63.7GB）、无亲和性限制。
CPU识别i7-12700K、3.61GHz，ISA包含AVX/AVX2/FMA。单核16项全部完成；多核已越过
File Compression进入Navigation，900.203s到达本轮watchdog，exit124。**没有完整分数，
Phase4的完整Geekbench验收仍未通过**；没有伪造分数或计算guest/host得分比。
既有宿主1907/11883（AVX2）与1966/11002（x86_64）成绩复用，程序/宿主未改，
两个完整样本均约305s；平台差异不能当成纯hypervisor开销。

多核阶段15.002s区间，native unmap为57283次/14578.120ms，其中retire为57274次；
同期仅4次XSAVE get/0.086ms。单核早期另一个15.323s区间map88885次/4867.040ms。
计数存在嵌套，不把它们累加为CPU总耗时；这些差值支持继续优化cold-page物理
撤销/回收，不能以AVX开放解释为整条性能问题解决。停止时env stop在120s边界报告失败，随后控制器核对了本轮backend PID及创建时间，
只终止该进程；CTS原配置逐字段恢复，最终全部guest停止。没有把这次强制停止声称为
正常退出，仍需继续修复大规模回收延迟。凭据见JSON。

Geekbench专有程序、数据、claim key、原始系统ETW和NGEN PDB不进入证据包。

[18份源码SHA、公开API探针、跨平台日志、应用计数与跑分](windows-whpx-avx-20261209/evidence.zip)。
正式clean dev安装凭据另补。

正式安装核验：clean dev `16678e10ac6a40a7a56657e1f40c8a4d245eb618` / Runtime
`ce1f251410102086be023281a76ed9ccbeb1d939`，18份源码SHA和Mesa recipe/files一致。
EGL/RTX4070SUPER、60帧Vulkan、timer probe通过；cpus=all、全部guest停止，stable
组件SHA-256未变。凭据见同目录installed-smoke/components JSON与timer CSV。
