# Windows gVisor / Vulkan CTS · 2026-12-07

Windows 源码修复提交：`f4bb7e04ce7fe8c8e53f39dbd00be68223ad4601`。
Runtime pin 保持 `cb53227e485302f510c217552559f0e20683fece`。
真机为 Windows 11 Pro / i7-12700K / 64 GB，RTX 4070 SUPER 与 Intel UHD 770。
所有 guest 测试通过 WHPX 执行 Linux amd64 ELF；Linux 原生参考为先前保留的结果。

完整逐项结果、输入/运行器哈希和审计摘要见 [JSON](win32-gvisor-vulkan-cts-20261207.json)。
原始 XML、QPA、stdout/stderr、计划、构建日志及初始失败尝试包含在
[证据归档](win32-gvisor-vulkan-cts-20261207/evidence.tgz) 中。归档 SHA-256：
`0cef3f0a65c936d6568eb4286a81d1c24958fef3fcb31d6f2eeb73a832baea1b`。独立审计核对了 3,298 个文件哈希、14,592 项最终 GTest XML
支持的结果，以及两块 GPU 共 3,202 项原始 QPA 记录；其余 gVisor 项保留为超时或无 XML。
可用 [审计脚本](win32-gvisor-vulkan-cts-20261207/audit-evidence.py) 重读归档：
`python audit-evidence.py --archive evidence.tgz --output /tmp/windows-compat-audit`。

## gVisor 固定选择

上游固定为 `89cacadae21eca4270a8f7c79281d0426d33ac5f`，261 个已构建组，
其中 260 组含启用用例，共 14,606 项；上游禁用 29 项。原始 BUILD 图的
`pointer_auth` 无 amd64 源码，`prctl` 缺少 `test_app` runfile，仍列为图阻塞项。
这是完整固定选择的执行记录，不能扩大为所有 gVisor 包都已覆盖。

使用原始静态 ELF，逐组哈希与 Linux 原生参考全部一致。原有 Runtime harness 的
wrapper、XML 判定、case 名称和上游等待时限均保留。每次尝试克隆停止的私有存储，
4 个 guest CPU、2 GiB guest 内存、仅有 loopback 的 guest 网络命名空间，关闭宿主
互操作。没有使用普通产品环境。通过结论需要原始 XML 与退出码一致。

先用部署的 Debug CLI 完成 11 组入口验证：409 项，401 通过、8 跳过。
随后执行完整选择；分片接续复用了 1,048 项已完成结果，并保存其原始 XML 来源。

| Debug 固定选择 | 项数 |
| --- | ---: |
| 通过 | 13971 |
| 上游运行时跳过 | 610 |
| 断言失败 | 7 |
| 超时 | 13 |
| 无 XML | 1 |
| LP64 下不适用的 32 位 guard | 4 |
| 合计 | 14606 |

同一 ELF 的 Linux 参考有 13,764 个通过项；其中本次 Debug 13,689 通过、57 跳过、
11 超时、3 失败、4 ABI N/A，原始严格比例为 99.4551%。该比较包含下述夹具与预算
差异，不能直接解释为完整 Linux 语义通过率。[逐组计数](win32-gvisor-vulkan-cts-20261207/gvisor-groups.md)。

修复后的 Release 复核各自保留运行器哈希与结果，与 Debug 完整选择分别列出：

| Release 复核 | 结果 |
| --- | --- |
| 时钟、异常、浮点状态与异常返回，38 项 | 37 通过、1 上游跳过 |
| 首批 Linux 参考通过、Debug 未通过的 9 项 | 8 通过、1 超时 |
| `MmapEternalTest.PageTableLeak` 完整原始工作量 | 通过，346.268 秒 |
| `ProcessVMTest.TestWritevSubProcess/LargeBuffer` | 通过，17.3 秒 |
| `ReadvTestNoFixture.TruncatedAtMax`，4 GiB / 120 秒 | 超时 |

九项复核中仍超时的是 `UnixSocketPeerCredRaceTest.SendCredsRacesWithPeerReap`。
最终仍待查的是该凭据并发用例与超过 2 GiB 的 readv 大缓冲区路径。readv 的原始
2 GiB 预算不足以容纳其 vector；4 GiB / 120 秒复核仍未完成。跨进程大缓冲区另行
复核通过，保持原 2 GiB / 20 秒配置。
`ElfTest.ProcessVMReadExecuteOnlyBinary` 的 Debug 断言差异在 Release 复核通过；
原始差异记录保留，不能据单次复核推断竞态已修复。

三个 `HostPtyTest` 断言因本 harness 未连接原生 PTY 夹具而单列；其中两个在 Linux
参考通过。57 个 native-passing 跳过项仍需按能力和夹具逐项复核。
`FaultTest.InRange` 在原生参考中也不生成 XML。TUN 的两项断言及 cgroup v1/v2
转移断言在原生参考中同样失败，单列于参考非通过结果，不计入 Linux 通过分母。
PTY、外部 UDP 接口与 peer fixture 的历史资格信息存在限制；哈希相同不代表
这些环境条件自动等价。原生通过比较及具体差异以配套审计为准。

