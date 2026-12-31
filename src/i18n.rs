//! Translate application chrome only. Protocol keywords, remote prompts, file
//! names and terminal output must not be interpreted as UI strings.
use serde_json::Value;
use std::sync::OnceLock;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Chinese,
}
impl Language {
    pub fn from_settings(settings: &Value) -> Self {
        static LOCALE: OnceLock<String> = OnceLock::new();
        Self::resolve(
            settings["language"].as_str(),
            LOCALE.get_or_init(|| sys_locale::get_locale().unwrap_or_default()),
        )
    }
    fn resolve(setting: Option<&str>, system: &str) -> Self {
        let tag = match setting {
            Some("en") => "en",
            Some("zh-CN" | "zh" | "zh-Hans") => "zh",
            _ => system,
        };
        if tag
            .split(['-', '_'])
            .next()
            .is_some_and(|s| s.eq_ignore_ascii_case("zh"))
        {
            Self::Chinese
        } else {
            Self::English
        }
    }
    pub fn status(self, text: &str) -> String {
        let translated = self.tr(text);
        if translated != text {
            return translated.into();
        }
        if self == Self::Chinese {
            if let Some(name) = text.strip_suffix(" · Ctrl Shift P for details") {
                return format!("{name} · 按 Ctrl Shift P 查看详情");
            }
            for (from, to) in [
                ("Saved ", "已保存到 "),
                ("Migration failed · ", "迁移失败 · "),
                ("SSH reconnect ", "SSH 正在重连 "),
                ("Missing field ", "缺少字段 "),
                ("Expected ", "请输入 "),
            ] {
                if let Some(rest) = text.strip_prefix(from) {
                    let reason = rest
                        .strip_suffix("SSH connection lost")
                        .map(|prefix| format!("{prefix}SSH 连接中断"));
                    return format!("{to}{}", reason.as_deref().unwrap_or(rest));
                }
            }
            if let Some((host, error)) = text.rsplit_once(": ") {
                return format!("{host}：{}", self.tr(error));
            }
        }
        self.tr(text).into()
    }
    pub fn tr(self, text: &str) -> &str {
        if self == Self::English {
            return text;
        }
        match text {
            "Terminal" => "终端",
            "Event expired" => "记录已被淘汰，请重新定位",
            "No profile" => "未指定工作区文件",
            "No reusable sessions" => "没有可复用的会话",
            "Layout changed · Refresh" => "布局已变更，请刷新列表",
            "Workspace name must be 1–96 bytes" => "工作区名称长度应为 1 到 96 字节",
            "Session still running" => "会话仍在运行",
            "Select the reconnected SSH pane first" => "请先选中已重连的 SSH 窗格",
            "Device not ready" => "设备尚未就绪",
            "Preview expired" => "预览已过期",
            "Named workspaces" => "命名工作区",
            "Recovery checklist" => "恢复清单",
            "Migration summary" => "迁移摘要",
            "Serial controls & HEX" => "串口控制与 HEX",
            "Pane events" => "跨屏事件",
            "Workspace name" => "工作区名称",
            "Workspace already exists" => "工作区名称已存在",
            "HEX bytes · 00 0D 0A FF · Enter to preview" => {
                "十六进制字节 · 00 0D 0A FF · 回车预览"
            }
            "Baud data stop parity flow · 115200 8 1 none none" => {
                "波特率 数据位 停止位 校验 流控 · 115200 8 1 none none"
            }
            "Filter received text across panes" => "跨屏筛选已接收文本",
            "Line control queued" => "控制请求已排队",
            "Device changed or offline · Review again" => "设备已变更或已离线，请重新确认",
            "Use pairs of hex digits" => "请输入成对的十六进制数字",
            "HEX preview limited to 1024 bytes" => "HEX 预览上限为 1024 字节",
            "Keyboard" => "键盘",
            "Theme" => "主题",
            "Automation" => "自动化",
            "Security" => "安全",
            "Display" => "显示",
            "Font size" => "字号",
            "Font family" => "字体",
            "Scrollback lines" => "回滚行数",
            "GPUI renderer" => "GPUI 渲染方式",
            "Automatic" => "自动",
            "Batch text" => "批量绘制",
            "Cell by cell" => "逐格绘制",
            "Clear selection" => "清除选择",
            "Select visible" => "全选当前列表",
            "Selected bookmarks" => "已选书签",
            "Target group" => "目标分组",
            "Leave blank to move out of the group" => "留空移至未分组",
            "Move" => "移动",
            "Export selected" => "导出选中项",
            "Save and new" => "保存并新建",
            "Show input bar" => "显示底部输入栏",
            "Local shell" => "本地 Shell",
            "Executable path" => "可执行文件路径",
            "Leave blank for the system shell" => "留空使用系统默认 Shell",
            "Logs and files" => "日志与文件",
            "Log directory" => "日志保存目录",
            "Log filename" => "日志文件名模板",
            "Zmodem downloads" => "Zmodem 下载目录",
            "Open SFTP after SSH login" => "SSH 登录后打开 SFTP",
            "Cloud and Live Relay" => "云端与实时中继",
            "Auto-share new sessions read-only" => "自动只读共享新会话",
            "Allow temporary remote control" => "允许临时远程控制",
            "Enable Live Relay" => "启用实时中继",
            "Require approval" => "连接前需要批准",
            "Allow opening serial ports" => "允许打开串口",
            "Allow opening bookmarks" => "允许打开书签",
            "Allow opening shells" => "允许打开本地 Shell",
            "Idle timeout (minutes)" => "空闲超时（分钟）",
            "Clipboard" => "剪贴板",
            "Copy selected text automatically" => "选中文字时自动复制",
            "Copy selection with Ctrl+C" => "用 Ctrl+C 复制选中文字",
            "Without a selection, Ctrl+C interrupts the running command." => {
                "无选区时，Ctrl+C 中断当前命令。"
            }
            "Bookmarks saved · Could not remove a saved login" => {
                "书签已保存，但未能清理关联的登录凭据"
            }
            "inputs queued" => "个目标已接受输入",
            "Broadcast paused · Check targets" => "广播已暂停，请重新核对目标",
            "Apply the pending copy or keep local before staging another operation" => {
                "请先应用待处理副本或保留本地，再进行下一次同步、导入或分享"
            }
            "Workspace changed since staging · Review before typing APPLY REPLACE" => {
                "暂存后工作区已修改。请先核对，确认覆盖时输入 APPLY REPLACE"
            }
            "No pending copy" => "没有待应用的副本",
            "Review the changes, then Apply copy or Keep local" => {
                "请核对差异，选择「应用副本」或「保留本地」"
            }
            "Workspace changed on disk · Reopen before saving" => {
                "磁盘上的工作区已更改，请重新打开后再保存"
            }
            "Workspace is being saved · Try again" => "工作区正在保存，请稍后重试",
            "Keep local" => "保留本地",
            "Review changes" => "核对差异",
            "Type KEEP LOCAL to archive the copy and reset the merge base. Cloud changes stay in effect." => {
                "输入 KEEP LOCAL 归档副本并重置合并基线，云端已有变更不会撤销。"
            }
            "Local workspace kept · Copy archived as last-skipped-copy.json · Next merge pulls the cloud copy again" => {
                "已保留本地工作区，副本已归档为 last-skipped-copy.json。下次合并将重新拉取云端副本。"
            }
            "Sync copy changed · Review again" => "同步副本已变化，请重新核对",
            "Host address" => "主机地址",
            "Protocol" => "协议",
            "Jump hosts" => "跳板机",
            "Bookmark order" => "书签顺序",
            "Other metadata" => "其他信息",
            "Verify SSH fingerprints" => "需确认 SSH 指纹",
            "Verify SSH fingerprints again" => "需重新确认 SSH 指纹",
            "No changes" => "没有变化",
            "Partial preview" => "仅显示部分差异，总条数",
            "Copy applied and saved" => "副本已应用并保存",
            "Bookmarks changed on disk · Reopen the workspace" => {
                "磁盘上的书签已更改，请重新打开工作区"
            }
            "Save and reopen the imported workspace first" => "请先保存并重新打开导入的工作区",
            "Ctrl+C copies a selection. With no selection it interrupts the running command." => {
                "有选区时 Ctrl+C 复制文字，无选区时中断当前命令。"
            }
            "Paste with Ctrl+V" => "Ctrl+V 粘贴",
            "Paste" => "粘贴",
            "Clear screen" => "清屏",
            "Allow terminal clipboard writes (OSC 52)" => "允许终端写入剪贴板（OSC 52）",
            "Option as Meta" => "将 Option 用作 Meta",
            "Left" => "左侧",
            "Right" => "右侧",
            "Both" => "两侧",
            "SSH Agent" => "SSH 代理",
            "SSH config" => "SSH 配置",
            "Invalid ProxyJump in SSH config" => "SSH 配置中的 ProxyJump 无效",
            "Forward agent to trusted destination" => "向受信任的目标主机转发 SSH 代理",
            "Paste with middle click" => "鼠标中键粘贴",
            "Shortcuts" => "快捷键",
            "Appearance" => "外观",
            "Interface" => "界面风格",
            "Follow terminal" => "跟随终端",
            "Terminal palette" => "终端配色",
            "Reset" => "重置",
            "Core colors" => "基础颜色",
            "Bright ANSI" => "高亮 ANSI",
            "Output rules" => "输出规则",
            "Rules apply to matching sessions. Automatic replies send text to the terminal." => {
                "规则应用于匹配的会话。自动回复会向终端发送文本。"
            }
            "Add rule" => "添加规则",
            "Remove rule" => "删除规则",
            "Enabled" => "启用",
            "Name" => "名称",
            "Pattern" => "匹配内容",
            "Regular expression" => "正则表达式",
            "Case sensitive" => "区分大小写",
            "Scope" => "应用范围",
            "All" => "全部",
            "Hosts (comma separated)" => "主机（英文逗号分隔）",
            "Text color" => "文字颜色",
            "Background color" => "背景颜色",
            "Bell" => "响铃",
            "Notification" => "通知",
            "Automatic reply" => "自动回复",
            "Check automatic replies before applying" => {
                "应用后规则可能自动向终端写入文本，请确认规则来源可信"
            }
            "AI provider or endpoint changed" => "AI 服务商或服务地址已更改",
            "Cooldown (ms)" => "冷却时间（毫秒）",
            "AI assistant" => "AI 助手",
            "Provider" => "服务商",
            "OpenAI compatible" => "兼容 OpenAI",
            "Base URL" => "接口地址",
            "Model" => "模型",
            "Max tokens" => "最大输出 Token 数",
            "Key configured" => "已配置密钥",
            "No key configured" => "尚未配置密钥",
            "New API key" => "新 API 密钥",
            "Key changes take effect immediately. Test sends a ping to this endpoint." => {
                "密钥修改立即生效。测试会向此接口发送 ping。"
            }
            "Save key" => "保存密钥",
            "Master password" => "主密码",
            "Security actions take effect immediately." => {
                "密码与锁定操作立即生效。主机指纹修改需保存。"
            }
            "Native passwords protected" => "原生版登录密码已受主密码保护",
            "Native passwords use a device key" => "原生版登录密码当前使用设备密钥",
            "Auto-unlock native passwords" => "自动解锁原生版密码",
            "Current password" => "当前主密码",
            "New password" => "新主密码",
            "Confirm password" => "确认新密码",
            "Change password" => "修改主密码",
            "Set password" => "设置主密码",
            "Remove password" => "移除主密码",
            "Lock now" => "立即锁定",
            "Trusted SSH hosts" => "受信任的 SSH 主机",
            "Removing a fingerprint requires verification on the next connection." => {
                "点击下方指纹可移除信任，下次连接时需要重新核对。"
            }
            "Confirm reset" => "确认重置",
            "Reset all" => "全部重置",
            "Encrypted password backup" => "凭据加密备份",
            "Native bookmarks only. Restore requires the same bookmark IDs and host fingerprints." => {
                "仅包含原生版密码。恢复时需匹配书签 ID 和主机指纹。"
            }
            "Backup password" => "备份密码",
            "Confirm backup password" => "确认备份密码",
            "Export backup" => "导出备份",
            "Import backup" => "导入备份",
            "Import" => "导入",
            "Export" => "导出",
            "Search by name, host or group" => "按名称、主机或分组搜索",
            "＋ Current session" => "＋ 当前会话",
            "✓ On" => "✓ 开启",
            "Off" => "关闭",
            "Pinned" => "置顶",
            "Serial port" => "串口",
            "Baud rate" => "波特率",
            "Changing the destination clears the saved fingerprint." => {
                "更改目标地址或用户将清除已保存的指纹。"
            }
            "Save and connect" => "保存并连接",
            "Duplicate" => "复制书签",
            "Confirm deletion" => "确认删除",
            "Add the current session or import bookmarks." => "可以添加当前会话或导入书签。",
            "Bookmarks changed · Reopen the dialog" => "书签已在其他位置更改，请重新打开对话框",
            "Use at least 8 characters" => "密码长度至少为 8 个字符",
            "Passwords do not match" => "两次输入的密码不一致",
            "Could not unlock credentials" => "凭据解锁失败",
            "Enter your current master password" => "请输入当前主密码",
            "Credentials locked" => "已锁定凭据",
            "No master password set" => "尚未设置主密码",
            "No saved passwords" => "尚未保存密码",
            "Cannot unlock backup" => "备份解锁失败",
            "Enter a pattern" => "请填写匹配内容",
            "Check model and token limit" => "请检查模型与 Token 数限制",
            "Enable AI first" => "请先启用 AI",
            "background" => "背景",
            "foreground" => "前景",
            "cursor" => "光标",
            "selectionBackground" => "选区背景",
            "⌘N / Ctrl+Shift+N   ·   New session" => "⌘N / Ctrl+Shift+N   ·   新建会话",
            "Ctrl+Shift+N   ·   New session" => "Ctrl+Shift+N   ·   新建会话",
            "⌘T / Ctrl+Shift+T   ·   New local tab" => "⌘T / Ctrl+Shift+T   ·   新建本地标签",
            "Ctrl+Shift+T   ·   New local tab" => "Ctrl+Shift+T   ·   新建本地标签",
            "Ctrl+Shift+F   ·   Find" => "Ctrl+Shift+F   ·   查找",
            "Ctrl+Shift+S   ·   Save workspace" => "Ctrl+Shift+S   ·   保存工作区",
            "black" => "黑色",
            "brightBlack" => "亮黑色",
            "red" => "红色",
            "brightRed" => "亮红色",
            "green" => "绿色",
            "brightGreen" => "亮绿色",
            "yellow" => "黄色",
            "brightYellow" => "亮黄色",
            "blue" => "蓝色",
            "brightBlue" => "亮蓝色",
            "magenta" => "紫色",
            "brightMagenta" => "亮紫色",
            "cyan" => "青色",
            "brightCyan" => "亮青色",
            "white" => "白色",
            "brightWhite" => "亮白色",
            "Local" => "本地终端",
            "Session" => "会话",
            "All sessions" => "全部会话",
            "Help" => "帮助",
            "Services" => "服务",
            "Hide AuraTerm" => "隐藏 AuraTerm",
            "Hide Others" => "隐藏其他应用",
            "Show All" => "全部显示",
            "Window" => "窗口",
            "Minimize" => "最小化",
            "Zoom" => "缩放",
            "Toggle Full Screen" => "切换全屏",
            "User manual" => "用户手册",
            "About AuraTerm" => "关于 AuraTerm",
            "Menu bar" => "菜单栏",
            "Save workspace" => "保存工作区",
            "New connection" => "新建连接",
            "Bookmark" => "书签",
            "New Session" => "新建会话",
            "Address, user@host or search bookmarks" => "输入地址、用户名@主机，或搜索书签",
            "SSH connection" => "SSH 连接",
            "Recent connections" => "最近连接",
            "↑ ↓ Select    ↵ Open    Esc Cancel" => "↑ ↓ 选择    ↵ 打开    Esc 取消",
            "⌘ T  Local shell" => "⌘ T  本地终端",
            "Hostname or IP address" => "主机名或 IP 地址",
            "Port" => "端口",
            "Username" => "用户名",
            "Authentication" => "认证方式",
            "Host fingerprint" => "主机指纹",
            "Ask on connection if empty" => "留空时在连接时询问",
            "Optional" => "选填",
            "Answer authentication prompts after connecting." => "连接后按服务器提示完成验证。",
            "Enter a hostname or IP address" => "请填写主机名或 IP 地址",
            "Enter a username" => "请填写用户名",
            "Destination" => "目标主机",
            "Jump host" => "跳板机",
            "Add bookmark" => "添加书签",
            "Session log" => "记录日志",
            "Use session title" => "默认使用会话标题",
            "Bookmark added · Save to keep changes" => "书签已添加，点击保存以保留更改",
            "Test connection" => "测试连接",
            "Testing…" => "正在测试…",
            "SSH handshake complete · Check the fingerprint independently" => {
                "已获取主机指纹，请与管理员提供的指纹核对"
            }
            "Verified · Use fingerprint" => "已核对，使用此指纹",
            "Fingerprint matches" => "主机指纹一致",
            "SSH handshake timed out" => "SSH 握手超时",
            "Local Shell" => "本地终端",
            "Open a local terminal session" => "打开本地 Shell 会话",
            "Connect to a remote shell over SSH" => "通过 SSH 连接远程主机",
            "Open a TCP terminal session" => "通过 Telnet 打开远程终端",
            "Serial" => "串口",
            "Enumerate and connect to a serial device" => "选择并连接本机串口设备",
            "Network Serial" => "网络串口",
            "Reach a serial port on a device server (RFC 2217)" => "通过 RFC 2217 连接串口服务器",
            "Open a bare byte pipe to a host and port" => "直连主机端口，收发原始字节",
            "Telnet · HOST PORT" => "Telnet · 主机 端口",
            "Serial · DEVICE [BAUD]" => "串口 · 设备名 [波特率]",
            "Network Serial · HOST PORT [BAUD|adopt]" => "网络串口 · 主机 端口 [波特率或 adopt]",
            "Raw TCP · HOST PORT" => "Raw TCP · 主机 端口",
            "File" => "文件",
            "View" => "视图",
            "Cloud" => "云端",
            "Toggle input bar" => "显示或隐藏输入栏",
            "Quick commands" => "快捷命令",
            "recipients" => "个接收目标",
            "Send to" => "发送到",
            "Excluded by command scope" => "快捷命令范围外，已排除",
            "UTF-8 bytes" => "字节（UTF-8）",
            "Control characters are escaped · Ctrl/Cmd + Enter to send" => {
                "控制字符以转义形式显示 · Ctrl/Cmd + Enter 发送"
            }
            "Targets changed or unavailable · Review again" => "目标已变化或不可用，请重新核对",
            "Larger text" => "增大字号",
            "Smaller text" => "减小字号",
            "Switch theme" => "切换主题",
            "Default" => "默认",
            "Category" => "分类",
            "All groups" => "全部分组",
            "Add quick command" => "添加快捷命令",
            "Expand input" => "展开输入框",
            "Collapse input" => "收起输入框",
            "Previous commands" => "向前滚动快捷命令",
            "Next commands" => "向后滚动快捷命令",
            "Describe a command" => "描述操作",
            "Type a command" => "输入命令",
            "AI command mode" => "AI 命令模式",
            "Manage" => "管理",
            "Send" => "发送",
            "Generate" => "生成",
            "New command" => "新建快捷命令",
            "Button name" => "按钮名称",
            "Command" => "命令",
            "Toolbar" => "工具栏",
            "Group" => "分组",
            "Hosts" => "主机",
            "Bookmark groups" => "书签分组",
            "Line + Enter" => "按行发送",
            "Raw" => "原样发送",
            "Variables: {{name}} · ^C · \\r" => "变量 {{name}} · ^C · \\r",
            "Separate patterns with commas · * matches any text" => {
                "多个条件以逗号分隔，支持通配符 *"
            }
            "Import 0.4.2" => "导入 0.4.2",
            "No legacy settings" => "未找到旧版设置",
            "No new quick commands" => "没有可导入的新命令",
            "Enter a command" => "请输入命令",
            "Could not send to this session" => "当前会话无法发送",
            "Describe a command · Enter to generate" => "描述想执行的操作，按回车生成命令",
            "Enter for newline · Ctrl/Cmd + Enter to send" => {
                "输入命令，回车换行，Ctrl 或 ⌘ + 回车发送"
            }
            "Configure AI and set a key in Tools first" => "请先在「工具 → AI」中配置模型和密钥",
            "Generating command…" => "正在生成命令…",
            "No usable command returned" => "未返回可用命令",
            "Review the command before sending" => "发送前请核对生成的命令",
            "Command too long" => "命令过长",
            "Missing variable" => "缺少变量值",
            "Session tools" => "会话工具",
            "Remote files" => "远程文件",
            "Upload file" => "上传文件",
            "SSH tunnels" => "SSH 隧道",
            "Port forwarding" => "端口转发",
            "Recording" => "记录中",
            "Not recording" => "未开启",
            "AI settings" => "AI 设置",
            "Rules and auto reply" => "匹配与自动回复",
            "Bookmark sharing and subscriptions" => "书签分享与订阅",
            "Sync bookmarks and settings" => "书签与设置同步",
            "Remote assistance" => "远程协助",
            "Assistance actions" => "协助操作",
            "Guest waiting · open Remote assistance" => "访客正在等候，请打开远程协助",
            "Guest changed · review the request again" => "访客或申请已变更，请重新核对",
            "Invite one viewer · approval required" => "邀请一位访客，需经批准才能查看",
            "Copied" => "已复制",
            "Invitation" => "邀请有效期",
            "Invitation closed" => "邀请已关闭",
            "Invitation locked" => "邀请已锁定",
            "Copy code" => "复制邀请码",
            "Copy link" => "复制链接",
            "No guests" => "暂无访客",
            "Verify each guest fingerprint before approval" => "批准前请逐一核对访客指纹",
            "Waiting for approval" => "等待批准",
            "Control requested" => "已请求控制",
            "Control expired" => "控制已到期",
            "Deny control" => "拒绝控制",
            "Control" => "控制中",
            "Viewer" => "只读访客",
            "Guest" => "访客",
            "Device relay" => "设备中继",
            "Signed in" => "已登录",
            "Signed out" => "未登录",
            "Sharing" => "共享中",
            "Not shared" => "未共享",
            "Stop sharing this pane" => "停止共享当前窗格",
            "End assistance" => "结束协助",
            "Syncing" => "同步中",
            "Sync failed" => "同步失败",
            "Never synced" => "尚未同步",
            "Unavailable" => "不可用",
            "Loading" => "正在加载",
            "Manage account" => "账号管理",
            "Zmodem transfer" => "Zmodem 传输",
            "View shared panes" => "查看共享窗格",
            "Cloud status" => "云端状态",
            "Complete all fields" => "请填写所有字段",
            "Choose an option" => "请选择一项",
            "Remove the separator or surrounding spaces" => "请移除竖线或首尾空格",
            "Loopback port" => "回环地址端口",
            "Loopback SOCKS5 port" => "本地 SOCKS5 端口",
            "Destination host" => "目标主机",
            "Destination port" => "目标端口",
            "Transfer protocol" => "传输协议",
            "Local file" => "本地文件",
            "Local directory" => "本地目录",
            "Remote file" => "远程文件",
            "Remote directory" => "远程目录",
            "Existing file" => "同名文件处理",
            "Download mode" => "下载方式",
            "Parent directory" => "上级目录",
            "Folder name" => "文件夹名称",
            "Remote path" => "远程路径",
            "Over 64 KiB. Edit locally and upload under another name." => {
                "超过 64 KiB，请在本地编辑后换名上传。"
            }
            "Input exceeds 4096 bytes" => "输入超过 4096 字节",
            "Unsupported control character. Input was rejected." => {
                "含不支持的控制字符，已拒绝此次输入。"
            }
            "First change" => "首处差异",
            "Please wait…" => "请稍候…",
            "Load file" => "读取文件",
            "Remote file saved" => "已保存远程文件",
            "Leave text empty to load. Enter inserts a line. Review before saving." => {
                "内容留空可读取原文件。回车换行，保存前请核对差异。"
            }
            "Enter new content to review changes" => "请输入新内容以查看差异",
            "Review requires a regular file. Use its real path." => {
                "仅可直接编辑普通文件，请使用实际路径。"
            }
            "Remote file changed. Review again or choose another path." => {
                "远程文件已变动，请重新核对或另选路径。"
            }
            "Cannot safely replace this file. Save under another name." => {
                "无法安全替换该文件，请另存为其他文件名。"
            }
            "Saved the reviewed version. New edits remain unsaved." => {
                "已保存核对过的版本，之后的改动尚未保存。"
            }
            "New text" => "新内容",
            "Entry type" => "类型",
            "Reply" => "回复内容",
            "Email" => "邮箱",
            "Preview plan ID" => "导入预览 ID",
            "Share route" => "分享路径",
            "Share code" => "分享码",
            "Invitation code" => "邀请码",
            "Bundle ID" => "订阅包 ID",
            "Device ID" => "设备 ID",
            "Session ID" => "会话 ID",
            "Display name" => "显示名称",
            "Question" => "问题",
            "Overwrite" => "覆盖",
            "New file" => "新建文件",
            "Resume" => "断点续传",
            "Directory" => "目录",
            "Browse…" => "选择…",
            "Overwrite may replace a remote file. Resume requires SFTP." => {
                "覆盖会替换远程同名文件。断点续传需要 SFTP。"
            }
            "Confirm" => "确认",
            "Label" => "标签",
            "Session changed" => "会话已切换",
            "Invalid fields" => "输入字段无效",
            "Type SHARE to confirm" => "输入 SHARE 确认",
            "Type REVOKE to confirm" => "输入 REVOKE 确认",
            "Type IMPORT to confirm" => "输入 IMPORT 确认",
            "Type CONTROL to confirm" => "输入 CONTROL 确认",
            "Type DELETE to confirm" => "输入 DELETE 确认",
            "Type ENABLE to confirm" => "输入 ENABLE 确认",
            "Type REPLACE to confirm" => "输入 REPLACE 确认",
            "Create tunnel" => "新建隧道",
            "Local forwarding" => "本地转发",
            "Remote forwarding" => "远程转发",
            "Active tunnels" => "运行中的隧道",
            "No active tunnels" => "暂无运行中的隧道",
            "Discard" => "丢弃",
            "active" => "运行中",
            "A sync is already running" => "已有同步任务在运行",
            "One redemption within 24 hours" => "24 小时内可兑换一次",
            "Credentials and commands will be excluded" => "导入时排除凭据和登录命令",
            "Enroll this device in the console" => "将本机注册到控制台",
            "⌘⇧P / Ctrl+Shift+K   ·   Command palette" => "⌘⇧P / Ctrl+Shift+K   ·   命令面板",
            "Ctrl+Shift+K   ·   Command palette" => "Ctrl+Shift+K   ·   命令面板",
            "Command palette" => "命令面板",
            "Search commands, tools or cloud actions" => "搜索命令、工具或云端操作",
            "No matching commands" => "没有匹配的命令",
            "Requires SSH" => "需要 SSH",
            "Connect an SSH session first" => "请先连接 SSH 会话",
            "Tools and commands" => "工具与命令",
            "Bookmark sync" => "书签与设置同步",
            "An AI request is running" => "AI 正在回答，请等待或取消当前请求",
            "Tools" => "工具",
            "No tool results yet" => "暂无工具结果",
            "Select text to copy" => "请先选中要复制的文本",
            "No text on the clipboard" => "剪贴板中没有文本",
            "Cannot copy protected text" => "无法复制受保护的文本",
            "Finish composing text first" => "请先完成输入法组字",
            "Focus a terminal or text field first" => "请先选中终端或输入框",
            "Tool results" => "工具结果",
            "Previous match" => "上一处匹配",
            "Next match" => "下一处匹配",
            "Quit AuraTerm" => "退出 AuraTerm",
            "More" => "更多操作",
            "Split →" => "向右分屏",
            "Split ↓" => "向下分屏",
            "panes" => "个窗格",
            "Focused" => "当前",
            "Insert left" => "插入左侧",
            "Insert right" => "插入右侧",
            "Insert above" => "插入上方",
            "Insert below" => "插入下方",
            "Swap panes" => "交换窗格",
            "Choose a pane" => "选择要移动的窗格",
            "New session or bookmark" => "新建会话或从书签连接",
            "Tab" => "标签",
            "Move to New Tab" => "移至独立标签页",
            "Unsplit All Panes" => "合并所有分屏",
            "Close Pane" => "关闭分屏",
            "Rename" => "重命名",
            "Close" => "关闭",
            "Connect" => "连接",
            "Disconnect" => "断开",
            "Reconnect" => "重连",
            "Find" => "查找",
            "Broadcast ON" => "广播中",
            "Broadcast" => "广播",
            "Bookmarks" => "书签",
            "Manage bookmarks" => "书签管理",
            "Search bookmarks" => "搜索书签",
            "No bookmarks yet" => "还没有书签",
            "No matching bookmarks" => "没有匹配的书签",
            "Remove bookmark?" => "移除此书签？",
            "Ungrouped" => "未分组",
            "Settings" => "设置",
            "Save" => "保存",
            "Edit" => "编辑",
            "Preview" => "预览",
            "Edit before sending" => "发送前编辑",
            "Expanded command · escape sequences are literal" => "展开后的命令 · 不再解析转义符",
            "Remove" => "移除",
            "Light" => "浅色",
            "Dark" => "深色",
            "Restore on startup" => "启动时恢复",
            "Restore on startup ✓" => "启动时恢复 ✓",
            "Save to keep changes" => "点击保存以保留更改",
            "Enter" => "确定",
            "Esc" => "取消",
            "Copy" => "复制",
            "Open link" => "打开链接",
            "Copy link address" => "复制链接地址",
            "⌘ Click" => "⌘ 单击",
            "Ctrl Click" => "Ctrl 单击",
            "Could not open link. Check your default browser." => {
                "无法打开链接，请检查默认浏览器设置。"
            }
            "Clear" => "清空",
            "Language" => "语言",
            "System" => "跟随系统",
            "Search history  ·  F3 next  ·  Shift F3 previous" => {
                "搜索终端历史  ·  F3 下一处  ·  Shift F3 上一处"
            }
            "Bookmark name" => "书签名称",
            "Rename bookmark" => "重命名书签",
            "Pane title" => "窗格标题",
            "Enter the verified SHA256 host fingerprint" => {
                "请输入已核对的主机公钥指纹（SHA256:…）"
            }
            "SSH password" => "SSH 登录密码",
            "View saved password" => "查看已保存的密码",
            "View the saved SSH password" => "查看已保存的 SSH 登录密码",
            "Legacy master password" => "旧版主密码",
            "Native master password" => "新版主密码",
            "Migrate legacy SSH passwords" => "迁移旧版 SSH 密码",
            "Fill missing passwords for matching bookmarks and jump hosts. Leave unused master passwords blank." => {
                "仅补全匹配的书签和跳板机密码。未设置的主密码请留空。"
            }
            "A new vault inherits the legacy master password. Existing passwords stay unchanged." => {
                "首次创建凭据库时沿用旧版主密码。新版已保存的密码保持不变。"
            }
            "Migrate SSH passwords" => "迁移 SSH 密码",
            "Migrated" => "已迁移",
            "Unchanged" => "未变更",
            "Failed" => "失败",
            "SSH passwords migrated for this bookmark" => "此书签的 SSH 密码已迁移至新版",
            "Migrate SSH passwords in Settings → Security" => {
                "自动迁移未完成，请在「设置 → 安全」中迁移 SSH 密码"
            }
            "No legacy passwords found" => "未找到旧版密码",
            "Cannot read legacy credentials" => "无法读取旧版凭据",
            "Could not unlock legacy credentials" => "无法解锁旧版凭据，请检查旧版主密码",
            "Enter the legacy master password" => "请输入旧版主密码",
            "Cannot read native credentials" => "无法读取新版凭据，请检查凭据库和设备密钥",
            "Cannot create native vault" => "无法创建新版凭据库",
            "Set a native master password before migrating" => {
                "请先在上方设置新版主密码，再迁移 SSH 密码"
            }
            "Unlock the native vault before migrating" => "请先解锁新版凭据库再迁移",
            "Hide" => "隐藏",
            "Window inactive. Verify again to view the password." => {
                "窗口已切到后台，请重新验证后查看密码。"
            }
            "Hides after 15 seconds" => "15 秒后自动隐藏",
            "Verifying…" => "正在验证…",
            "Verified. Return to this window to view." => "验证通过，请返回此窗口查看",
            "Save this SSH bookmark before viewing its password" => {
                "请先保存此 SSH 书签，再查看密码"
            }
            "No saved SSH password for this target" => "此主机和账号没有已保存的 SSH 密码",
            "Device authentication cancelled or failed" => "系统身份验证已取消或未通过",
            "Viewing a device-only password requires macOS or master password protection" => {
                "此系统不支持设备验证，请先为原生版密码设置主密码"
            }
            "Check the saved SSH host and fingerprint" => {
                "无法读取密码，请检查已保存的 SSH 主机和指纹"
            }
            "Private key passphrase" => "私钥口令",
            "Choose SSH key" => "选择 SSH 私钥",
            "SSH verification" => "SSH 身份验证",
            "tcp / telnet HOST PORT  ·  serial DEVICE [BAUD]  ·  rfc2217 HOST PORT [BAUD|adopt]  ·  ssh HOST PORT USER" => {
                "tcp / telnet 主机 端口  ·  serial 设备 [波特率]  ·  rfc2217 主机 端口 [波特率|adopt]  ·  ssh 主机 端口 用户"
            }
            "local  ·  tcp / telnet HOST PORT  ·  serial DEVICE [BAUD]  ·  rfc2217 HOST PORT [BAUD|adopt]  ·  ssh HOST PORT USER" => {
                "local  ·  tcp / telnet 主机 端口  ·  serial 设备 [波特率]  ·  rfc2217 主机 端口 [波特率|adopt]  ·  ssh 主机 端口 用户"
            }
            "ssh HOST PORT USER [SHA256:PIN] [password|key|key+password|mfa] [via HOST PORT USER …] [auto]" => {
                "ssh 主机 端口 用户 [SHA256:指纹] [password|key|key+password|mfa] [via 跳板机 端口 用户 …] [auto]"
            }
            "Password" => "密码",
            "Bookmark could not be saved · Password will not be remembered" => {
                "书签保存失败，本次不会记住密码"
            }
            "Updating…" => "正在更新…",
            "Auto-unlock credentials" => "自动解锁凭据",
            "✓ Auto-unlock credentials" => "✓ 自动解锁凭据",
            "Remember the master password in this device’s credential manager" => {
                "使用本机系统凭据管理器记住主密码"
            }
            "System credential storage unavailable" => "系统凭据管理器不可用",
            "Could not save master password in system credential storage" => {
                "无法将主密码保存到系统凭据管理器"
            }
            "Could not remove master password from system credential storage" => {
                "无法从系统凭据管理器移除主密码"
            }
            "Could not save auto-unlock preference" => "无法保存自动解锁设置",
            "Auto-unlock off · Master password removed from this device" => {
                "已关闭自动解锁，已清除原生版记住的主密码"
            }
            "Auto-unlock on · Only verified master passwords are remembered" => {
                "已开启自动解锁，主密码验证成功后会保存在本机"
            }
            "Remember password" => "记住密码",
            "✓ Remember password" => "✓ 记住密码",
            "Remember passwords for all hosts" => "记住目标和跳板机密码",
            "Forget saved login" => "忘记已保存的登录信息",
            "Could not remove saved passwords" => "无法移除已保存的密码",
            "Saved login removed for this bookmark" => "已忘记该书签的登录信息",
            "Bookmark saved" => "书签已保存",
            "Legacy master password · Leave blank for manual login" => {
                "输入旧版主密码解锁并迁移密码，留空则手动登录"
            }
            "Unlock failed · Retry master password or leave blank" => {
                "解锁失败，请重试主密码或留空手动登录"
            }
            "Saved password rejected · Enter a new password" => "已保存的密码被拒绝，请输入新密码",
            "Saved login unavailable · Enter credentials manually" => {
                "无法读取已保存的凭据，请手动登录"
            }
            "Login succeeded but the password could not be saved" => "登录成功，但密码保存失败",
            "Private key" => "私钥",
            "Interactive" => "交互验证",
            "Add jump host" => "添加跳板机",
            "Auto reconnect" => "自动重连",
            "Key + password" => "私钥和密码",
            "Previous settings and bookmarks imported · Open a bookmark to sign in" => {
                "已迁移旧版设置和书签，打开书签即可登录"
            }
            "Imported a copy · Review before saving · Reconnect external sessions manually" => {
                "已导入副本，请核对后保存，远程会话需手动重连"
            }
            "Workspace restored · Reconnect external sessions manually" => {
                "工作区已恢复，请手动重连远程会话"
            }
            "Choose + to start a session · Save keeps your workspace" => {
                "点击「+」新建会话，点击「保存」保留工作区"
            }
            "Choose + to open a remote or serial session" => "点击「+」打开远程会话或串口",
            "Offline · Reconnect to start" => "已离线，点击「重连」开始",
            "Starting" => "正在启动",
            "Disconnected" => "连接已断开",
            "Closed" => "已关闭",
            "SSH closed" => "SSH 已关闭",
            "SSH is offline" => "SSH 已离线",
            "SSH host fingerprint mismatch" => "SSH 主机指纹不匹配",
            "SSH authentication timed out" => "SSH 身份验证超时",
            "Missing SSH host fingerprint" => "缺少 SSH 主机指纹",
            "SSH connection lost" => "SSH 连接中断",
            "SSH PTY or shell request rejected" => "服务器拒绝分配终端或启动 Shell",
            "Invalid SSH settings or unsupported authentication method" => {
                "SSH 设置无效或认证方式暂不支持"
            }
            "Unsupported additional SSH authentication factor" => {
                "服务器要求的额外验证方式暂不支持"
            }
            "Too many SSH prompts"
            | "Too many SSH challenges"
            | "Too many SSH authentication steps" => "SSH 验证次数超限",
            "SSH authentication failed" => "SSH 身份验证失败",
            "SSH prompt expired" => "SSH 验证已过期",
            "SSH login cancelled" => "已取消 SSH 登录",
            "SSH prompt timed out" => "等待 SSH 验证超时",
            "Invalid SSH host fingerprint" => "SSH 主机指纹格式无效",
            "Invalid SSH port" => "SSH 端口无效",
            "Invalid SSH host, port or user" => "SSH 主机、端口或用户无效",
            "Invalid SSH fingerprint or method. Enter secrets only when prompted." => {
                "SSH 指纹或认证方式无效，请只在提示时输入密码"
            }
            "Expected HOST PORT USER [SHA256:PIN] [password|key|key+password|mfa]" => {
                "请填写主机、端口和用户，可附加指纹与认证方式"
            }
            "At most 8 jump hosts" => "最多支持 8 台跳板机",
            "Port must be 1–65535" => "端口范围为 1 至 65535",
            "Local shells are disabled in the Mac App Store sandbox. Use + to start a session." => {
                "Mac App Store 版不支持本地终端，请点击「+」新建会话"
            }
            "Disconnected · Use Reconnect to start a new session" => {
                "连接已断开，点击「重连」启动新会话"
            }
            "Broadcast active · sending to all orange panes" => "正在广播到所有橙色窗格",
            "Match · F3 next · Shift F3 previous" => "找到匹配项 · F3 下一处 · Shift F3 上一处",
            "No match" => "未找到匹配项",
            "Searching history…" => "正在搜索终端历史…",
            "History changed · F3 to retry" => "终端历史已变化 · 按 F3 重试",
            "16 panes per tab" => "每个标签页最多 16 个窗格",
            "Guest sessions cannot join a broadcast" => "访客会话无法参与广播",
            "Guest sessions cannot be saved" => "无法保存访客会话",
            "Select the focused pane and at least one more target in this tab" => {
                "请选中当前窗格和同一标签页中的至少一个其他窗格"
            }
            "Files" => "文件",
            "Tunnels" => "隧道",
            "Output" => "输出",
            "Account" => "账号",
            "Sync" => "同步",
            "Assist" => "协助",
            "Relay" => "中继",
            "List" => "列出",
            "Read" => "读取",
            "New folder" => "新建文件夹",
            "Write" => "写入",
            "Upload" => "上传",
            "Download" => "下载",
            "Cancel transfer" => "取消传输",
            "Enable Zmodem" => "启用 Zmodem",
            "Zmodem send" => "Zmodem 发送",
            "Disable / cancel" => "禁用或取消",
            "Remote" => "远程",
            "Dynamic" => "动态",
            "Stop" => "停止",
            "Start log" => "开始记录",
            "Stop log" => "停止记录",
            "Match" => "匹配",
            "Auto reply" => "自动回复",
            "Clear rule" => "清除规则",
            "Configure" => "配置",
            "Set key" => "设置密钥",
            "Clear key" => "清除密钥",
            "Test" => "测试",
            "Ask" => "提问",
            "Review context" => "查看上下文",
            "Ask with context" => "附带上下文提问",
            "Cancel" => "取消",
            "Copy reply" => "复制回复",
            "Status" => "状态",
            "Sign in" => "登录",
            "Register" => "注册",
            "Request code" => "获取验证码",
            "Verify" => "验证",
            "Refresh" => "刷新",
            "Enable console" => "启用控制台",
            "Pause console" => "暂停控制台",
            "Sign out" => "退出登录",
            "Delete account" => "删除账号",
            "Merge" => "合并",
            "Confirm deletes" => "确认删除",
            "Pull copy" => "拉取副本",
            "Apply copy" => "应用副本",
            "Share folder" => "分享文件夹",
            "Shares" => "分享管理",
            "Revoke" => "撤销",
            "Redeem" => "兑换",
            "Import preview" => "导入预览",
            "Subscribe" => "订阅",
            "Subscriptions" => "订阅管理",
            "Forget" => "取消订阅",
            "Host" => "发起协助",
            "Switch here" => "切换到此处",
            "Join" => "加入",
            "Allow view" => "允许查看",
            "Deny" => "拒绝",
            "Grant 60s" => "授权 60 秒",
            "Grant browser" => "授权网页端",
            "Enter the browser connection ID for this temporary share" => {
                "输入本次临时分享中网页显示的连接 ID"
            }
            "Browser approved for this temporary share" => "已授权网页端，仅限本次临时分享",
            "No matching browser controller on this pane" => "当前窗格没有匹配的网页控制连接",
            "No active share" => "当前窗格未分享",
            "Remote input is disabled or expired" => "远程输入已关闭或已过期",
            "Request control" => "请求控制",
            "Release" => "释放控制",
            "Extend" => "延长",
            "End" => "结束",
            "Devices" => "设备",
            "Share view" => "只读分享",
            "Share 60s" => "分享 60 秒",
            "Peers" => "已连接设备",
            "Unshare" => "停止分享",
            "Attach" => "接入",
            "Request attach" => "请求接入",
            "Allow viewer" => "允许查看",
            "Revoke all" => "全部撤销",
            "Remote directory · . for current" => "远程目录 · 输入 . 表示当前目录",
            "Remote text file" => "远程文本文件",
            "Parent | folder name" => "父目录 | 文件夹名称",
            "Remote path | REPLACE | new text" => "远程路径 | REPLACE | 新内容",
            "Remote path | file or dir | DELETE" => "远程路径 | file 或 dir | DELETE",
            "sftp or scp | local file | remote folder | WRITE (may overwrite) or RESUME" => {
                "sftp 或 scp | 本地文件 | 远程目录 | WRITE（可覆盖）或 RESUME"
            }
            "sftp or scp | remote file | local folder | NEW or RESUME" => {
                "sftp 或 scp | 远程文件 | 本地目录 | NEW 或 RESUME"
            }
            "Type ENABLE to allow incoming files in Downloads for this pane" => {
                "输入 ENABLE 允许此窗格在下载目录接收文件"
            }
            "Local file · start rz on the receiver first" => "本地文件 · 请先在接收端启动 rz",
            "Name | loopback port | destination | destination port" => {
                "名称 | 回环端口 | 目标主机 | 目标端口"
            }
            "Name | loopback SOCKS5 port" => "名称 | 回环 SOCKS5 端口",
            "Tunnel name" => "隧道名称",
            "Regular expression for this pane · 2 s cooldown" => {
                "此窗格的正则表达式 · 冷却时间 2 秒"
            }
            "Pattern | reply | ENABLE · sent only to this pane" => {
                "模式 | 回复 | ENABLE · 仅发送至当前窗格"
            }
            "openai-compatible or anthropic | model | HTTPS base URL or default" => {
                "openai-compatible 或 anthropic | 模型 | HTTPS 基础网址或 default"
            }
            "API key · stored by the credential service" => "API 密钥 · 由凭据服务保管",
            "Question only · no terminal content sent" => "仅提问，不发送终端内容",
            "Question · sends the previously reviewed excerpt to the configured provider" => {
                "提问 · 将已查看的摘录发送给指定服务商"
            }
            "Email|password · console remains off" => "邮箱|密码 · 控制台保持关闭",
            "Email|username|password (preserves spaces)" => "邮箱|用户名|密码（保留空格）",
            "Account email" => "账号邮箱",
            "Email | verification code" => "邮箱 | 验证码",
            "Email|password · enroll this device" => "邮箱|密码 · 注册此设备",
            "Permanent account and cloud data deletion. Type DELETE followed by a space and your signed-in email" => {
                "永久删除账号和云端数据。输入 DELETE、空格和当前账号邮箱"
            }
            "Enter account password and press Enter to PERMANENTLY DELETE this account. Esc cancels." => {
                "输入账号密码后按回车将永久删除账号，按 Esc 取消"
            }
            "Type SYNC to merge bookmarks, display, output rules, AI and file settings with your account" => {
                "输入 SYNC 将书签、显示、输出规则、AI 和文件设置与账号合并"
            }
            "Type CONFIRM DELETES only after reviewing the pending deletions" => {
                "检查待删除项后输入 CONFIRM DELETES"
            }
            "Type PULL to retrieve a copy into isolated staging" => {
                "输入 PULL 将副本拉取到隔离的临时目录"
            }
            "Type APPLY to save the reviewed bookmarks and settings" => {
                "输入 APPLY 保存已审核的书签和设置"
            }
            "Group | label | SHARE · 24 hours, one redemption" => {
                "分组 | 标签 | SHARE · 24 小时有效，仅可兑换一次"
            }
            "Share route | REVOKE" => "分享路径 | REVOKE",
            "Share link or invitation code" => "分享链接或邀请码",
            "Preview plan ID | IMPORT - omit credentials and login scripts" => {
                "预览计划 ID | IMPORT（不含凭据和登录脚本）"
            }
            "Share code | bundle ID | label" => "分享码 | 书签包 ID | 标签",
            "Subscribed bundle ID" => "已订阅的书签包 ID",
            "Type SHARE to invite one viewer · approval required" => {
                "输入 SHARE 邀请一名查看者，需审批"
            }
            "Type SHARE to move assistance to the focused pane" => "输入 SHARE 将协助移至当前窗格",
            "Invitation code | display name" => "邀请码 | 显示名称",
            "Connection ID" => "连接 ID",
            "Connection ID | CONTROL" => "连接 ID | CONTROL",
            "Type SHARE to publish the focused pane read-only" => "输入 SHARE 只读分享当前窗格",
            "Type CONTROL to allow a separately approved controller for at most 60 seconds" => {
                "输入 CONTROL 允许单独批准的控制者操作最多 60 秒"
            }
            "Device ID | session ID" => "设备 ID | 会话 ID",
            "Device ID | session ID | CONTROL" => "设备 ID | 会话 ID | CONTROL",
            "Drop one file at a time" => "请每次拖入一个文件",
            "SSH is not connected" => "SSH 未连接",
            "Invalid port" => "无效端口",
            "No active transfer" => "没有进行中的传输",
            "Destination · HOST PORT USER [SHA256:PIN] · Enter credentials only when prompted" => {
                "目标主机 · 主机 端口 用户 [SHA256:指纹] · 请在后续提示中输入密码"
            }
            "Jump host · HOST PORT USER [SHA256:PIN] · add in connection order" => {
                "跳板机 · 主机 端口 用户 [SHA256:指纹] · 按连接先后顺序添加"
            }
            "Enter HOST PORT USER and optionally SHA256:PIN" => {
                "请输入主机、端口和用户名，可附加 SHA256 指纹"
            }
            "Build with --features ssh" => "请使用启用了 SSH 的版本",
            "Reconnect from the main window" => "请从主窗口重新连接",
            "No workspace in this mode" => "当前模式没有可保存的工作区",
            "Account deletion cancelled: recheck sign-in and confirmation" => {
                "账号删除已取消，请检查登录状态和确认信息"
            }
            "Path cannot be represented in the transfer form" => "传输表单不支持该路径",
            "List this pane first" => "请先列出当前窗格的文件",
            "Entry no longer available" => "该项已不可用",
            "No service runtime" => "服务尚未启动",
            "Account deletion cancelled" => "已取消删除账号",
            "Guest sessions cannot be re-shared or automated" => "访客会话不能再次共享或使用自动化",
            "Missing text" => "请输入文本",
            "Choose file or dir" => "请选择 file 或 dir",
            "A transfer is already running in this pane" => "当前窗格已有传输任务",
            "Choose sftp or scp" => "请选择 sftp 或 scp",
            "Resume requires SFTP" => "续传需要使用 SFTP",
            "Unknown provider" => "未知的服务提供商",
            "Use HTTPS or a local loopback endpoint" => "请使用 HTTPS 或本机回环地址",
            "Review context in this pane first" => "请先在当前窗格中查看上下文",
            "Focus a guest tab first" => "请先选中访客标签页",
            "Pull or merge a copy first" => "请先拉取或合并副本",
            "Focus the hosted pane to grant control" => "请选中共享的窗格以授权控制",
            "Pane closed while starting the share" => "启动共享时窗格已关闭",
            "SSH closed during tunnel creation" => "创建隧道时 SSH 连接已关闭",
            "Missing or invalid connection field" => "连接字段缺失或无效",
            "Unsupported session protocol" => "不支持该会话协议",
            "Invalid workspace session" => "工作区会话无效",
            "Invalid connection" => "连接无效",
            "Enter a bookmark name" => "请输入书签名称",
            "Missing password" => "请输入密码",
            "Done" => "完成",
            "Copy applied · Save to persist" => "已应用副本，请点击保存",
            "Model configured · set a key for this endpoint" => "已配置模型，请为此服务设置密钥",
            "Cancelled" => "已取消",
            "Review before sending" => "发送前请检查内容",
            "entries" => "项",
            _ => text,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_language_overrides_system() {
        assert_eq!(
            Language::resolve(Some("system"), "zh_Hans_CN").tr("Connect"),
            "连接"
        );
        assert_eq!(
            Language::resolve(Some("en"), "zh-CN").tr("Connect"),
            "Connect"
        );
        assert_eq!(Language::resolve(Some("zh-CN"), "en-US").tr("Save"), "保存");
        assert_eq!(Language::Chinese.tr("example.org"), "example.org");
    }
}
