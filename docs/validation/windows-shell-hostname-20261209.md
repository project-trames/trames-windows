# Windows shell 主机名初始化与 Firefox 启动（2026-12-09）

Alpine shell启动后UTS仍为Runtime默认trames，而镜像/etc/hostname和hosts使用localhost。
Firefox读取本机名后触发解析，主线程在1.227–3.736和3.917–6.421s两次poll等待2500ms；
每次前后均是AF_INET/DGRAM的24B查询/回答。没有解码DNS payload；结合uname/getent
及设置hostname的独立对照，确认这是配置未初始化引起的本机名解析等待。
getent hosts trames为3.949s/exit2，localhost为0.022s/exit0。原低CPU阶段不是JSON热点
或显卡性能的充分证据，这里给出具体等待调用，未把所有慢都归给这一原因。

Windows无systemd的启动分支现在通过Runtime boot::prepare_hostname，在凭据切换和
启动guest任务前导入原/etc/hostname。正常VFS路径支持目录别名；缺失、空或非法配置
保持原namespace默认。读取/关闭及原UTS权限均保留，文件/hosts/Firefox偏好不被改写。
Systemd分支继续由其init设置，未改变本轮完整Geekbench所用启动路径。
Runtime为`62f188390d8aa52cfefff5b872389c3ad6db5a4d`；新生产源码仅helper与调用点2份。

## 验证与对照

Apple、Linux真机、Windows各3项配置/路径/权限测试通过；Apple产品workspace check、
Apple/Windows targeted strict clippy通过。初次Windows脚本误启用不支持的native-code
JIT feature，已按实际产品guest-amd64配置修正，未为验证误配置修改Memory实现。
WHPX、Memory、页表、FP/YMM、vDSO逻辑未变，复用已通过的67项普通/profiler回归及
三平台共享结果。Systemd/全核GB没有重跑，复用完整32项687.027s、exit0、正常停止与
[1291/2978的上传成绩](https://browser.geekbench.com/v6/cpu/19575759)。

同一warm profile/live D-Bus/原窗口展示脚本，自动版本没有手动hostname命令。

| 场景 | 首窗 | WebGL PAGE PASS | 关闭 |
|---|---:|---:|---|
| lazy基线普通 | 12.295s | 15.804s | exit0 |
| 定向trace对照 | 12.293s | 16.052s | exit0 |
| 仅手动导入hostname对照 | 7.022s | 12.286s | exit0 |
| 最终自动初始化普通 | 6.773s | 11.283s | exit0 |
| 最终自动初始化profiler | 7.270s | 10.780s | exit0 |

所有场景均WebGL2 12帧、目标像素、RTX4070SUPER宿主plane、无contextLost通过。
移除了约5s可复现等待；首窗仍6.8–7.3s、PAGE10.8–11.3s，未达3s或3–5s全部目标。

profiler PID112764/跨度18.350687s：synchronize129432/1346.092ms，admission299731/
2236.529ms，publish168585/210.627ms，map11087/196.763ms，unmap10900/196.055ms。
register get87282/545.160ms、set435633/1324.630ms；XSAVE get63304/685.195ms、
set15914/237.513ms，checkpoint63264/1240.422ms、restore132083/408.743ms。
保留独立XSAVE计数，不把其开销隐藏在register get下降中。

[两份源码SHA、三平台日志、筛选时间线、手动/自动应用对照](windows-shell-hostname-20261209/evidence.zip)。
私有原始trace、系统ETW、原始BGRA、GB专有数据与claim key未发布；现有dev数据保留，
没有第三套安装/registry/guest。正式clean dev安装凭据另补。

正式安装核验：clean dev `31d0277a13e1226e294345d8883a6d435793979e` / Runtime
`62f188390d8aa52cfefff5b872389c3ad6db5a4d`，两份源码SHA和Mesa recipe/files一致。
自动uname -n为localhost且本机名解析成功，EGL/RTX 0.469s、60帧Vulkan 0.935s及
计时器通过；cpus=all、全部guest停止，stable组件SHA-256未变。凭据见同目录
installed-smoke/components JSON和timer CSV。
