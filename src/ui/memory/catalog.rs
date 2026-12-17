//! Windows process notes. Match an entire basename, never a substring or a command line.
//! Names describe expected roles only. They do not authenticate the executable.
use super::local;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Basis {
    PrivateMiB(u64),
    Compression,
    Kernel,
}

#[derive(Clone, Copy)]
pub(super) struct Profile {
    pub basis: Basis,
    pub description: (&'static str, &'static str),
    pub advice: (&'static str, &'static str),
}

impl Profile {
    pub fn description(&self) -> &'static str {
        local(self.description.0, self.description.1)
    }

    pub fn advice(&self) -> &'static str {
        local(self.advice.0, self.advice.1)
    }
}

// Each entry gives the routine review point in MiB per instance, the expected
// role, then an explanation and a low-risk way to check it. See README for scope.
pub(super) fn lookup(name: &str) -> Option<Profile> {
    use Basis::*;
    let (basis, zh, en, check_zh, check_en) = match name.to_ascii_lowercase().as_str() {
        "memory compression" => (
            Compression,
            "Windows 把较少使用的内存页压缩后留在内存中，减少磁盘读写。",
            "Windows keeps less-used pages compressed in RAM to reduce disk access.",
            "先前的内存压力可能让压缩页继续驻留。先看可用内存和提交余量，再用基线找出持续增长的应用。",
            "Pages can remain compressed after pressure eases. Check available RAM and commit headroom, then use a baseline to find growing apps.",
        ),
        "system" => (
            Kernel,
            "Windows 内核和驱动在这里执行部分工作。这个进程的私有驻留无法反映全部内核用量。",
            "The Windows kernel and drivers run work here. Private RAM for this row does not cover all kernel allocations.",
            "查看下方的分页池、非分页池和可用内存。若池持续增长，可用 PoolMon 排查驱动。",
            "Check the paged and nonpaged pools and available RAM. If a pool keeps growing, inspect driver allocations with PoolMon.",
        ),
        "registry" => (
            PrivateMiB(64),
            "Windows 在这里管理注册表数据所用的内存。",
            "Windows accounts for registry data in this process.",
            "安装软件或加载用户配置可能增加驻留。等操作结束后，比较可用内存和此项的变化。",
            "Installs and profile loading can raise residency. Compare this row and available RAM after the work finishes.",
        ),
        "explorer.exe" => (
            PrivateMiB(256),
            "资源管理器负责桌面、任务栏和文件夹窗口。",
            "File Explorer manages the desktop, taskbar and folder windows.",
            "缩略图、预览或外壳扩展可能占用内存。关闭预览窗格和多余窗口，再比较私有提交。",
            "Thumbnails, previews or shell extensions can add memory. Close the preview pane and unused windows, then compare private commit.",
        ),
        "dwm.exe" => (
            PrivateMiB(128),
            "桌面窗口管理器将各窗口的画面合成为桌面。",
            "Desktop Window Manager combines window surfaces into the desktop.",
            "多屏、高分辨率或大量动态窗口可能增加开销。减少动态窗口后复查，并单独查看 GPU 内存。",
            "Multiple displays, high resolutions or moving windows may add overhead. Reduce animated windows and check GPU memory separately.",
        ),
        "svchost.exe" => (
            PrivateMiB(128),
            "Windows 服务宿主。不同 PID 可以承载不同的后台服务。",
            "Service Host runs Windows services. Each PID can host a different set.",
            "更新或网络服务可能正忙。在任务管理器的「详细信息」中右击此 PID，选「转到服务」再逐项排查。",
            "Update or network services may be busy. In Task Manager, right-click this PID in Details and choose Go to service(s).",
        ),
        "msmpeng.exe" => (
            PrivateMiB(1024),
            "Microsoft Defender 防病毒引擎负责实时防护和文件扫描。",
            "The Microsoft Defender Antivirus engine scans files and provides real-time protection.",
            "全盘扫描、解压或构建可能触发密集检查。查看扫描状态，结束后复查。若反复出现，可用 Defender 性能分析器定位热点。",
            "Scans, extraction or builds can trigger many checks. Recheck when scans finish. For recurring spikes, use Defender Performance Analyzer.",
        ),
        "searchindexer.exe" => (
            PrivateMiB(128),
            "Windows 搜索索引器维护文件及其内容的搜索索引。",
            "Windows Search maintains an index of files and their contents.",
            "大量文件变化或索引重建可能增加占用。在「索引选项」查看进度和范围，完成后再比较。",
            "File changes or an index rebuild may add load. Check progress and scope in Indexing Options, then compare after indexing finishes.",
        ),
        "searchprotocolhost.exe" | "searchfilterhost.exe" => (
            PrivateMiB(64),
            "Windows 搜索在独立进程里读取文件或提取可索引的内容。",
            "Windows Search uses these workers to read items and extract indexable content.",
            "大文档或第三方筛选器可能增加开销。查看正在索引的位置，观察同类文件处理完后是否回落。",
            "Large documents or third-party filters may add overhead. Check indexed locations and compare after that batch finishes.",
        ),
        "searchhost.exe" | "searchapp.exe" => (
            PrivateMiB(256),
            "Windows 搜索界面显示查询和结果。",
            "The Windows Search interface displays queries and results.",
            "搜索结果或预览可能保留在内存中。关闭搜索面板，等待片刻后观察私有驻留。",
            "Results and previews may remain in RAM. Close the search panel, wait briefly and recheck the private working set.",
        ),
        "wmiprvse.exe" => (
            PrivateMiB(128),
            "WMI 提供程序宿主为管理和监控工具查询系统信息。",
            "WMI Provider Host answers system queries from management and monitoring tools.",
            "大范围或高频查询可能积压。对照监控工具的刷新频率，在 WMI-Activity 日志里查找相关客户端 PID。",
            "Large or frequent queries can accumulate. Check polling intervals and look for client PIDs in the WMI-Activity event log.",
        ),
        "lsass.exe" => (
            PrivateMiB(128),
            "本地安全机构负责登录验证和安全策略。",
            "Local Security Authority handles sign-in checks and security policy.",
            "大量身份验证或会话可能增加开销。核对登录事件和会话数量，避免结束这一关键进程。",
            "Authentication or session activity may add load. Review sign-in events and session counts. Leave this critical process running.",
        ),
        "services.exe" => (
            PrivateMiB(64),
            "服务控制管理器负责启动和管理 Windows 服务。",
            "Service Control Manager starts and manages Windows services.",
            "服务反复启动或安装可能增加占用。查看系统日志中的服务控制管理器事件，保留此进程运行。",
            "Service churn or installation can raise usage. Check Service Control Manager events in the System log and leave this process running.",
        ),
        "csrss.exe" => (
            PrivateMiB(32),
            "客户端/服务器运行时子系统处理 Windows 会话中的系统任务。",
            "Client Server Runtime handles system work for Windows sessions.",
            "会话频繁切换可能增加开销。核对登录会话和事件日志，保留此关键进程运行。",
            "Session churn can raise usage. Review active sessions and event logs. Leave this critical process running.",
        ),
        "winlogon.exe" => (
            PrivateMiB(32),
            "Windows 登录程序处理登录、锁定和用户会话切换。",
            "Windows Logon handles sign-in, locking and session changes.",
            "会话切换或登录组件可能带来短时增长。切换结束后复查登录事件，保留此进程运行。",
            "Sign-in components or session changes may cause spikes. Review sign-in events after the change and leave this process running.",
        ),
        "runtimebroker.exe" => (
            PrivateMiB(64),
            "运行时代理协调应用对系统资源的访问权限。",
            "Runtime Broker mediates app access to system resources.",
            "应用启动、通知或权限请求可能增加占用。逐个关闭刚打开的应用，观察对应实例。",
            "App launches, notifications or permission requests may add load. Close recently opened apps individually and watch this instance.",
        ),
        "shellexperiencehost.exe" | "sihost.exe" => (
            PrivateMiB(128),
            "Windows 桌面外壳负责部分系统界面和交互。",
            "Windows Shell handles parts of the desktop interface and interactions.",
            "通知、背景切换或界面刷新可能增加开销。关闭相关面板，待界面静止后再观察。",
            "Notifications, background changes or redraws may raise usage. Close the panels and recheck when the desktop is idle.",
        ),
        "startmenuexperiencehost.exe" => (
            PrivateMiB(128),
            "开始菜单宿主显示固定应用和推荐内容。",
            "Start Menu Experience Host displays pinned apps and suggested content.",
            "图标和推荐内容刷新可能增加缓存。关闭开始菜单后观察，检查是否每次打开都继续增长。",
            "Icon and content refreshes can add cache. Close Start and check for repeated growth on each open.",
        ),
        "applicationframehost.exe" => (
            PrivateMiB(128),
            "应用程序框架宿主承载部分 Windows 应用的窗口框架。",
            "Application Frame Host provides window frames for some Windows apps.",
            "打开多个应用窗口可能增加开销。关闭不用的应用窗口，再比较此 PID 的变化。",
            "Multiple windows may add overhead. Close unused app windows and compare this PID again.",
        ),
        "spoolsv.exe" => (
            PrivateMiB(64),
            "打印后台处理程序管理等待打印的作业。",
            "Print Spooler manages queued print jobs.",
            "大型文档或卡住的任务可能占用内存。检查打印队列和打印机状态，队列清空后再比较。",
            "Large or stalled jobs can retain memory. Check the print queue and printer status, then compare after the queue drains.",
        ),
        "audiodg.exe" => (
            PrivateMiB(64),
            "Windows 音频设备图形隔离进程处理音频流和音效。",
            "Windows Audio Device Graph Isolation processes audio streams and effects.",
            "多路音频或音效插件可能增加开销。暂停播放、通话或录音，逐个核对正在使用的设备和音效。",
            "Concurrent streams or effects may add overhead. Pause playback, calls or recording and check active devices and effects individually.",
        ),
        "ctfmon.exe" | "textinputhost.exe" => (
            PrivateMiB(128),
            "系统文本输入组件支持输入法、语言切换和输入面板。",
            "System text input components support input methods, languages and input panels.",
            "候选词、表情或触摸键盘可能产生缓存。收起输入面板，切换输入法后观察是否回落。",
            "Suggestions, emoji or the touch keyboard may add cache. Close the panel and compare after switching input methods.",
        ),
        "fontdrvhost.exe" => (
            PrivateMiB(32),
            "用户模式字体驱动宿主负责处理字体。",
            "User-mode Font Driver Host processes fonts.",
            "字体较多的文档可能增加开销。关闭近期打开的文档后比较，检查是否只在特定字体下发生。",
            "Font-heavy documents may increase usage. Close recent documents and check whether a particular font triggers it.",
        ),
        "taskhostw.exe" => (
            PrivateMiB(64),
            "Windows 任务宿主运行由系统调度的后台任务。",
            "Windows Task Host runs scheduled background work.",
            "维护任务可能临时增加用量。对照任务计划程序中的运行时间，等该任务完成再比较。",
            "Maintenance can cause temporary growth. Check the Task Scheduler timeline and compare when the job completes.",
        ),
        "securityhealthservice.exe" => (
            PrivateMiB(64),
            "Windows 安全中心服务汇总设备防护状态。",
            "Windows Security Health Service reports device protection status.",
            "防护状态更新可能增加开销。查看 Windows 安全中心的状态和更新记录，稍后复查。",
            "Protection status updates may add load. Check Windows Security and update history, then recheck later.",
        ),
        "conhost.exe" => (
            PrivateMiB(32),
            "控制台窗口宿主为命令行程序提供控制台服务。",
            "Console Window Host provides console services to command-line programs.",
            "大批输出或较长滚动缓冲可能增加开销。找出对应终端，待输出停止后比较该实例。",
            "Heavy output or long scrollback can add memory. Identify the associated terminal and recheck when output stops.",
        ),
        "dllhost.exe" => (
            PrivateMiB(64),
            "COM 代理在独立进程中运行组件，例如缩略图处理程序。",
            "COM Surrogate runs components such as thumbnail handlers in a separate process.",
            "媒体缩略图或预览组件可能在处理大文件。暂停预览，对比不同文件夹下的用量。",
            "Media previews may be processing large files. Pause previews and compare usage across folders.",
        ),
        "mousocoreworker.exe" | "tiworker.exe" | "trustedinstaller.exe" => (
            PrivateMiB(256),
            "Windows 更新和组件维护进程参与更新检查、安装或清理。",
            "Windows servicing workers check, install or clean up updates.",
            "更新安装或清理可能使用临时缓冲。查看 Windows 更新进度和历史，完成后复查，避免中断安装。",
            "Updates or cleanup may need temporary buffers. Check Windows Update progress and history, then recheck when servicing finishes.",
        ),
        _ => return None,
    };
    Some(Profile {
        basis,
        description: (zh, en),
        advice: (check_zh, check_en),
    })
}
