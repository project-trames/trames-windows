# Windows compatibility repairs · 2026-12-07

本轮修复命令缓冲区重置、Vulkan 对象额度与 WHPX 大块内存回收路径；补齐 gVisor 的
PTY、独立外部 UDP 网络及上游兼容模式夹具。原始 gVisor/CTS ELF、断言和工作量未修改。
已将通过验证的 Release CLI 和两个 libc 的 ICD 安装到真机桌面包。

代码提交：

- Windows：[`30bb14b009e088b5b6efad31a5dc7bd2dffcd9cc`](https://github.com/project-trames/trames-windows/commit/30bb14b009e088b5b6efad31a5dc7bd2dffcd9cc)。
- 配对 Runtime：[`ad1db1ef609c8519a052445c56f884537621cb8f`](https://github.com/project-trames/trames-runtime/commit/ad1db1ef609c8519a052445c56f884537621cb8f)。
- 共享 Vulkan guest frontend：[`81b982ebc9b3f3ed7c22bdbe23601ea322f68b14`](https://github.com/project-trames/trames-ipad/commit/81b982ebc9b3f3ed7c22bdbe23601ea322f68b14)。

宿主为 Windows 11 Pro 26200、i7-12700K、64 GiB、RTX 4070 SUPER 和 Intel UHD 770。
记录的 Windows 驱动版本为 NVIDIA `32.0.16.1088`、Intel `30.0.101.1002`。
所有 guest 执行均为匹配宿主 ISA 的 Linux amd64 / WHPX。

## 修复机制

命令缓冲区重置此前会先 flush 待发送的录制。CTS 在录制期间销毁 event 后，flush
访问失效对象 ID，导致 reset 尚未抵达驱动就返回 `VK_ERROR_UNKNOWN`。现在 reset
直接调用原生 API，成功后丢弃相关待录制内容；free/destroy 也丢弃废弃录制。
存活录制、对象依赖与 scratch 复用规则保留。C 回归覆盖 legacy batch、compact tape、
跨 pool 隔离及超过 64 个子命令缓冲区，ASan/UBSan 检查通过。

Runtime 原先把一个 context 的存活 Vulkan 对象总数固定限制为 16,384，错误地阻止了
有效的依赖对象组合和 semaphore chain。现在根据配置的字节额度与 `Object` 元数据
大小计算容量，使用检查过的算术；原生分配字节额度、驱动分配错误和实际依赖生命周期
仍生效。两块 GPU 各自原有的 17 个 ResourceError 均消失。

WHPX 私有页使用 1 MiB 宿主地址保留、独立 4 KiB commit/decommit，密集承载私有页。
最多 63 个已死亡私有页等待批量撤销映射，按 GPA 合并连续范围；只有成功 unmap 后
才能释放 backing 和复用 GPA。文件/GPU 导入映射立即退休，避免小 view 留住巨大分配。
Runtime 匿名页及冻结 frame-cache 仍在原锁下移除相同项目，随后在锁外按地址释放，
避免哈希分片顺序把连续 GPA 回收变为跨页散点操作。未添加协调线程或 guest 并发策略。

Windows CLI 新增显式 `env run NAME --pty -- COMMAND` / `--no-pty`。测试继承原有
Runtime guest PTY 的 fd 3，并非让 Windows 提供 POSIX PTY。网络夹具使用独立 guest
netns 的 bridge `eth0`、IPv4/IPv6 地址及默认路由，无宿主网络变更。

## gVisor

上游固定 `89cacadae21eca4270a8f7c79281d0426d33ac5f`；逐组原始 ELF 哈希与
[完整基线](win32-gvisor-vulkan-cts-20261207.md) 和 Linux 原生参考一致。
本轮按变更范围重跑以下用例，没有重新执行全部 14,606 项。

| 最终 Release 运行 | 项数 | 结果 |
| --- | ---: | --- |
| readv、5,000 次凭据竞争、HostPty | 36 | 全通过 |
| IPv4/IPv6 外部 UDP，guest bridge 夹具 | 46 | 全通过 |
| mmap、进程生命周期、跨进程内存、大块 socket 传输 | 181 | 全通过 |
| 六个版本 guard，显式上游 TEST_ON_GVISOR 模式 | 6 | 全通过，单列兼容视图 |

默认模式本轮通过 263 个不同用例，兼容模式另有 6 个通过。
`ReadvTestNoFixture.TruncatedAtMax` 保留超过 2 GiB 的原始 vector 和所有断言：
4 CPU / 4 GiB / 显式 600 秒预算下耗时 **174.233 秒**。旧 Release 同一原始工作量的
600 秒尝试未完成；中间 120 秒失败记录也保留。本轮不能解释为 120 秒通过。
凭据竞争保留全部 5,000 次循环，耗时 **18.828 秒**，记录 60 秒 Windows 等待预算。

初始 UDP 夹具的 BusyBox `nodad` 参数、缺少默认路由，以及不适合 multicast/broadcast
的 dummy 接口尝试均保存在归档，分别保留 no_result/失败记录；最终 bridge 夹具的
46 项通过不覆盖这些原始记录。兼容模式必须传入原上游 wrapper，wrapper 之前导出
环境变量会被清除；中间错误设置的跳过结果也保留。

累计结果由完整 Debug 基线、此前已验证的 Release 复核及本轮原始 XML 合并。
这是带来源的增量视图，不能称为一次全新的 Release 完整运行。

| 累计视图，14,606 项 | Pass | Skip | Fail | Timeout | No XML | ABI N/A |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 默认模式 | 14032 | 564 | 3 | 2 | 1 | 4 |
| 六项显式兼容模式叠加 | 14038 | 558 | 3 | 2 | 1 | 4 |

原先 13,971 个通过项全部保持通过；其中 **Linux 原生失败而 Trames 通过的 66 项全部保留**。
在 Linux 原生通过的 13,764 项中，默认视图为 13,745 Pass / 15 Skip / 4 ABI N/A；
兼容视图为 13,751 Pass / 9 Skip / 4 ABI N/A，无断言失败或超时。

仍有的原始 ELF 边界：

- 两个 TUN 断言在 Linux 原生同样失败；当前省略 creation-only `IFF_TUN_EXCL`、
  对现有 exclusive 设备返回 `EBUSY`、接受 4,206 字节 TAP ingress 的行为与 Linux 对照一致。
- `Cgroup2Test.V1MountSucceedsAndV2OwnershipReturnsOnUnmount` 对应尚未实现的 cgroup v1
  controller 转移能力；Linux 对照也因 `EBUSY` 失败。没有单改 errno 冒充实现。
- 原始 `TUNNoPacketInfo`、`PacketMmapTest.MmapCopy` 的两项超时在 Linux 对照也存在；
  以前的前置条件修正补充用例不替换这两个原始 ELF 结果。
- `FaultTest.InRange` 退出 0 但不生成 XML，Linux 对照同样如此，不计为通过。
- 九个 native-passing Skip 为 alignment check、五个 vsyscall、VVAR、RSEQ membarrier
  和 Windows sparse-file `KEEP_SIZE`；四个 32 位 guard 在 LP64 guest 下为 ABI N/A。
- `ElfTest.ProcessVMReadExecuteOnlyBinary` 原始 C++ 使用 32 位 variadic flags，堆栈高位
  未指定；保留 Debug `EINVAL` 与 Release 通过差异，不声称已修复该原始测试行为，
  不放宽正确的 full-width flags 校验。

## Vulkan CTS 与原生驱动归因

固定未修改的 Khronos `vulkan-cts-1.4.7.0`。两块 GPU 使用相同 Linux AMD64 ELF：
`5c1b468821a69dbb172043189553aaf7f77e2618e331a5e9e3ffdb50a1242f9c`。
同一 1,601 项选择覆盖 info、descriptor indexing、basic synchronization、multiview
及选定完整 API 生命周期组；不含完整 mustpass、WSI/video 或认证结论。

| GPU | Pass | NotSupported | ResourceError | Fail | Timeout |
| --- | ---: | ---: | ---: | ---: | ---: |
| NVIDIA RTX 4070 SUPER | 1400 | 201 | 0 | 0 | 0 |
| Intel UHD 770 | 1125 | 462 | 0 | 14 | 0 |

两个 reset 失败与每块卡 17 个 ResourceError 属于我们的问题，已修复并用原始 CTS 复核。
原先 NVIDIA dynamic-rendering watchdog 超时在最终 Release 也通过；不单凭此结果把超时
因果归到 reset 修复。

Intel 剩余为 13 个 multiview MSAA 和一个 `many_indirect_draws_on_secondary`。
将同一原始源码和依赖构建为 Win32/MSVC 原生 CTS，直接选同一物理 GPU 对照。
17,141 个传输源文件与构建原始 Linux ELF 的源码树及 Windows 原生构建输入逐文件一致。
原生 EXE 为不同平台的构建，SHA-256：
`110cdc022110487ab6c2b7f06548bda60e817c8a0f4bc77cb5aa214076756043`。
原生使用 MSVC 19.37.32822 / CMake / Ninja / `/O1 /DNDEBUG /bigobj /EHsc`。
初次原生对照有 37 个有效用例：Intel 20 Pass / 16 Fail / 1 NotSupported，NVIDIA 37 Pass。
另外四个未知控制名称未匹配到测试，不计入有效用例。对象上限对照中 native command-buffer
实际计数 12,154，guest 为 16,384，其他 max-concurrent 对象为 16,384，不能宣称所有
原生/guest 对象工作量完全相同。

最终同序重跑 Intel 14 项均在原生驱动失败。原始 QPA 含 192 张图片、64 张 ErrorMask：
**64 张错误掩码全部逐字节一致**，13 项的全部 PNG 集合一致；一项 renderpass2 的
Result/Reference 有变化，但错误掩码及错误位置仍完全相同。证据支持当前 Intel
驱动/该 CTS 组合的兼容性问题，未发现这 14 项为 Trames 独有差异，不能据此判定显卡硬件损坏。

较早 Intel 额外 16 个失败是 15 个 MSAA 加一个 indirect-draw，而非全为 MSAA；
旧报告已有更正。最终有两个较早失败的 MSAA 变体通过，按实际结果保留，不强制失败。

## 平台检查与部署

- Apple memory：360 Pass / 3 既有 Ignore；最终 portable logical-zero reader 另行通过。
  Apple Vulkan：83 Pass / 36 既有 driver-dependent Ignore。
- Windows memory：311 Pass / 3 Ignore，Vulkan：83 Pass / 22 Ignore，WHPX：22 Pass。
  原 memory 源独立重现 6 个既有 Windows 单测失败；调整 Unix alias 专用检查的 cfg、
  保留 Windows fallback 数据/所有权测试，区分逻辑零与物化 AMD64 页的借用规则。
- Apple Session check、Linux amd64/AArch64 memory/Vulkan check 通过。较宽的 Linux
  Session 交叉检查缺少 OpenSSL 的 cross C compiler，未宣称该完整检查通过。
- 受影响共享包及 Windows 包 Clippy、Runtime 架构边界、iPad pin 边界检查通过。
  Runtime 边界清单补入现有中立 `trames-platform` crate，并校验其不依赖解释器或产品。

已部署到 `target/desktop` 的 CLI：
`90cc7483b1a7d9178156bafbfc98f4e747c9dd32188645144977b1fbcbf3badd`。

| ICD | SHA-256 |
| --- | --- |
| amd64 musl | `6e9a6f56f603e7872fea171d04266bf85ed4b34b06eebb4ef9ef3a112f505b06` |
| amd64 glibc | `37076372631e4a39d0494d77710dae47f0ddf89e18c6ab380eefcefc4b60b29c` |

旧 CLI 和 guest SDK 保留在 `target/compat-binaries/repair-20261207`。
安装后的 CLI/ICD 再通过各 GPU 原始 info 组（各 22 Pass / 1 NotSupported）、`doctor`
与环境枚举。Native GPU DLL 和 WinUI DLL 未变，复用此前 GUI 验收；本轮没有新窗口验收。
现有 `alpine-native` 保持停止，配置 revision
`74422caeceba1928071e46454760e2b94f1c8e30843684dadcb7893258f64f1c` 未变。

## 可复核证据

[JSON 记录](win32-compatibility-repairs-20261207.json) 和
[原始归档](win32-compatibility-repairs-20261207/evidence.tgz) 包含最终及中间尝试、原始 XML/QPA、
源码/运行器快照、构建日志、部署记录与完整基线。归档 2,367,663 字节，SHA-256：
`a70c81f1f003a1d1ae596a8428b6bd4abc7a4f103ae620af185aec7cca0ad82f`。

[独立审计脚本](win32-compatibility-repairs-20261207/audit-evidence.py) 校验 1,116 个归档文件、
原始 ELF 输入哈希记录、实际执行的 harness 快照、279 项本轮/保留 Release XML、两卡 3,202 项 QPA、
部署后 46 项 QPA、Intel 错误掩码以及之前通过项未被降级。累计覆盖结果可从归档再生：

```sh
python audit-evidence.py --archive evidence.tgz --output /tmp/windows-repair-audit
```

也可直接读取审计生成的 [默认累计账本](win32-compatibility-repairs-20261207/default-results.json.gz) 与
[兼容累计账本](win32-compatibility-repairs-20261207/compat-results.json.gz)，每个覆盖项均保留来源运行。
