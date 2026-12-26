# OsMCP

Windows x64 桌面提供实时性能、内存分析和磁盘扫描。独立的 `memory-mcp.exe` 通过标准输入输出提供七个内存工具，可在桌面关闭时单独运行。两端复用 [Rust 内存库](crates/memory)，各自采样，快照 ID 在本进程内有效。Linux 和 macOS 保留原来的磁盘功能。

## 查看 CPU、GPU 和显存

在首页点「实时性能」或按 Ctrl+P。也可运行 `squirreldisk.exe --performance` 直接打开，加 `--redact` 隐藏进程名。曲线保留最近 60 秒，指向曲线可查看历史读数。点击卡片标题或表头按该项排序，再点表头切换方向。按 Ctrl+F 搜索进程名或完整 PID，空格冻结或继续，Esc 回到首页。

- CPU 按所有逻辑处理器的忙碌时间占比计算。每 250 毫秒读取整机与各核心，每约一秒批量更新进程。进程按 PID 和创建时间匹配，新进程需要两个样本。
- GPU 每 500 毫秒用同一组 Windows 性能计数器批量读取负载和内存，按显卡标识匹配硬件。点击 GPU 卡片右上角的编号切换显卡。每张卡独立保留历史，进程、显存和引擎同时切换。热插拔显卡后请重新进入该页。
- GPU 利用率取最忙引擎的读数。专用显存容量取自 DXGI，共享内存指显卡使用的系统内存。进程可能共用分配，逐行相加可能超过整卡用量。尚无有效读数时显示「—」。驱动缺少计数器时，CPU 数据仍可独立刷新。
- 两个采集线程各自最多保留一份待读取结果。冻结、最小化或离开页面时停止采集。界面只绘制当前可见的进程行。

## 管理员模式

普通权限下，首页、内存分析和实时性能页右上方有「管理员模式」。点击后由 Windows 请求授权，成功后重新打开当前页面，原窗口关闭。未保存的扫描会话、基线和曲线会重置。取消时保持原窗口。已具有管理员权限时按钮隐藏。

设置中的「默认以管理员身份启动」初始关闭，打开后从下次启动桌面程序起生效。取消授权仍可以普通权限继续使用。命令行扫描和独立 MCP 服务不受这个开关影响。

## 切换磁盘图表

扫描后，在右上角选择旭日图、饼图、环形图或树状图。切换时沿用当前目录和扫描结果。窗口较窄时只显示图标，将指针停在图标上可查看名称。设置页的主题预览会跟随当前图表。

饼图和环形图显示当前目录下第一层的占比。点击文件夹扇区可以进入下一级，左上角箭头可以返回。扫描整卷时，根目录的百分比包含可用空间。进入文件夹后，分母改为该文件夹的大小。小扇区可悬停查看名称和用量。

## 从桌面看内存

启动 `squirreldisk.exe`，在首页点击「内存分析」或按 Ctrl+M。也可以运行 `squirreldisk.exe --memory` 直接进入。加 `--redact` 可隐藏进程名，同时停用路径查询和按名称匹配的进程说明。内存页可切换趋势图、饼图和环形图。彩色部分表示已使用的比例，灰色部分表示余量。内存和磁盘的图表偏好分别保存。

1. 左卡显示已用物理内存占总量的比例，可用内存包含可回收的待机页。右卡显示系统提交量占提交上限的比例。趋势图覆盖最近一分钟，悬停可查看采样值。
2. 按 Ctrl+F 输入名称筛选，或输入完整的数字 PID 精确查找。用上下键选择进程。右侧显示可执行文件的路径，长路径悬停可看全文。点击「打开位置」可在资源管理器中选中文件，也可以直接「复制路径」。脚本进程显示解释器的路径。受保护的进程可能无法读取路径，部分系统条目没有独立程序文件。
3. 点「设为基线」后，表格默认按「提交变化」降序排列。点「驻留变化」可按独占物理内存的增量排序。横条长度表示该列增减的绝对值。标有「新增」的进程从零起算，按当前全额参与排序。身份无法确认时显示「—」并排在变化列末尾。「清除基线」移除对照，保留当前读数。
4. 「冻结」暂停图表和列表刷新，程序照常运行。点「继续」或按空格键恢复，基线仍然有效。将鼠标停在这些按钮上可看当前操作的说明。Esc 返回磁盘页。
5. 「复核并查看内存区域」读取所选进程此刻的计数器和区域属性，不改变冻结的快照。复核、复制和打开位置都会重新检查 PID 和创建时间，防止 PID 重用后误操作。

