# WHPX 性能方案 Phase 0 · 2026-12-08

只增加默认关闭的 profiler 分类，不修改映射、权限、借用或执行行为。沿用现有 dev、
Alpine、20 vCPU 与普通 Firefox WebGL 流程。有效采样 resident PID=24992，累计105.398 s，
PASS=57.230 s、正常关闭退出0；这是开启 profiler 的诊断，不能作为普通启动性能。

| 来源 | 调用数 | 累计 ms |
| --- | ---: | ---: |
| unmap 总计 | 106860 | 12870.746 |
| 借用撤销 | 7828 | 280.182 |
| 页退休 | 98908 | 12594.202 |
| 整段销毁 | 106 | 9.194 |
| map 总计 | 62241 | 5132.218 |
| 借用恢复 | 7828 | 264.211 |
| 新 Storage 登记 | 54187 | 4852.372 |
| 其中复用槽 | 44342 | 4504.516 |
| 其中 Imported | 9845 | 358.083 |
| 新 Range | 209 | 26.218 |
| synchronize | 724583 | 19744.299 |
| 版本未变的同步 | 656420 | 206.524 |
| range 退役检查 | 61390 | 27.269 |
| 页扫描 | 61390 | 1889.339 |
| 写令牌刷新 | 724583 | 14355.555 |

unmap 余18次、map余17次为控制映射；Storage新登记=Imported+复用。
admission=539656次，其中稀疏叶缺失514498、写升级25158；range路径5、保留页路径394310、
慢路径145341。pf_absent是影子叶缺失，不等于新物理分配；pf_slow包含导出前失败。
sync_write_refresh包括空循环。各层计时嵌套，多worker时间可重叠，不能相加当作墙钟。

关闭与开启 profiler 的完整 WHPX 回归均37通过、1原计时诊断ignored，strict clippy通过。
首轮关闭profiler的并行测试有短片进度断言失败（r12未前进），保留first-tests.log；
分开运行后通过，未改生产逻辑。一次安装完成前启动的诊断已停止，不计入结果。
Apple/Linux上的WHPX crate cfg编译检查通过；共享Runtime未改，Apple Memory与x86单元
测试另行核验。Linux现有pve.lan连接因host-key验证失败未执行，未绕过SSH校验。

方案中的时间不能直接折算收益，run也包含退出开销；历史ETW折叠符号不足以认定serde_json
热点。后续优先核验写令牌刷新与退休/复用；不能因vCPU数量或弱引用消失就假定GPA可安全
保持映射并复用。monitor仅CLD，并未保证所有门铃的RFLAGS=2；pending-event证明也需保留。

[分类原始数据](windows-whpx-phase0-20261208/summary.json)、
[测试及采样证据](windows-whpx-phase0-20261208/evidence.zip)。
