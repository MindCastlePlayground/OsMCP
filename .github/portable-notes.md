在 SquirrelDisk 首页选择「内存分析」或启动 `squirreldisk.exe --memory`。右侧可核对选中进程的内存区域与页属性。独立的 `memory-mcp.exe` 用标准输入输出提供内存工具，启动时无需打开桌面。运行 `memory-mcp.exe --once --redact` 可查看不含进程名的单次快照。

### Windows x64 绿色版

下载名称以 `Windows-x64.zip` 结尾的压缩包，完整解压到本地可写目录，双击 `squirreldisk.exe` 启动。保留 `squirreldisk.com` 和 `portable` 文件夹。更新前退出程序，保留自己原有的 `portable` 配置和缓存。可用同名 `.sha256` 文件校验下载内容。

在解压目录打开 PowerShell，运行 `.\squirreldisk.com scan . --json --fresh` 可直接获取目录用量。命令行版本号沿用上游版本，个人版修订号见发布标题。

### 数据边界

- 本地磁盘分析和查重移除了广告、使用统计和自动更新。
- 本地扫描跳过可识别的网络挂载、重解析点和云端占位文件。
- SSH、rclone 仅在主动使用时启动。SSH 查重需预先安装匹配版本的助手。
- 手动连接 SSH、使用云盘或下载 rclone 会联网。云端备份会上传选中的文件。使用过的便携目录可能含个人配置，请勿分享。