两张卡底部的合计包含本次快照中的全部进程，搜索和筛选不会改变合计。差值按字节计算，显示时四舍五入。将鼠标停在合计行或表头可查看说明。

- **物理内存差值** = 已用物理内存 − 各进程私有驻留之和。内核、共享驻留页和部分缓存等都可能占用这部分内存。系统缓存包含待机页，不能将其全额计入差值。
- **系统提交差值** = 系统提交量 − 各进程私有提交之和。内核和共享提交等也需要系统提供内存保证。提交量不代表当前实际占用的物理内存。

### 查看内存差值的来源

点击卡片底部的「差值」打开分项。点击「当前」「占差值」或「变化」排序，再点一次可反向排序。「设为基线」保留当时的读数，「冻结」暂停自动采样。按 Esc 或点击左上角「进程」返回。

- **实时分项**按每个快照计算。物理内存使用分页池的驻留量，系统提交使用整个分页池。未归属量等于差值减去有读数的分项，可能受计数器重叠和采样时间影响。未读取的分项显示「未读取」，前后覆盖范围不同时不计算未归属增量。
- **池标签**按 Windows 的分配标签查看内核池用途。点击分页池或非分页池可切换。标签按整个池统计，包含分页池未驻留的部分。安装了 Windows 调试工具时，可悬停查看本机 `pooltag.txt` 的组件说明。一个标签可能由多个驱动使用。
- **按应用**合并同名进程。点击卡片的私有合计，查看各应用在该项私有总量中的占比。切到池用量时，占比的分母为整个池，Windows 未记到具体进程的部分单列。池标签和进程记账是同一批分配的两个视角，不能相加。共享页也无法按引用次数分摊给各应用。
- **物理页复核**按物理页用途单独采样，区分文件映射、页表、内核栈、驱动锁定页等。复核通常需要数秒，显示快照的采样时间和对应差值。物理页与实时分项有重叠，分开查看。未识别的用途代码保留为「未归属用途」，私有页定义和采样时点造成的差额单列为「口径与采样差」。先打开复核结果再设为基线，下一次「重新核对」可比较两次复核的变化。

重新统计物理页需要 Windows 性能分析权限。普通权限可以直接查看已有的本机快照。也可以在已具备该权限的 PowerShell 7 中进入绿色版目录，执行 `./memory-mcp.exe --physical-pages | Set-Content -Encoding utf8NoBOM ./portable/physical-pages.json`，再点「重新核对」。文件只含字节数和采样时间。分享绿色版时请排除自己的 `portable` 目录。

例如，系统为某个进程承诺了 200 MiB 私有内存（私有提交），其中只有 80 MiB 正在物理内存中由它独占（私有驻留）。如果另有 40 MiB 可共享内存驻留，它的工作集就是 120 MiB。三列有重叠，不能直接相加。多个进程的工作集相加也可能重复计算共享页。两次读数只能说明变化，不能确诊泄漏。

## 系统进程的内存参考

