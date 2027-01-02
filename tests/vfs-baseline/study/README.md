# Windows VFS 读性能研究与实施方案 · 2027-01-02

**建议先让 Guest 的小块连续读用上已有的批量通道，再处理单文件缓存抖动。** 在现有 Dev 上，测试程序增加顺序预读后，大行更新从 568 ms 降到 81 ms。这个实验保留了原始读取和同步，能单独验证批量读的价值。尚未修改 Runtime、产品或服务。

[原始基线与环境](../README.md) · [本轮各阶段数据](sqlite.csv) · [访问顺序对照](order.csv) · [实验代码](probes.inc)

## 一、时间花在哪里

沿用原基线的 Windows x64、同一 NTFS 卷和已安装 Dev。WHPX Guest 离线、8 vCPU、4096 MiB，Hosted 可见 20 个逻辑 CPU。产品版本为 `74f25526`，Runtime 为 `a47287d6`。每个环境三对，按原始→预读、预读→原始、原始→预读执行。下表为本轮各组三次耗时中位数，单位 ms。各环境分组运行，未清系统缓存。

| 合成负载 | Windows 原始 → 预读 | Hosted 原始 → 预读 | Guest 原始 → 预读 | Guest 加速比 |
|---|---:|---:|---:|---:|
| 大行旁整数 0 → 1 | 10.15 → 10.15 | 80.42 → 79.61 | 567.63 → 80.82 | 7.02× |
| 重新打开后读取 BLOB | 3.64 → 3.84 | 38.92 → 43.26 | 322.19 → 47.76 | 6.75× |
| 插入后 TRUNCATE checkpoint | 16.33 → 15.48 | 96.43 → 50.91 | 397.74 → 133.28 | 2.98× |
| 插入 BLOB，未触发预读 | 22.42 → 22.32 | 77.80 → 78.21 | 143.82 → 141.89 | 1.01× |

SQLite 3.55.0，4096 字节页，WAL + FULL，关闭自动 checkpoint。采用基线中同一个 6,074,541 字节合成 BLOB。重新打开只指 SQLite 连接，计时从执行已准备好的语句开始。未使用线上数据库、聊天或网络。各阶段均通过原来的内容、行数、独立表及 quick_check 校验。

- **更新主要在读。** 连续 1,484 个主库页从偏移 196,608 开始按 4 KiB 递增，完全相同的区间扫两遍。2,968 次 xRead 合计 12,156,928 字节，耗时中位数 557.29 ms，三轮分别占阶段耗时 98.20%、98.09%、98.07%。只有三次 WAL 写，共 4,152 字节，以及两次 xSync，耗时中位数分别为 0.28 和 1.56 ms。这个分布只针对本次表结构、字段值和 SQLite 缓存状态。
- **checkpoint 需要识别非对齐访问。** 1,487 次 WAL 读中有 1,484 个相邻偏移差为 4,120 字节。读 305.75 ms、写主库 86.90 ms、同步 3.19 ms。额外读取打开后，原始读和额外读分别为 10.75 和 41.46 ms，写入仍占 74.92 ms。各列独立取中位数，不能当作一条时间线相加。
- **插入另有瓶颈。** 2,975 次 WAL 写，包含 1,487 对 24 字节帧头和 4 KiB 页，再加 32 字节头。写调用用时 135.37 ms。独立小表更新与小事务则要单看同步延迟。

### 预读实验的含义

在 SQLite 的 OS 接口记录 xRead、xWrite、xSync、xTruncate 的文件类型、偏移、长度或标志、返回值及用时。所有 18 次运行中，这四类原始调用在计时阶段的 10,824 条记录逐项一致，比较时排除时间。记录先留在内存，校验后输出。耗时包含系统调用、等待和调度，不能据此拆出物理盘、WHPX 或打开句柄各占多少。

实验组在同一阶段观察到两次向前推进 4,096 至 8,191 字节后，从当前偏移向上对齐到 4 KiB 的位置额外同步读至多 64 KiB，遇 EOF 截短，丢弃返回内容。原 xRead 始终照常执行。每次实验新增 373 次读取，其中更新 186 次、checkpoint 94 次、重开读 93 次。更新多请求了 12,148,736 字节，应用层读取字节几乎翻倍。受影响的三个阶段各有一个稳定的输入文件。该实验允许直接观察批量填充对后续读取的作用，不能用来推算实际设备字节或保证内核实现获得同等收益。Hosted 重开读中位数增加约 11%，故首轮只在 Guest 的异步私有文件读上验证。

### 单文件缓存为什么还要改

每项使用新文件，写入、同步并正序预热相同的 257 页。随后从页 0 开始读 16 遍，每遍覆盖全部页。对照组未启用额外读取，吞吐单位 MiB/s。

