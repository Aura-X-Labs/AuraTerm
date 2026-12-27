# 0.4.2 桌面功能验收清单

以下是 `d6ed0e9` 的 30 个 Vue 入口及其行为。阶段列指原生版第一次需要验证该行为的阶段。表中每项均需在 Windows x64、macOS arm64、Linux x64 的直接发行版复测，在 MSIX 和 Mac App Store 另验渠道差异。此清单不代表原生版已通过。

| 入口（相对 src） | 阶段 | 需要在新入口重现的用户行为 |
|---|---|---|
| App.vue | P1–P3 | 新建、切换、关闭标签及四分屏，检查焦点和后台会话。再验拖动、菜单、跨窗口、重启恢复，MultiExec 仅发给选择的目标 |
| TerminalComponent.vue | P1–P3 | PTY、SSH 的输入输出和 resize，IME、宽字、组合字符、选择复制、粘贴、历史、搜索、链接、OSC 133、输出规则、日志和 Zmodem。重连、MFA、主机密钥变化及只读控制要可辨识 |
| ConnectDialog.vue | P1–P2 | SSH 认证、跳板、测试与取消，本地 Shell 和目录，串口枚举、RFC 2217、TCP、Telnet，连接历史和错误原因 |
| AboutDialog.vue | P2 | 显示版本、构建时间，检查当前发行标识 |
| BookmarkEditor.vue | P2 | 编辑分组、协议参数、SSH 凭据、重连、隧道与日志覆盖项，取消后保留原值 |
| BookmarkManager.vue | P2 | 分组树筛选、批量操作、编辑及移动，联动共享入口 |
| BookmarkManagerList.vue | P2 | 排序、单选详情和多选操作互不干扰，切换语言检查标签 |
| BookmarkSidebar.vue | P2 | 搜索、折叠、置顶、拖动、连接、导入导出及锁定提示 |
| CommandPalette.vue | P2 | 过滤、键盘导航、确认和 Esc，区分执行后与取消后的焦点 |
| ImportPreviewHost.vue | P2 | 文件、分享码与外部配置按项新增、更新或跳过，未信任时剥离危险自动命令和敏感字段 |
| MasterPasswordDialog.vue | P2 | 设置、解锁、取消、错误重试和授权失效。仅 Windows 与 macOS 验系统钥匙串自动解锁 |
| PrivateKeyPicker.vue | P2 | 文件选择、大小与格式提示、可选生成，跳板配置中也可用 |
| PromptDialogHost.vue | P2 | 多个文本请求依次显示，默认值、焦点、确认和取消结果一一对应 |
| SecretInput.vue | P2 | 默认掩码、显隐切换、重新进入编辑时恢复掩码 |
| SettingsDialog.vue | P2–P3 | 主题、语言、字体、缓冲、Shell、渲染及快捷操作的保存和撤销，避免覆盖并发更新。AI 密钥不进入设置导出 |
| TerminalInputBar.vue | P2–P3 | 多行编辑、历史和草稿，快捷按钮的分组与作用域、变量和确认，AI 生成命令先供审核 |
| AccountDialog.vue | P3 | 登录注销、刷新、暂停或启用 Live Console、删除账号前确认。用替身验证删除 |
| AiAssistantPanel.vue | P3 | 获取选区或终端上下文、流式回复与取消，复制或填入提示符不能自动执行 |
| AssistKnockDialog.vue | P3 | 加入和申请控制分别排队，主持人可只准观看、允许控制或拒绝 |
| AuraxlabAuthForm.vue | P3 | 登录、注册、验证及错误提示，用测试账号或替身 |
| CloudSyncDialog.vue | P3 | 配置与连接测试、互斥同步、删除确认、冲突及迁移失败恢复 |
| JoinAssistDialog.vue | P3 | 邀请码或链接规范化、显示名、无效或过期时返回可恢复错误 |
| LiveRelayDialog.vue | P3 | 自有设备列表，附着与远端打开会话分别校验对端能力和授权 |
| LiveRelayKnockDialog.vue | P3 | 请求依序批准或拒绝，超时默认拒绝，禁止获得未授权控制权 |
| LiveSyncStatusBar.vue | P3 | 状态与活动提示可打开详情，子窗口不修改全局开关 |
| RemoteAssistDialog.vue | P3 | 选择会话、跟随活动标签、邀请、延时、撤权、移除参与者、终止及掉线 |
| RemoteFileManager.vue | P3 | SFTP/SCP 列表与文件操作，拖放、上传下载、冲突、进度、取消及中断后清理 |
| ShareDialog.vue | P3 | 分享分组时保留空目录，检查有效期、复制和敏感数据排除 |
| ShareListDialog.vue | P3 | 已分享与订阅分开显示，撤销、刷新、取消订阅和失败重试 |
| TunnelManager.vue | P3 | 本地、远程、动态转发的新增、启停和错误反馈，关闭会话后无残留 |

## 平台和渠道复测

| 平台 | 发行及系统约束 | 重点复测 |
|---|---|---|
| Windows x64 | MSVC、WebView2、NSIS。MSIX 另需 Windows SDK 工具与独立签名流程 | ConPTY 和 PowerShell、资源管理器右键目录、系统凭据、窗口控制与跨屏 DPI，分别检查 MSIX 权限和更新回退 |
| macOS arm64 | 直接发行 DMG；Mac App Store 需 App Sandbox 及独立签名、授权 | 直接版 PTY 与 shell 初始化、系统菜单、Command 快捷键、钥匙串，商店版检查沙箱目录与用户选取文件授权 |
| Linux x64 | 旧版使用 WebKitGTK 4.1，CI 安装 GTK3、WebKitGTK、AppIndicator、librsvg、patchelf 及 libudev 开发依赖 | PTY、X11/Wayland、输入法、剪贴板、串口访问及字号。此版无系统钥匙串自动解锁 |

0.4.2 的 [Rust 渠道限制](../../src-tauri/src/distribution.rs) 与 [前端开关](../../src/distribution.ts) 只在 **Mac App Store** 禁用本地 Shell。菜单、本地启动和远端打开本地会话都要拒绝。默认日志和下载改用 `~/Downloads/AuraTerm`。当前 [MSIX 脚本](../../scripts/package-msix.ps1) 没有设置该特性。路线提到的商店版限制在切换前需逐渠道核对，不能据此改动稳定版 MSIX 行为。

三平台共用 [标签](../../src/composables/useTabManager.ts)、[布局](../../src/composables/usePaneLayout.ts)、[恢复](../../src/composables/useWorkspacePersistence.ts) 和 [搜索](../../src/composables/useTerminalSearch.ts) 行为作为对照。额外检查窗口位置、侧栏宽度、折叠状态的保存或明确重置，旧数据往返使用副本，关闭自动云同步。