选中常见的系统进程后，右侧显示[进程用途、参考值和排查建议](src/ui/memory/catalog.rs)。参考值按**单个进程的私有驻留**计算。一个名称可对应多个进程，例如不同的 [Windows 服务宿主](https://learn.microsoft.com/en-us/windows/application-management/svchost-service-refactoring)可能承载不同服务。名称只能提示常见用途，无法证明文件来源。

| 进程 | 常态参考 | 繁忙或高压力参考 | 超出后先看什么 |
| --- | ---: | ---: | --- |
| svchost.exe | 128 MiB | 256 MiB | 在任务管理器的「详细信息」里按 PID 转到对应服务 |
| explorer.exe | 256 MiB | 512 MiB | 缩略图、预览窗格、多余窗口和外壳扩展 |
| MsMpEng.exe | 1 GiB | 2 GiB | 扫描进度、近期解压或构建，必要时使用 [Defender 性能分析器](https://learn.microsoft.com/defender-endpoint/tune-performance-defender-antivirus) |
| Memory Compression | 物理内存的 5% | 物理内存的 10% | 可用内存、提交余量和近期增长的应用 |

这些值是结合 Windows 10 短时采样、为不同用途预留余量后设定的排查起点，并非 Windows 官方限额或统计得到的正常区间。将鼠标停在卡片上，可分别查看该进程本次运行期间两档的实测范围和样本数。超过当前参考值时，列表会标记该进程，卡片给出可能原因和建议。点搜索框旁的「高于参考」可集中查看这些进程，再点一次恢复原列表。实测峰值不会自动抬高参考线。

- 普通进程在最近 15 秒内，读写达到 1 MiB/s 或 CPU 用量达到一个逻辑核心的 5% 时使用繁忙档。首帧或采样中断后，需等到下一份连续样本才能判断负载，此时仅对高于两档的读数标记提醒。
- Memory Compression 依据本机可用物理内存和提交余量分档。任一项低于对应总量的 10% 时使用高压力档。这里显示的是该条目的私有驻留，与系统压缩存储量的统计口径不同。System 的私有驻留无法代表内核整体用量，建议结合分页池和非分页池查看。
- 单次升高可能来自扫描、缓存或临时任务。操作结束后观察是否回落，结合基线检查[私有提交是否持续增长](https://learn.microsoft.com/en-us/windows-hardware/drivers/debugger/using-performance-monitor-to-find-a-user-mode-memory-leak)。程序位置和参考卡仅在桌面显示，不会加入 MCP 返回值。

## 独立内存 MCP

在支持 stdio 的客户端中填写可执行文件的绝对路径。下面是常用的 JSON 配置，按解压位置修改路径。

```json
{
  "mcpServers": {
    "osmcp-memory": {
      "command": "C:\\Tools\\OsMCP\\memory-mcp.exe",
      "args": ["--redact"]
    }
  }
}
```

默认按需取样。去掉 `--redact` 可让客户端看到进程短名，增加 `--observe` 以每秒一次的频率在内存记录历史。运行 `memory-mcp.exe --once --redact` 可直接打印一次匿名概览。服务不需要桌面进程、额外运行时或内核驱动。

| 工具 | 如何使用 |
| --- | --- |
| `mem_overview` | 获取两项余量、内核池、按私有驻留排序的前五和待核实零值。默认复用 1 秒内的读数，`max_age_ms=0` 要求采新样本，`pin=true` 保留基线。 |
| `mem_top` | 指定 `snapshot_id`。可选 `sort_by` 为 `private_ws`、`private_commit`、`ws`，`group_by` 为 `process`、`name`、`tree`。先按 `filter` 匹配名称或 PID，再聚合。翻页沿用原参数并传 `cursor`。默认 5 项，最多 50 项。 |
| `mem_process` | 传同帧的 `snapshot_id` 和 `process_ref`。用 `verify=true` 另读一次 EX2 计数并返回可用性与时间。 |
| `mem_breakdown` | `scope=system` 读取页列表，`regions` 和 `pages` 还需进程引用。只返回摘要，不返回虚拟地址或内存内容。 |
| `mem_diff` | 传先后的 `before_id` 与 `after_id`。按 PID 和创建时间识别进程，给出增长、下降、新增、消失和无法比较的记录。 |
| `mem_history` | 指定 `points` 取最近 1 至 600 点。观察模式下，传 `process_ref` 和 `watch=true` 可开始关注该进程。后续使用原引用查询。事前未记录时返回 `not_recorded`。 |
| `mem_forget` | 指定 `snapshot_id` 释放本会话快照，或传 `history=true` 清空时间序列和关注列表。不会操作其他进程或系统缓存。 |

每次会话最多保留最近两份普通快照（30 秒）和两份固定基线（30 分钟），超出缓存估算上限 32 MiB 时拒绝保留。过期引用会返回错误。观察模式仅记录整机和最多 16 个指定进程。活体深查对同一句柄复核身份，一次最多查询 4,096 个区域、65,536 个页，循环时间预算 500 ms。请检查 `partial`、原因和页覆盖范围。压缩存储统计目前返回不可用。

所有工具均提供输出模式和结构化对象。容量单位为字节，时间戳为 Unix 毫秒。进程名是外部数据。服务仅访问本机计数器、内存区域元数据和页属性，不读取命令行、环境变量、窗口标题或内存内容。客户端会接收查询结果，请根据客户端的数据处理方式决定是否隐藏名称。磁盘 MCP 继续由 [DiskMCP](https://github.com/MindCastlePlayground/DiskMCP) 独立提供。

## 上游与版本引用

此仓库独立维护。下列链接固定到集成或调研时使用的版本，便于查阅原实现和许可。

| 项目 | 版本与来源 | 本仓库的使用方式 |
| --- | --- | --- |
| SquirrelDisk | [adileo/squirreldisk v2.6.1](https://github.com/adileo/squirreldisk/tree/d771c1034af4abf4d7567368a83e566156255111) · [CastleYu/squirreldisk 2.6.1-2](https://github.com/CastleYu/squirreldisk/tree/5f2fabf4407f8727a21f9702f9d52ef529d84280) | 沿用原有磁盘功能、隐私修改和提交历史，直接扩展 egui 桌面。保留 AGPL-3.0-only。 |
| Ferrotop | [Freeflite/Ferrotop 0.7.0](https://github.com/Freeflite/Ferrotop/tree/775e0b427315bb73be3a82bb6aa054d6c2375267) | [ferrotop-sys 子集](crates/ferrotop-sys) 保留内存计数器、进程枚举和缓冲区检查，移除逐线程解析与控制功能。[MIT 许可](crates/ferrotop-sys/LICENSE)。 |
| Argus | [0.8.0](https://github.com/Ray-lea/Argus/releases/tag/v0.8.0) · [源码 9d38a50](https://github.com/Ray-lea/Argus/tree/9d38a50d4de810d5ab83042616555cce244fedb0) | 参考只读查询和按需下钻设计。 |
| System Informer | [4eae94e](https://github.com/winsiderss/systeminformer/tree/4eae94e1156a472b92e3e81c95b501442e4402fd) | 参考区域、页列表和工作集属性的分层方式。 |
| memtaskman | [c635a26](https://github.com/Yogpod/memtaskman/tree/c635a26cf8dcc0f17a24a587d65f7a680297b9bc) | 参考驻留、提交和缺失原因的解释方式。 |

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
git clone https://github.com/MindCastlePlayground/OsMCP.git
cd OsMCP
cargo build --release --locked -p squirreldisk -p memory-mcp
cargo test --workspace --locked
```

Windows 桌面程序位于 `target\release\squirreldisk.exe`。在 PowerShell 里运行以下命令，可同时生成等待命令结束并显示输出的控制台入口。

```powershell
cargo build --release --locked --no-default-features --target-dir target-cli
Copy-Item target-cli\release\squirreldisk.exe target\release\squirreldisk.com
.\target\release\squirreldisk.com scan .\src --fresh --json
```

Linux 和 macOS 可运行 `./target/release/squirreldisk` 打开界面，或用 `./target/release/squirreldisk scan ./src --fresh` 输出目录用量。仅需命令行时，加上 `--no-default-features` 构建即可。

首次构建可能联网下载依赖。程序本身不检查新版本。更新时请在本仓库拉取代码、重新构建并手动替换旧文件。

### 后台检查 egui 界面

在仓库根目录运行 [visual-test.ps1](scripts/visual-test.ps1)。它用 [egui_kittest](https://docs.rs/egui_kittest/0.36.2/egui_kittest/) 调用桌面程序的同一套界面代码，把输入事件交给测试上下文，用 wgpu 离屏渲染 PNG。测试不会启动桌面窗口、移动系统鼠标或要求前台焦点。第一次运行会编译可选的 `visual-tests` 依赖。

```powershell
.\scripts\visual-test.ps1
.\scripts\visual-test.ps1 -Scene memory,memory-filter
.\scripts\visual-test.ps1 -Scene performance,performance-adapter,performance-frozen,admin-settings
.\scripts\visual-test.ps1 -LivePerformance
.\scripts\visual-test.ps1 -Scene home,settings -Size 860x560 -Scale 1.5 -Language en -Theme Paper
```

| 场景 | 检查内容 |
| --- | --- |
| `home`、`settings` | 首页、点击齿轮、用 Esc 关闭设置 |
| `dupes`、`sunburst`、`treemap` | 模拟查重结果、点击扫描、等待旭日图稳定、切换树状图 |
| `memory`、`memory-detail`、`memory-error` | Windows 内存趋势、点击私有驻留进入明细、刷新失败后保留数据 |
| `memory-filter`、`memory-empty` | Windows 内存页按 Ctrl+F 搜索，分别验证匹配两条和零条记录 |
| `performance`、`performance-adapter`、`performance-frozen` | 进入性能页，按 GPU 和显存排序，切换适配器，冻结后按空格继续 |
| `performance-loading`、`performance-empty`、`performance-error` | 检查预热、无匹配项、显卡读数出错时的 CPU 展示和重试入口 |
| `admin-settings`、`admin-cancel`、`admin-elevated` | 切换启动偏好，检查序列化，模拟取消和成功提权，不调用系统授权窗口 |

两个实机场景需显式选择，只允许 Capture 模式。`-Scene admin-native` 读取运行测试的 Windows 进程令牌，核对按钮是否可见。`-LivePerformance` 使用真实采集线程约 9 秒，需要可用的 GPU 计数器。控制台显示采样间隔、耗时和线程累计 CPU 时间，截图隐藏进程名。线程开销按全部逻辑处理器归一化，排除首次初始化和绘图，短时间读数受系统计时精度影响。

默认运行全部场景，使用简体中文、Hazelnut 主题和 1180×760 逻辑尺寸。`-Scale` 控制每个逻辑点的像素数。截图写到 `target/visual-tests/current/`，按系统、语言、主题、尺寸和缩放分目录。再次运行只覆盖所选场景。

需要检查回归时，在改动前确认画面并建立本地基准，改动后用相同参数比对。

```powershell
.\scripts\visual-test.ps1 -Mode Update -Scene memory,settings
.\scripts\visual-test.ps1 -Mode Check  -Scene memory,settings
```

`Check` 缺少基准或发现超出容差的变化时会失败。到 `target/visual-tests/baseline/` 查看基准、`*.new.png` 和同尺寸变化的 `*.diff.png`。只有 `Update` 会换掉基准。基准保存在本机，`cargo clean` 会清除它。比对时保持系统字体和渲染环境一致。

磁盘、重复文件和进程都使用固定样本。测试依赖可用的 wgpu 适配器，旭日图走应用的 CPU 绘制路径。原生文件选择器、窗口定位和 OpenGL 着色器效果需要单独验证。扩展场景时，在 [src/visual.rs](src/visual.rs) 注册名称，用控件 ID 触发操作，断言状态后调用 `shots.save`。涉及外部程序或系统数据时，为新操作提供模拟数据。

## 配置与维护

个人版默认使用独立的本地配置目录，避免与上游安装版共享设置、查重缓存和进程通信。若同时安装了上游版，请使用个人版程序的完整路径启动，避免系统在 PATH 中找到旧程序。

- Windows 使用 `%LOCALAPPDATA%\SquirrelDiskLocal`。
- macOS 使用 `~/Library/Application Support/SquirrelDisk Local`。
- Linux 使用 `$XDG_CONFIG_HOME/squirreldisk-local`，未设置时使用 `~/.config/squirreldisk-local`。

可在可执行文件旁创建 `portable` 文件夹，或用 `SQUIRRELDISK_CONFIG_DIR` 指定本地配置目录。便携目录可能包含账号配置，请勿提交到仓库。系统右键菜单和命令行集成可在设置中手动启用。

运行 `cargo run --locked --release -p osmcp-memory --example verify` 可在 Windows x64 测量全机采样和 EX2 一致率。只打印匿名汇总。Linux CI 使用 `strace` 检查命令行扫描是否出现 IPv4、IPv6 或外部网络工具调用。

## 发布 Windows 绿色版

在 GitHub Actions 选择 **Windows portable release → Run workflow**，分支使用 `main`，填写新的正整数修订号。工作流从 Cargo.toml 读取基础版本，例如版本 2.6.1 搭配修订号 2 会发布 `local-2.6.1-2`。也可以直接推送同格式的 Git 标签。两种方式选一种即可。发版前更新 `.github/portable-notes.md`。

同一个 Windows 运行器测试、编译、打包并解压试运行，随后直接将 ZIP 和 SHA-256 校验文件上传到 Release。工作流不保存 Actions artifact 或编译缓存。普通分支推送不发布，原有 `v*` 标签仍用于跨平台打包。

## 许可

保留上游的 [AGPL-3.0-only](LICENSE) 许可。本分支的隐私相关修改始于 2026-12-17。