| 页号变化，模 257 | Windows | Hosted | Guest | 仅按游标模拟的未命中次数 / 4,112 |
|---|---:|---:|---:|---:|
| +1 | 2936 | 303 | 29.53 | 4,112 |
| −1 | 2928 | 368 | 978.03 | 17 |
| +2 | 2929 | 380 | 860.16 | 32 |
| 再测 +1 | 2985 | 308 | 30.12 | 4,112 |

[Cache::recycle](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/file_cache.rs#L426-L475) 在单文件目录达到 256 项后，从游标起按偏移递增，回绕，最多检查 32 项，尝试回收第一个可拆的干净页。256 是淘汰目标，映射、脏页、在途及固定引用可能阻止回收。目录项数也不等于驻留字节数。

模拟假定串行、无外部压力、所有页都能回收。正序预热后留下页 1…256，游标指向 1。接下来读 0 会挤掉 1，读 1 又挤掉 2。反序下一页是 256，避开了刚被淘汰的 1。每次缺失都按同一规则选牺牲页，并把游标放在其后。实测顺序差异和原基线中单文件 2 MiB 拆为两文件后恢复高速均符合这个解释。表末列是模型，仍需 Runtime 计数确认。相同容量的严格 LRU 也会在 257 页正序循环中逐页失效。

## 二、从调用到宿主

1. [FileWork 读游标](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/file_work/read.rs#L34-L105) 保存原始范围与已完成前缀。挂起恢复会再次进入读取，顺序识别只能按原请求推进一次。
2. [私有文件读](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/file_data.rs#L416-L448) 计算请求上界。[异步提交](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/file_cache.rs#L489-L550) 对映射缺页有前页驻留判断，显式读受请求上界约束。对齐的 4 KiB pread 单次通常只提交一页。一个非对齐请求可能覆盖两页。
3. [Guest 队列](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/guest/common/disk.rs#L178-L197) 已支持按可用槽位提交前缀，一批最多一次通知。[监视器](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/tests/abi/guest/session_disk_lanes.h#L17-L70) 能合并同一对象、相邻槽和连续偏移的 READ_ONCE，最多 64 KiB，短读或失败回到独立请求。页数、通知数、实际宿主读取次数须分别统计。
4. [宿主处理](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/storage/provider/device/host.rs#L320-L347) 对每个到达该分支的 READ_ONCE 调用 open_object。[Native::open_regular](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/storage/native_store.rs#L216-L232) 做路径元数据检查、打开和句柄元数据检查。一批合并成功可以共用这些工作。此处尚无各步骤耗时。

## 三、实施次序与验收

下列数字是建议的首轮验收目标。每阶段都在同一产品和 Runtime 基线重新配对。当前仓库 pin 已领先于已安装 Dev，先只更新 Dev 到待测基线，重测关键项，分开报告版本变化与补丁效果。全程使用原版应用负载，关闭测试程序的额外读取。每项至少五对交错测试，报告每轮、比值中位数和操作级 p95。单次 SQL 先报各轮区间，尾延迟另做足量重复。

**第一步，计数和有界预读。** 先在 Dev 用可关闭的分 CPU 或 worker 计数，批末汇总。记录需求命中、在途复用、缺失、淘汰、短期重读，预读接受、消费、失效、未消费字节和峰值。设备侧跟踪提交页、通知、合并长度、单页回退、打开、读取和完成。采样队列等待、宿主各段、Guest 挂起和唤醒，用槽位与批次序号关联。各端只在本地时钟上算差，单独对照计数开销。不要每页写日志。

- 在原打开文件描述上维护轻量顺序提示，独立打开互不影响，dup 共享，pread 不改变文件位置。只在读请求跨过前次末端并稳定向前时升档。允许小间隙和跨页 WAL，另测 512 字节碎读、多流交错、跳读和反序。游标保存本次决定，不能把一次恢复当成下一次访问。只看前两页驻留会把随机命中误认为顺序流。
- 从需求页之后的连续缺页开始，试验 4、8、16 页窗口，总长不超过已有 64 KiB。先做缺失触发，若仍有批次间停顿，再测试消费窗口后半时异步续接。[Linux 页缓存预读文档](https://docs.kernel.org/core-api/mm-api.html) 也区分了需求部分、异步尾部及误判风险。无需新增协议、服务线程、轮询或全局热锁。
- 已有驻留、在途、填充竞争、I/O 限流、分配压力、槽不足或 EOF 都要限制窗口。投机前检查余量，避免先调用 page() 淘汰热页再发现提交失败。未消费的 Submission 缓冲独立限额，保留原有逐页归属、失败按需重试及写入失效。不得改变短读、信号、文件偏移、truncate、MAP_SHARED、fsync 或 cgroup 语义。
- 目标为 Guest 大行更新与重开读耗时分别降至新基线 25% 以内，checkpoint 降至 50% 以内。原生 Windows 和 Hosted 保持对照。随机、热读、反序、交错流和小事务的 p95 若稳定回退超过 5% 就定位原因，随机读设备字节相对关闭预读不高于 1.10 倍。纯顺序以高消费率和实际通知、打开次数下降为准。

**第二步，按压力和复用调整驻留。** 单独关掉预读对比当前策略、诊断用较大目标和动态策略，再运行两项优化同时启用的组合。前一轮已证明批量读取能改善首次扫描，本轮验收看第二遍是否还取盘。

- 复用 [物理低水位](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-memory/src/pressure/physical.rs#L258-L309) 和 [按归属回收](https://github.com/project-trames/trames-runtime/blob/a47287d6a961cb815b7838c9a00732f633069d61/crates/trames-vfs/src/file_cache.rs#L665-L700)。先验证根组、子组和 Hosted 可用的压力来源。内存域给出可回收文件页预算，按批借还。不依靠每文件固定扩容，也不允许无限制增长。
- 候选方案为每文件有界的近期淘汰记录，短期反复读回且域内有余量才扩展，长单遍扫描限制新页驻留。冷热分层或二次机会用现有游标近似。压力下先退未消费预读和可重建冷页，跳过脏页、被引用页和映射。保留回收前物理身份复核，限制 miss 扫描量。按域跟踪跨文件公平性，避免一条扫描挤走全部热点。
- 验证 255/256/257 页、2/6/16 MiB 循环、同总量多文件、热点夹 128 MiB 扫描，叠加低内存及 cgroup 限制。预算充足时 257 页正序吞吐至少为 256 页的 80%，稳定循环设备读回接近零。大工作集增益须覆盖单文件和多文件，压力解除后能恢复。检查实际释放字节、元数据峰值、OOM、长尾和跨组归属。

**第三步，按剩余时间拆项。** 随机小读先看路径检查、打开关闭、队列及完成各占多少。若打开占主导，再单独验证按私有对象生命周期复用读句柄，覆盖 unlink 后打开、重建、并发关闭和卸载，保留首次校验和访问权限。当前异步监视器还限定操作码，不能直接把 READ_ONCE 换成 READ_AT。若等待占主导则先检查事件循环排队与唤醒。

写侧单测 WAL 帧头与数据、预分配与增长、共享与独立打开、独立文件，分开测写入和同步。原基线 Guest 八线程共享区域 48 MiB/s，独立文件 165 MiB/s，检查同 inode 的在途写等待和扩展事务。Overlay 单列已有 upper、真实 lower copy-up、whiteout 和目录操作。原空 lower 对照中 rename/unlink 约为私有路径的 1/15、1/17，不能据此归因 copy-up。禁止以降低持久性换吞吐。

共享实现跑受影响的 Apple、Linux、Guest 构建及 VFS、回收、设备短读、截断、映射、取消、信号回归。Windows 仅在已安装 Dev 验收，不切 Stable。每一步独立交付与回归，保留原始基线以便定位。

## 复现

使用基线的 Zig 0.14.1、同一 SQLite 源码及 Python 3。将 STUDY 设为本目录的绝对路径，SQL 设为含 sqlite3.c 和 sqlite3.h 的目录。在空构建目录执行下列命令。生成器仅写入本地副本，原 SQLite 与基线源码保持不变。

```sh
python3 "$STUDY/prepare.py" "$SQL/sqlite3.c" "$STUDY/../vfs.c"
zig cc -std=gnu11 -target x86_64-linux-musl -static -O2 -s -DSQLITE_OMIT_LOAD_EXTENSION -I"$SQL" probe.c sql-probe.c -o pair
zig cc -std=gnu11 -target x86_64-windows-gnu -O2 -s -DSQLITE_OMIT_LOAD_EXTENSION -I"$SQL" probe.c sql-probe.c -o pair.exe
```

按[基线步骤](../README.md#reproduction)将 Linux 二进制放入 Dev 并设置执行权限。每次使用新的工作目录名。例子中的重定向使用 cmd.exe，检查标准错误有 verified 且退出码为零。

```bat
pair.exe w1 > win-base-1.csv
pair.exe w2 ahead > win-ahead-1.csv
trames-dev env exec alpine-native -T -- /root/pair g1 > guest-base-1.csv
trames-dev env exec alpine-native -T -- /root/pair g2 ahead > guest-ahead-1.csv
```

每个环境按上面的顺序完成三对，文件名为 `{win,hosted,guest}-{base,ahead}-{1,2,3}.csv`。原始输出含基线格式的阶段总计和 io 行。io 行按顺序记录阶段、文件类型（D 主库、L 日志 WAL、J 其他）、操作（R/W/S/T/A）、偏移或截断长度、请求字节或同步标志、返回码、微秒。A 代表额外读取。比较时不含 xFileSize 等其他调用，它们的开销在阶段总时间内。

在这 18 份文件所在的独立输出目录运行 `python3 "$STUDY/summarize.py"`，核对原始调用序列和额外读序列，生成 sqlite.csv 和 order.csv。sqlite.csv 每行按整个阶段累加，含多次事务时用 ops 换算单次时间。order.csv 仅来自原始组。所附 CSV 共 144 行阶段数据、36 行顺序测试，不包含任何用户数据。
