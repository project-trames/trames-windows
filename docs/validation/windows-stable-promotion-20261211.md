# Windows Stable 提升 · 2026-12-11

已将完整验收后的 Dev 原始构建提升到现有 Stable 安装，没有重新编译或改写被测提交身份。

- 产品源码：`3ad1d4b223badcf97f6f4e3b94c6ca8b2ff6711e`。
- Runtime：`62a38eebc5d9385c264212e56937830524acf808`。
- 命令：`scripts/install.ps1 -Channel Stable -PromoteStable -SourceDirectory target/dev`，退出 0。
- Stable 核心 CLI、WinUI EXE/DLL、GPU DLL 的 SHA-256 与已验收 Dev 完全一致。
  安装通道标记为 stable，`--version` 显示 `trames-windows 0.1.0 (stable)`。
  构建来源 metadata 保留 dev 和原始源码 revision；installation 通道为 stable。
- Stable 原有 1 个 guest 的配置保持不变；Dev 程序和 2 个 guest 配置保持不变。
  所有 guest 结束时均停止，没有新增部署、registry 或数据副本。
- Stable doctor、原始 CLI 三组断言（子进程、1 MiB 背压/二进制 stdin、阻塞 stdin 退出取消）通过。
- 真实交互桌面 WinUI `--no-tray` 创建标题 `Trames` 的主窗口并正常退出。
  初次脚本误将默认 close-to-tray 不退出进程当作失败，原始错误保留；核对 Stable
  `close_to_tray=true` 后，使用已有开关补测，没有修改用户偏好或产品代码。

复用[完整 Windows 验收及其已记录限制](windows-full-20261211.md)，没有因为通道提升
重复运行 14,606 项 gVisor 或完整 CPU/GPU 验收。

[脱敏安装与检查证据](windows-stable-promotion-20261211/evidence.zip) /
[SHA-256](windows-stable-promotion-20261211/evidence.sha256)。归档不包含环境配置或令牌。
