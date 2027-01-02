# Windows 私有卷读路径验收

[原始基线](../README.md) · [问题定位](../study/README.md) · [预读对照](ahead.csv)

## 有界预读 · 2027-01-02

固定 Windows 宿主在产品 03ff620、Runtime 1fe3a8e2 的普通构建。独立更换已安装 Dev 的 Guest 镜像。对照为 Runtime 1fe3a8e2，实验为 15a0aa5e，两个版本都关闭诊断。每次重新启动 8 vCPU、4096 MiB 的离线 WHPX Guest。70 项负载各测五对。这里比较的是同一台机器上合成文件工作量，没有使用线上服务、密钥或聊天内容。

| 项目 | 基线 | 预读 | 配对耗时比 |
|---|---:|---:|---:|
| 大行更新，ms | 583.12 | 100.19 | 17.1% |
| 重新打开后读 BLOB，ms | 355.71 | 57.15 | 16.1% |
| 插入后 checkpoint，ms | 464.96 | 171.51 | 38.0% |
| 插入，ms | 195.70 | 189.33 | 101.2% |
| 4 KiB 正序读，MiB/s | 18.64 | 117.43 | 16.2% |
| 无重复随机排列，MiB/s | 18.01 | 17.61 | 102.3% |
| 两路独立打开交错读，MiB/s | 18.14 | 109.75 | 16.9% |
| 255 页循环，MiB/s | 959.49 | 1,209.89 | 80.0% |
| 256 页循环，MiB/s | 1,001.27 | 1,238.08 | 79.8% |
| 257 页循环，MiB/s | 29.38 | 299.69 | 10.2% |
| 两个 1 MiB 范围，MiB/s | 1,086.46 | 1,218.90 | 87.3% |

顺序识别按打开文件描述保留上次读的末端。识别到第三次向前连续请求后逐步使用 4、8、16 页窗口，允许 WAL 有小间隙。一次请求等待后恢复时继续原决定。已驻留、在途、队列、EOF、I/O 限额、内存水位及祖先组限制都会截短窗口。每文件单独约束 64 个未消费的投机页。

首轮实现让队列接受的预读页立即参与换出。255 页在一个更大的文件内循环，范围外的预读挤掉了开头的页，五轮吞吐中位数从 1,137 降到 181 MiB/s。提交 15a0aa5e 将替换决策推迟到消费时，并加了保留设备引用的回归。上表使用修正后的新一轮交错对照。257 页和大循环仍需要单独解决驻留问题。窗口边界的单次读需要等整批完成。4 KiB 正序读与双流交错读的操作 p95 配对比为 1.153 和 1.195，独立小表更新为 1.123。随机读和 hot_read 分别为 0.903 和 0.940。每次小表只做 16 次更新，需在更大样本里复查。

## 复现

使用基线的 Zig 0.14.1、同一 SQLite 3.55.0 源码及原版 vfs.c。先按基线的命令在上一级目录生成两个 SQLite 目标文件及 bench 可执行文件。在此目录执行下面的命令，SQL 指向含 sqlite3.h 的目录。

```sh
for p in flow sqlops audit pressure; do
    zig cc -target x86_64-linux-musl -static -O2 -I.. -I"$SQL" -s "$p.c" ../x86_64-linux-musl.o -o "$p"
done
for p in flow sqlops; do
    zig cc -target x86_64-windows-gnu -O2 -I.. -I"$SQL" -s "$p.c" ../x86_64-windows-gnu.o -o "$p.exe"
done
```

沿用已安装的 Dev、原有的 alpine-native 和可写私有目录。Guest 启动参数为 `--kernel guest --offline --cpus 8 --memory-mib 4096`。Hosted 选择 `--kernel hosted`。把 Linux 程序传入环境并加执行权限。下面是 Guest 内一轮的命令，每个工作目录名都需要尚未存在。检查每条命令的退出码和标准错误中的 verified。Windows 原生只跑 bench.exe、flow.exe 和 sqlops.exe，用 cmd.exe 重定向。

```sh
./bench edge-dir edge >guest-bench_edge1.csv 2>guest-bench_edge1.log
./bench normal-dir >guest-bench1.csv 2>guest-bench1.log
./flow order-dir third >guest-flow_third1.csv 2>guest-flow_third1.log
./sqlops fresh-dir 20
./audit semantics-dir
./pressure memory-dir
```

- flow 按 4 KiB 读 256、257、512、1536 和 4096 页。默认两遍，third 增加第三遍。再测确定性乱序、反序、512 字节碎读、带 24 字节间隔的 WAL 步长、单个与两个独立打开文件描述上的交错流，以及 128 页热点夹 128 MiB 扫描。每组使用新文件，先写满到整 MiB 并同步。连续区间可能短于文件，故能测出多取的文件尾部。计时外采集可用的诊断项。
- sqlops 在同一进程内循环原版 database()。每次创建新数据库，保留 WAL、FULL、BLOB 内容比较、重开和 quick_check。重复五组各 20 次，阶段 p95 取 100 个单次阶段耗时中第 95 个有序值。多次小事务另看每轮的操作 p95。
- audit 在 Linux ABI 上查验 dup、独立打开、pread 的偏移、跨页覆盖、MAP_SHARED、同步、截断再扩展、打开后改名和删除重建、8 个线程的交错读取，最后逐字节核对 8 MiB。
- pressure 仅在空闲的 Dev 测试启动中以根组运行。它临时启用 cgroup v2 memory，创建专用父子组，检查 6 MiB 热读的归属、跨组命中、主动回收 512 KiB、父组 2 MiB high 和 3 MiB max 以及解除限制后的恢复。结束时移回根组并撤销本次设置。该程序会检查 OOM 事件和实际计费字节。

## 采样与统计

每个版本单独启动、测量、停止。AB、BA、AB、BA、AB 共五对，使用同一台 Windows 宿主和同一份测试程序，不清系统缓存。将每个目录命名为前缀、轮号和版本名的拼接，如 run1old、run1new。前三条命令的文件放在对应目录。用 Python 3 汇总，或直接核对已记录的 CSV。

```sh
python3 report.py run old new paired.csv
python3 report.py paired.csv
```

每一行包含固定操作数、单次字节数、前后两次的总秒数及各自的操作 p95 微秒。脚本给出吞吐或每操作耗时的中位数，并独立计算配对耗时比的中位数。比值小于 1 表示耗时降低。只有一次操作和没有记录单操作分布的项目不报告 p95 比值。吞吐按请求的有效字节计算。结果包括缓存命中，无法据此推算物理盘带宽。

诊断构建在 Runtime 的 arm_session.py 生成 Guest 镜像时加 `--read-probe`，Windows 端用 `scripts/build-gui.ps1 -Channel Dev -Release -Install -ReadProbe`。正常构建省去这两个选项。环境启动前可将 TRAMES_TEST_READ_STATS 设为已存在的独立输出目录。Guest 的 /proc/vmstat 提供 trames_ 前缀的累计计数，监视器退出时在该目录创建进程级 reads-*.csv。记录数量、字节和两端各自的时间差，不记录路径或内容。计数涵盖同一 VM 的其他活动，门铃包括异步写和屏障，宿主计时仅覆盖成功完成的 READ_ONCE。普通验收关闭诊断。