## Vulkan CTS 固定选择

使用未修改断言的 Khronos `vulkan-cts-1.4.7.0`，Linux amd64 / GNU sysroot / Clang
构建。启用 Linux headless Vulkan 平台，关闭视频及 X11/Wayland/DRM 集成。
执行二进制 SHA-256：
`5c1b468821a69dbb172043189553aaf7f77e2618e331a5e9e3ffdb50a1242f9c`。
原始 CTS Vulkan data 与未修改的 Linux Vulkan loader 在私有 Debian guest 内。
两块 GPU 执行同一 ELF 与同一份 1,601 项选择，使用 glibc Trames ICD。

| 原始完整诊断组 | 项数 |
| --- | ---: |
| info | 23 |
| descriptor indexing | 115 |
| basic synchronization | 29 |
| multiview | 838 |
| selected API lifecycle / object management groups | 596 |

| GPU | Pass | NotSupported | ResourceError | Fail | Timeout | 合计 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| NVIDIA RTX 4070 SUPER | 1380 | 201 | 17 | 2 | 1 | 1601 |
| Intel UHD 770 | 1104 | 462 | 17 | 18 | 0 | 1601 |

NVIDIA 两个 Fail 均位于命令缓冲区重置：
`dEQP-VK.api.command_buffers.pool_reset_reuse` 与
`dEQP-VK.api.command_buffers.recording_to_invalid` 返回 `VK_ERROR_UNKNOWN`。
资源错误包括 semaphore chain 创建 fence，以及 max-concurrent 对象分配的
`VK_ERROR_OUT_OF_HOST_MEMORY`。超时为 multiview dynamic rendering 的
`index.vertex_shader.no_queries.8_1_1_8`，由原始 CTS watchdog 终止。

Intel 也有上述两个命令缓冲区重置失败；另外 16 个 Fail 包括 15 个 multiview
multisample-resolve（普通 render pass 与 renderpass2）和一个
`api.command_buffers.many_indirect_draws_on_secondary`。具体 case 名保存在 JSON
与原始 QPA。两块 GPU 的 17 个资源错误名称一致，集中在 semaphore chain 与
max-concurrent 对象管理。修复后的 Debug 部署候选另跑 NVIDIA info 23 项：
22 Pass、1 NotSupported。

QPA 决定逐项结果；不支持、资源错误、断言失败和超时分别保留。资源错误与渲染
差异的归因还需 Windows 原生 CTS oracle。该选择不是完整 Khronos mustpass，
也不是认证；headless CTS 不覆盖 WinUI / Wayland WSI 呈现。

## 验收发现与修复

初始 Release CLI 在产生测试结果前以 `0xc0000005` 退出，Windows Application Error
记录故障模块为 `WinHvPlatform.dll`，offset `0x13180`。SDK 的 `WHV_UINT128` 具有
16 字节对齐，传播到 `WHV_REGISTER_VALUE`；`windows-sys 0.61.2` 丢失了该对齐。
优化后的栈数组不能依赖偶然对齐。

修复在 WHPX FFI 边界使用同为 16 字节、显式对齐 16 的私有寄存器 union，保留 SDK
成员类型与函数 ABI，以及现有批次布局和直接 FFI 传递。编译期检查大小和对齐。
参见 [Microsoft SDK 定义](https://github.com/MicrosoftDocs/Virtualization-Documentation/blob/main/virtualization/api/hypervisor-platform/headers/WinHvPlatformDefs.h)
与 [win32metadata #2278](https://github.com/microsoft/win32metadata/issues/2278)。

修复后 Release `doctor`、`smoke` 与 WHPX 硬件测试 20/20 通过。gVisor 时钟、浮点
和异常返回 38 项中 37 通过、1 跳过；其他定向复核的超时保留在上表。
Windows 受影响目标 Clippy `-D warnings`、Apple/Linux 非 Windows stub 构建均通过。
OpenSSL 缺少 PDB 的链接警告与已有依赖警告保留在日志中。

初始 CTS 构建未启用 headless，平台不提供 Vulkan；该零执行尝试单独归档。
导入超时和重复导入既有用例清单的准备错误也保留，随后使用已停止且输入哈希
匹配的私有根文件系统、每批唯一文件名以及正确 headless 构建完成正式执行。

测试入口与复现说明见 [compatibility.md](../../tests/compatibility.md)。CTS 构建辅助脚本
已执行验证，另产出 ELF `f6b4b0c02510163537926e05e6a60034ce0fc8affbf6bfd7464ecd3b4cff11b6`；
正式测试仍使用上文 `5c1b...` ELF，两个构建回执分别归档。已有环境、
应用与用户数据保留；测试环境位于忽略的 target 目录。当前部署 CLI SHA-256 为
`7b01c96cbebd4752c101c970e613929e25c12cc488d22750cde2d56f554406b9`，
原始 `e9f952...` Debug 二进制另存于真机 target/compat-binaries。配置 revision 保持
`74422caeceba1928071e46454760e2b94f1c8e30843684dadcb7893258f64f1c`，原环境停止。
