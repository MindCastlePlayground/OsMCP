# SquirrelDisk Local

基于 [adileo/squirreldisk v2.6.1](https://github.com/adileo/squirreldisk/tree/d771c1034af4abf4d7567368a83e566156255111) 的个人维护版。保留旭日图、树状图、文件变更监视、重复文件查找和命令行扫描。上游发布的安装包不含本仓库的改动。

从 [Releases](https://github.com/CastleYu/squirreldisk/releases/latest) 下载 Windows x64 绿色版，完整解压到本地可写目录。启动 `squirreldisk.exe`，扫描时可在右上角切换旭日图和树状图。升级时退出程序并保留自己的 `portable` 目录。

## 数据会去哪里

| 操作 | 数据流向 |
| --- | --- |
| 启动、停留在首页、扫描本地目录 | 根据系统提供的磁盘与文件元数据计算空间占用。应用没有广告目录、兴趣分类、曝光和点击上报、版本查询或自更新任务。 |
| 本地查重 | 读取文件内容并在本机计算指纹。查重缓存保存在本地配置目录。 |
| 命令行查询 | 默认向标准输出写入结果。Unix 平台可通过本机 Unix 套接字复用桌面版的扫描结果，`--fresh` 强制重新扫描。 |
| 主动连接 SSH | 将命令和目标路径发往所选主机。使用已安装的助手或系统的 `find`、`du`，不会自动下载或上传程序。SSH 查重需要在服务器上预装匹配版本的 `~/.cache/squirreldisk/agent-2.6.1`。 |
| 主动使用云盘 | 打开云盘功能后才探测 rclone。点击安装会下载 rclone。授权、列目录、云端查重和备份会与对应服务通信，云备份会上传选中的文件。 |

本地扫描在读取前检查路径和挂载信息，拒绝识别出的网络共享和自动挂载，跳过遍历过程中遇到的链接、云端占位文件和部分无法确认的文件系统。Windows 会检查盘符映射和重解析点，Linux 读取内核挂载表，macOS 使用缓存的挂载信息并排除文件提供商目录。因此扫描结果可能不含这些位置的占用。

这些检查依赖操作系统提供的标记。被系统当作本地硬盘的远程块设备、扫描中途被替换的挂载、操作系统和第三方软件自身的同步行为，均超出应用能保证的范围。需要整机断网时，请在隔离网络的环境中运行。

## 构建与使用

安装稳定版 Rust。Debian 或 Ubuntu 的图形版还需 `libasound2-dev libxkbcommon-dev libwayland-dev libx11-dev`。

```sh
git clone https://github.com/CastleYu/squirreldisk.git
cd squirreldisk
cargo build --release --locked
cargo test --locked
```

Windows 桌面程序位于 `target\release\squirreldisk.exe`。在 PowerShell 里运行以下命令，可同时生成等待命令结束并显示输出的控制台入口。

```powershell
cargo build --release --locked --no-default-features --target-dir target-cli
Copy-Item target-cli\release\squirreldisk.exe target\release\squirreldisk.com
.\target\release\squirreldisk.com scan .\src --fresh --json
```

Linux 和 macOS 可运行 `./target/release/squirreldisk` 打开界面，或用 `./target/release/squirreldisk scan ./src --fresh` 输出目录用量。仅需命令行时，加上 `--no-default-features` 构建即可。

首次构建可能联网下载依赖。程序本身不检查新版本。更新时请在本仓库拉取代码、重新构建并手动替换旧文件。

## 配置与维护

个人版默认使用独立的本地配置目录，避免与上游安装版共享设置、查重缓存和进程通信。若同时安装了上游版，请使用个人版程序的完整路径启动，避免系统在 PATH 中找到旧程序。

- Windows 使用 `%LOCALAPPDATA%\SquirrelDiskLocal`。
- macOS 使用 `~/Library/Application Support/SquirrelDisk Local`。
- Linux 使用 `$XDG_CONFIG_HOME/squirreldisk-local`，未设置时使用 `~/.config/squirreldisk-local`。

可在可执行文件旁创建 `portable` 文件夹，或用 `SQUIRRELDISK_CONFIG_DIR` 指定本地配置目录。便携目录可能包含账号配置，请勿提交到仓库。系统右键菜单和命令行集成可在设置中手动启用。

维护时请保留 `origin` 指向本仓库，`upstream` 指向 [adileo/squirreldisk](https://github.com/adileo/squirreldisk)。合并上游改动后重点检查启动任务、本地遍历、查重和打包脚本。Linux CI 使用 `strace` 检查命令行扫描是否出现 IPv4、IPv6 或外部网络工具调用。

## 发布 Windows 绿色版

在 GitHub Actions 选择 **Windows portable release → Run workflow**，分支使用 `main`，填写新的正整数修订号。工作流从 Cargo.toml 读取基础版本，例如版本 2.6.1 搭配修订号 2 会发布 `local-2.6.1-2`。也可以直接推送同格式的 Git 标签。两种方式选一种即可。发版前更新 `.github/portable-notes.md`。

同一个 Windows 运行器测试、编译、打包并解压试运行，随后直接将 ZIP 和 SHA-256 校验文件上传到 Release。工作流不保存 Actions artifact 或编译缓存。普通分支推送不发布，原有 `v*` 标签仍用于跨平台打包。

## 许可

保留上游的 [AGPL-3.0-only](LICENSE) 许可。本分支的隐私相关修改始于 2026-12-17。
