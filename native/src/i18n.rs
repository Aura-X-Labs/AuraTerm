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
            "Local" => "本地终端",
            "Session" => "会话",
            "New connection" => "新建连接",
            "+ Tab" => "+ 标签页",
            "Split →" => "向右分屏",
            "Split ↓" => "向下分屏",
            "Rename" => "重命名",
            "Close" => "关闭",
            "Connect" => "连接",
            "Disconnect" => "断开",
            "Reconnect" => "重连",
            "Find" => "查找",
            "Broadcast ON" => "广播中",
            "Broadcast" => "广播",
            "★ Add" => "★ 添加书签",
            "Bookmarks" => "书签",
            "Settings" => "设置",
            "Save" => "保存",
            "Edit" => "编辑",
            "Remove" => "移除",
            "Light" => "浅色",
            "Dark" => "深色",
            "Restore on startup" => "启动时恢复",
            "Restore on startup ✓" => "启动时恢复 ✓",
            "Save to keep changes" => "点击保存以保留更改",
            "Use ★ Add to save the focused connection" => "点击「★ 添加书签」保存当前连接",
            "Enter" => "确定",
            "Esc" => "取消",
            "Copy" => "复制",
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
            "Private key" => "私钥",
            "Interactive" => "交互验证",
            "Add jump host" => "添加跳板机",
            "Auto reconnect" => "自动重连",
            "Key + password" => "私钥和密码",
            "Previous settings and bookmarks imported · Reconnect and re-enter credentials" => {
                "已迁移旧版设置和书签，请手动重连并重新输入凭据"
            }
            "Imported a copy · Review before saving · Reconnect external sessions manually" => {
                "已导入副本，请核对后保存，远程会话需手动重连"
            }
            "Workspace restored · Reconnect external sessions manually" => {
                "工作区已恢复，请手动重连远程会话"
            }
            "Connect to get started · Save keeps your workspace" => {
                "点击「连接」开始，点击「保存」保留工作区"
            }
            "Choose Connect to open a remote or serial session" => "点击「连接」打开远程会话或串口",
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
            "Local shells are disabled in the Mac App Store sandbox. Use Connect." => {
                "Mac App Store 版不支持本地终端，请使用「连接」"
            }
            "Disconnected · Use Reconnect to start a new session" => {
                "连接已断开，点击「重连」启动新会话"
            }
            "Broadcast active · sending to all orange panes" => "正在广播到所有橙色窗格",
            "Drag a title to an edge to split or to the center to swap  ·  ○ selects a broadcast target  ·  Ctrl Shift S saves" => {
                "拖动标题到边缘以分屏，拖到中央以交换位置  ·  点击 ○ 选择广播目标  ·  Ctrl Shift S 保存"
            }
            "Match · F3 next · Shift F3 previous" => "找到匹配项 · F3 下一处 · Shift F3 上一处",
            "No match" => "未找到匹配项",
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
            "Type SYNC to merge workspace bookmarks and display preferences with your account" => {
                "输入 SYNC 将工作区书签和显示偏好与账号合并"
            }
            "Type CONFIRM DELETES only after reviewing the pending deletions" => {
                "检查待删除项后输入 CONFIRM DELETES"
            }
            "Type PULL to retrieve a copy into isolated staging" => {
                "输入 PULL 将副本拉取到隔离的临时目录"
            }
            "Type APPLY to replace in-memory bookmarks and display settings · Save separately" => {
                "输入 APPLY 替换内存中的书签和显示设置，需另行保存"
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
            "Reconnect from the normal preview window" => "请从主窗口重新连接",
            "No preview profile in this mode" => "当前模式没有可保存的工作区",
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
