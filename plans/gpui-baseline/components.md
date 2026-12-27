# 0.4.2 桌面功能验收清单

以 [0.4.2 对照提交](https://github.com/Aura-X-Labs/AuraTerm/tree/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src) 为准，已核对 `src` 下全部 30 个 Vue 文件，清单无遗漏或重复。阶段列表示原生版的验证计划。各项需在 Windows x64、macOS arm64、Linux x64 的直接发行版复测，在 MSIX 和 Mac App Store 另验渠道差异。P0 清点的是稳定版功能，原生版验收进度见[验证记录](native.md)。

| 入口（相对 src） | 阶段 | 需要在新入口重现的用户行为 |
|---|---|---|
| App.vue | P1–P3 | 新建、切换、关闭标签及四分屏，检查焦点和后台会话。再验重命名与同名后缀、拖动、菜单、跨窗口、重启恢复和 MultiExec 的目标范围 |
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

### 跨组件行为

| 测试场景 | 稳定版预期 | 对照代码或测试 |
|---|---|---|
| 嵌套分屏、重启 | 恢复分屏树和比例，关闭分屏时提升相邻节点。工作区快照中不保存 SSH 凭据，Mac App Store 版恢复时过滤本地 Shell | [布局测试](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/__tests__/usePaneLayout.test.ts)、[商店版测试](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/__tests__/appStoreWorkspace.test.ts) |
| MultiExec | 打开两个可见分屏和一个隐藏标签，开启广播。聚焦分屏输入一次，其余可见分屏各收到一次，隐藏标签无输入。合并至一个分屏后自动关闭广播。原生版需核对“选中目标”与稳定版可见范围的差异 | [输入分发](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/App.vue) 的 `handleBroadcastInput`、[终端](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/TerminalComponent.vue) 的 `onData` |
| 输入与渲染 | 核对 10 毫秒合并策略、括号粘贴、中键粘贴和 Unicode 11。自动渲染模式仅为可见终端挂载 WebGL，初始化失败时回落 DOM。分别记录回落和正常路径 | [终端](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/TerminalComponent.vue) 的 `queueTerminalInput`、`attachRenderer` |
| 命令与输出 | OSC 133 标记、退出码、跳转、复制和重跑。主机范围生效，跨块匹配遵守冷却时间，核对高亮、通知、自动回复及每会话日志文件名 | [命令](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/__tests__/shellIntegration.test.ts)、[输出规则](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/__tests__/outputRules.test.ts)、[日志](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/__tests__/logging.test.ts) |
| SSH | 密码、私钥、交互式认证、跳板机、主机指纹变化、自动和手动重连。复测 tmux 真彩色协商、旧版兼容和 screen 会话恢复 | [SSH](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/ssh/mod.rs)、[主机校验](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/ssh/known_hosts.rs) |
| 本地串口 | 更改波特率、发送 BREAK、切换 DTR/RTS、清空缓冲、读取调制解调器信号和线路错误，检查断开后重连 | [串口链路](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/serial_link.rs)、[状态栏](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/App.vue) |
| RFC 2217 和裸 TCP | 协商成功时显示实际线路参数，服务端拒绝串口控制时提示降级，拒绝二进制模式时提示风险。裸 TCP 保持原始字节且不提供线路控制 | [状态提示](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/serialTransport.ts)、[网络串口](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/rfc2217.rs) |
| Telnet | 分块接收 IAC、协商终端类型和窗口尺寸、调整行列后更新尺寸，数据中的 0xFF 按协议转义 | [Telnet](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/telnet.rs)、[协商测试](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/util.rs) |
| 数据与同步 | 设置、书签、主机信任记录和凭据分别检查。使用测试账号复测启动同步、合并连续编辑和每 30 分钟同步。计时测试期间保持同步关闭 | [定时任务](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/composables/useAutoSync.ts)、[同步测试](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/__tests__/cloudSync.test.ts) |

按[基线步骤](README.md)检出旧版工具和 0.4.2 对照源码后，在 `AuraTerm-baseline-tools` 工作树运行
`python scripts/gpui-baseline/reference.py ../AuraTerm-042`。
[校验器](https://github.com/Aura-X-Labs/AuraTerm/blob/905285e822ca5dae1e752dff5309dbc8baf2c105/scripts/gpui-baseline/reference.py) 核对所有 Vue 相对路径与工具工作树中的表格行，同时检查 npm 与 Cargo 的清单、锁文件及 Tauri 配置。某个组件缺失、重复或内容清单版本不符都会阻止本轮验证通过。

## 平台和渠道复测

| 平台 | 发行及系统约束 | 重点复测 |
|---|---|---|
| Windows x64 | MSVC、WebView2、NSIS。MSIX 另需 Windows SDK 工具与独立签名流程 | ConPTY 和 PowerShell、资源管理器右键目录、系统凭据、窗口控制与跨屏 DPI，分别检查 MSIX 权限和更新回退 |
| macOS arm64 | 直接发行 DMG；Mac App Store 需 App Sandbox 及独立签名、授权 | 直接版 PTY 与 shell 初始化、系统菜单、Command 快捷键、钥匙串，商店版检查沙箱目录与用户选取文件授权 |
| Linux x64 | 旧版使用 WebKitGTK 4.1，CI 安装 GTK3、WebKitGTK、AppIndicator、librsvg、patchelf 及 libudev 开发依赖 | PTY、X11/Wayland、输入法、剪贴板、串口访问及字号。此版无系统钥匙串自动解锁 |

0.4.2 的 [Rust 渠道限制](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/distribution.rs) 与 [前端开关](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/distribution.ts) 只在 **Mac App Store** 禁用本地 Shell。菜单、本地启动和远端打开本地会话都要拒绝。默认日志和下载改用 `~/Downloads/AuraTerm`。0.4.2 的 [MSIX 脚本](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/scripts/package-msix.ps1) 没有设置该特性。路线提到的商店版限制在切换前需逐渠道核对，不能据此改动稳定版 MSIX 行为。

三平台共用 [标签](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/composables/useTabManager.ts)、[布局](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/usePaneLayout.ts)、[恢复](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/composables/useWorkspacePersistence.ts) 和 [搜索](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/composables/useTerminalSearch.ts) 行为作为对照。额外检查窗口位置、侧栏宽度、折叠状态的保存或明确重置，旧数据往返使用副本，关闭自动云同步。
