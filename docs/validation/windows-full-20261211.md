# Windows 完整回归与并发 I/O 修复 · 2026-12-11

本轮完成一次全新的 14,606 项 gVisor 默认模式运行、Windows 产品/共享 Runtime 库测试、
原生 WHPX 硬件测试和实际应用验收。发现并修复 stdout 背压误报死锁、并发 lseek 泄漏
内部 EAGAIN、新版 fusectl 挂载缺口及安装脚本退出码问题。完整原始账本和所有失败保留。
修复后的结果为按影响范围的增量复核，不能称为第二次全量运行，也不是全绿或认证结论。

## 版本与环境

- 完整原始运行的产品源码 `0020d7af320f4d0f930ac0dc9fd242def8a6b18b`，Runtime
  `c0f7b48047924ec3999a9ec083f12726068018d5`。安装器独立修复为 `c78bb2816f9ff706b5b9ce94517178bd0ea96292`。
- 原始安装 Dev CLI SHA-256：`805f952ccfa7f0ca3069b591960eec571063f634fcfbb311e97e54c0ba43bf74`。
- 正式修复产品 `3ad1d4b223badcf97f6f4e3b94c6ca8b2ff6711e`，配对 Runtime
  `62a38eebc5d9385c264212e56937830524acf808`；[共享修复说明](../../runtime/docs/validation/windows-concurrent-io-20261211.md)。
- Windows 11 / i7-12700K、20 逻辑 CPU、64 GiB，NVIDIA RTX 4070 SUPER。匹配 ISA 的
  Linux amd64 / WHPX；已有 Dev 的 Alpine 与 CTS guest 使用 `cpus=all`、内存自动。
- 只使用现有 Dev 安装和数据。没有第三套部署、registry/TRAMES_HOME 克隆、分支或 worktree。
  CTS 临时改 shell 启动的每个控制器都 finally 恢复原 systemd 配置；结束时所有 guest 停止。

## gVisor 完整原始运行

固定上游 `89cacadae21eca4270a8f7c79281d0426d33ac5f`，执行 260 个有启用用例的 suite，
14,606 个身份唯一且与原基线一一对应。未修改主运行的 ELF、断言或工作量。
适配旧 harness 为现有 Dev 环境；保留逐个原始二进制 SHA、XML、递归故障恢复及截止时间。
原 readv 600 秒、凭据竞争 60 秒等待预算保留，未限制 guest 为 4 核。
默认运行不设置 TEST_ON_GVISOR；没有混用旧兼容模式的结果。

| 视图，14,606 项 | Pass | Skip | Fail | Timeout | No XML | ABI N/A |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 本次全新原始运行 | 14008 | 562 | 5 | 2 | 25 | 4 |
| 修复后增量视图 | 14032 | 563 | 4 | 2 | 1 | 4 |

旧默认累计基线为 14032 / 564 / 3 / 2 / 1 / 4；其压缩结果 SHA-256 为
`3d417746ed367ac42a68fe1e0bcf74cef6bb03bddec83b86f1b9a85690e7acaa`。
原生 Linux 失败但 Trames 通过的 **66 项全部保持通过**，没有修改 guest 语义迎合原生失败。
新增 `VvarTest.WriteVvar` 由 Skip 变为 Pass。

修复与归因：

- `SpliceTest.FromPipeWithConcurrentIo`：Windows 原始整组 28 Pass/1 Fail，独立重复
  2 Fail/1 Pass；相同原始 ELF 的 Linux 原生整组 29/29。OFD 位置可在乐观检查后被其他
  I/O 预约，FileWork 完成路径仅给 read 保留等待，漏了 seek/write。现在所有原有位置命令
  都使用已有 pending 订阅让出执行槽，不向 guest 泄漏内部 EAGAIN。修复后整组 **29/29**，
  原始单项 **30/30**。
- FUSE 原始 24 项均被 util-linux 2.41.5 的 `fsopen("fusectl")` ENODEV 挡在夹具阶段，
  其中旧基线 23 Pass/1 Skip；没有将没有 XML 的运行计为通过。诊断强制 mount(2) 后
  23 Pass/1 Skip，证明传统实现可用。现已在 fd-based mount API 接入同一个 FuseControl，
  保留全局 SYS_ADMIN 与 nosuid/nodev/noexec。修复后不使用诊断开关也为 **23 Pass/1 Skip**。
- `ElfTest.ProcessVMReadExecuteOnlyBinary`：保留原始失败。Windows 与原生 Linux 整批均
  EINVAL，单项均通过；旧报告已记录该测试的未指定 variadic 高位。原始 ELF SHA-256
  `837ca9c3601a54b8c5d09baab3ae32fdac460456106aff4170ef0f8bd288c2a4`。
  调用点只写 32 位 flags，libc syscall 取 64 位；单独诊断副本只将这次写入改为完整
  64 位零（原始 ELF 不变）。两个宿主的诊断整组均 **45 Pass/4 Skip**，原始整组均
  **44 Pass/4 Skip/1 Fail**。没有截断 Runtime 的合法 flags 校验；诊断通过不替换原始失败。
- 原有两个 TUN 失败、cgroup v1 ownership transfer 失败、两个超时和 FaultTest 无 XML
  保持记录。FaultTest 即使退出 0，也不计 Pass。其既有 Linux 对照见
  [之前的兼容报告](win32-compatibility-repairs-20261207.md)。

## 产品、共享库与真实硬件

| 验证 | 结果与限制 |
| --- | --- |
| 产品工作区 Release，Rust 用例串行 | 98 Pass / 10 ignored；9 个真实硬件用例另外运行，另一个 ignored 是由父测试启动的子进程 helper |
| WHPX ignored 原生硬件用例 | 9/9；20 vCPU、4000 fault、16 GPR/16 YMM、10000 次 mm cancel 零 Get/Set/XSAVE、512 次热 PTE 编辑 |
| Runtime Windows 支持的 lib/tests | 原始共 3325 Pass / 3 Fail / 34 ignored；失败列于下文，不称全绿 |
| 修复后 Windows VFS 完整库 | 1284 Pass / 3 ignored |
| 修复后 Linux amd64 VFS 完整库，物理宿主 | 1285 Pass / 2 ignored |
| Apple | 原 VFS 1270 Pass / 14 沙箱网络/时钟事件失败 / 2 ignored；14 个原项在允许宿主访问后全部通过。新增回归后 mounts 71/71、file_work 20/20 |

原始并行 `cargo test --workspace --locked --release` 有 10 项 WHPX 用例失败，涉及全局
profile 计数和共享 VM/GPA 池的测试假设；相同源码串行重跑均通过。原始失败日志保留。
Rust 用例串行没有限制 guest vCPU 数；本轮没有添加隐藏全局线程配置。

Runtime 命令使用 `--workspace --exclude trames-control --lib --tests --release --locked`，
并在首个失败后只补跑尚未执行的 11 个包。trames-control 是 Linux guest Unix CLI，
不是 Windows 宿主工具；默认全 workspace 命令也会编译 Linux-only RSS example，因此
这些不适用目标的编译失败单列。ARM guest CLI 缓存曾与源清单不符，核对所有输入后
更新为现有已验证的规范产物，没有绕过产物校验。

仍保留三个网络测试失败：native socket SO_REUSEPORT 返回 ENOPROTOOPT；另两个测试
等待 closed-port connect_complete 的内部预算仅 2 秒。Windows 原生 Winsock 三次对照
约 2.00–2.01 秒才通知拒绝，说明预算边界问题，但尚未复核所有后续断言，未算修复。
本轮没有调整 socket 语义或放宽断言来得到全绿。

原生 2 ms 等待探针中位约 2.5 ms、p95 约 3.0 ms，没有观察到 15.6 ms 下限。
这只代表该探针，不推断所有负载的时钟精度或性能。

## CLI、WinUI 与应用

- 原始 CLI ELF 子进程/stdin/stdout 流程通过。1 MiB 输出背压初始失败、独立重复 2/3
  失败，输出部分字节后误报“all virtual processes are blocked without an event source”。
  stdout 旧 job 完成与下一块预约之间暴露 running=false；现改为在同一原有流锁内
  原子交接，锁外提交给现有 I/O worker，再通知 readiness。未增加协调线程、忙等或全局锁。
  修复后原始背压断言 **30/30**；二进制 stdin/EOF、最终 drain 与阻塞 stdin 的退出取消
  断言均保留并通过。
- WinUI 3 启动器真实交互桌面启动，创建标题 `Trames Dev` 的主窗口并正常关闭；
  Firefox 使用已安装 WinUI presenter，顶层标题随 Wayland Firefox 页面标题更新。
- Alpine shell、Python 的 ssl/sqlite3/threading/multiprocessing 模块导入、文件硬链接与 tar、
  HTTPS wget 通过；Node 未安装（exit 127），不列为 Node 验收或 Runtime 功能故障。
- systemd 作为 PID 1 的启动、状态、`systemd-run --wait --pipe` 瞬态任务及停止通过。
- Firefox 硬件 WebGL2：实际 NVIDIA RTX 4070 SUPER，12 帧、像素 [255,127,0,255]、
  GL error=0、无 context loss、正常关闭。图像证据见 [截图](windows-full-20261211/firefox.png)。
  Zink 的 EXT_custom_border_color 警告保留。不是完整 Vulkan CTS/mustpass 或认证运行。

旧 `trames smoke` 中 CPUID leaf 1 ECX 必须为零的 SSE2-only 断言已过时，三次均失败；
后端现允许宿主和 WHP 都支持的可选 SSE/AVX 特性。已有原生 profile/AVX 测试通过，
没有为过时断言关闭合法特性。本报告不将 smoke 命令算通过；该测试工具仍需更新。

原图形验收脚本强制逐帧 GPU 回读及同步写约 11 MiB 图片，写入位于 present 前；这不是
默认生产路径。计时补测已关闭两个 capture 环境变量和 WHPX profiler，无截图仍通过
相同 WebGL/像素/关闭断言。首轮首窗口约 6.5 秒，PASS 标题约 10.5 秒；正式安装后的同样功能复核也通过，首窗口约
5.8 秒。这些不是受控性能 A/B，不声称修复带来了启动加速。250 ms 标题轮询
不支持毫秒精度结论，也不将前后差异全部归因于采集。按所有者要求，不继续追逐启动时间。

## 安装与证据

安装器已修复 robocopy 成功码 1–7 泄漏为 PowerShell 失败的问题，原 exit 3 和后续官方
安装 exit 0 都保留。正式安装通过 `scripts/build-gui.ps1 -Release -Install -TargetDirectory target`；
构建目录是已有缓存，不是新增运行环境。Stable 未推广。

最终正式安装的源码、Runtime、CLI/GUI/GPU SHA、Stable 前后校验与停止状态见归档
`final-state.json`；`trames-build.json` 必须为 clean，不能把原始 0020 二进制标为之后的提交。
最终安装包只补跑受影响 splice/FUSE 和原始 CLI 用例，未重复完整 14,606 项。

[原始证据归档](windows-full-20261211/evidence.zip) 与
[SHA-256](windows-full-20261211/evidence.sha256) 包含完整原始 plan/results/XML、增量来源、
构建测试日志、修复前后复测及 Linux 对照。未发布 guest 配置、控制令牌、私有 presenter
连接信息或浏览器配置目录。
