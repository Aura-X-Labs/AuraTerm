# AuraTerm 原生界面迁移计划

> 本文保留迁移时的计划和验收结果。从 0.5.2 起，[GPUI 原生版](../README_CN.md)是默认开发和发行入口。下文的阶段决策为历史记录。

**P0 已完成，P1 未通过第 4 节，当时暂停了全面迁移。** 以 AuraTerm 0.4.2（`d6ed0e9`）为对照。[P0 记录](gpui-baseline/results/README.md) 覆盖三平台编译、开窗和离线回放。[P1 验收记录](gpui-baseline/p1/README.md) 保留停止原因。[P2 独立原型](gpui-baseline/p2/README.md) 在 Windows 和 Ubuntu 上验证工作区与连接功能。

[P3 原生工作流](gpui-baseline/p3/README.md)通过可选的 `workflows` 特性启用，保留独立数据目录。文件传输、隧道和中断恢复使用临时 OpenSSH 复测。账号、云端和协作仍需用隔离账号完成线上验收。

[P4 内部预览与回退记录](gpui-baseline/p4/README.md)覆盖 Windows EXE 和 Ubuntu DEB 的实际安装、升级、备份恢复及回退。Windows MSIX 已打包并用临时证书签名。三平台均暂不切换默认下载。macOS、生产签名及商店渠道尚未签收。

参见[稳定版基线](gpui-baseline/README.md)、[组件与渠道清单](gpui-baseline/components.md)、[原生验收记录及阶段决策](gpui-baseline/native.md)和[运行说明](../native/README.md)。

## 1. 初始决策与范围

建议先投入 **3–5 人周** 完成基线和原生终端验证。要回答的核心问题是，在保持中文输入、终端兼容性和会话可靠性的前提下，GPUI 能否明显改善多分屏和高流量下的操作体验。通过验证后再安排完整迁移。

- 保持 Tauri 2 + Vue 3 + xterm.js 6 为默认开发和发行入口。新增独立原生程序，共用 Rust 会话核心。每个程序使用自己的进程和测试数据，单个会话只由一个程序持有。
- 优先验证上游 [GPUI](https://gpui.rs/docs/) + [alacritty_terminal](https://docs.rs/alacritty_terminal/latest/alacritty_terminal/)。前者负责窗口、交互和绘制，后者负责 VT 解析、屏幕网格和滚动历史。首轮锁定依赖版本并记录 Rust 工具链要求。
- 仅在有可复现的兼容性或性能阻碍时，才用同一组输出回放比较 libghostty-vt。参考 [Zed 的终端实现](https://github.com/zed-industries/zed/blob/main/crates/terminal_view/src/terminal_element.rs) 和 [RSCode 的架构](https://github.com/rokartur/rscode/blob/main/ARCHITECTURE.md)，暂不引入 GPUI 分支。
- 范围限于 AuraTerm 桌面端。保持 AuraXLab 网站、云端协议、浏览器控制台及其他仓库不变。切换桌面端不要求浏览器端弃用 xterm.js。

## 2. 复用边界

| 迁移前的实现 | 迁移动作 | 必须保留的行为 |
|---|---|---|
| [PtyBroker](../crates/session-core/src/pty_broker.rs)、[TerminalEventHub](../crates/session-core/src/terminal_event_hub.rs)、[连接中取消逻辑](../crates/session-core/src/pending_starts.rs) | 已提取成不依赖 Tauri 或 GPUI 的 Rust 库，复用 portable-pty 和现有测试替身 | 打开前订阅，关闭能取消正在启动的会话，重用 ID 时隔离旧事件，保留写入顺序与控制权检查 |
| [Tauri 适配器](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/main.rs)、[Zmodem](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/zmodem.rs) | 保留现有适配器，为原生应用新增独立消费者。让协议处理与窗口通知分离 | 原始字节先交给协议处理，文本交给各自的终端解析器。协议回复只写回一次，二进制传输不进入终端 |
| [终端组件](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/TerminalComponent.vue)、[搜索](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/composables/useTerminalSearch.ts) | 以终端模型承载屏幕、光标、选择、搜索和可见行查询。GPUI 只绘制可见内容 | 保留宽字符、输入法、选区、粘贴、链接、输出规则、命令标记和 AI 上下文提取 |
| [标签管理](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/composables/useTabManager.ts)、[布局持久化](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/composables/useWorkspacePersistence.ts) | 先定义标签、分屏、焦点和布局恢复的行为测试，再实现 GPUI 视图 | 切换标签保持会话，关闭分屏焦点可预测，MultiExec 只发给选中的目标 |
| [SSH](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/ssh/mod.rs)、[串口](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/serial.rs)、[Telnet](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/telnet.rs) | 逐协议分离服务逻辑与 Tauri 命令、状态和事件，复用现有传输层 | 保留认证、主机校验、重连、串口控制、协议协商和会话错误提示 |
| [设置](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/settings.rs)、[连接](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/connections.rs)、[发行限制](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src-tauri/src/distribution.rs) | 将路径、系统凭据、菜单、对话框和通知作为平台适配项 | 保持文件格式、访问权限、密钥访问及各渠道的能力限制 |

**线程与流量控制。** 现有事件中心同步调用订阅者。原生消费者应按会话顺序处理字节，使用容量受限的队列和可取消的背压，避免在回调中等待 UI 线程或向同一会话递归发布。允许合并重绘通知，禁止丢弃终端字节。后台标签继续更新终端状态，显示时再绘制。记录队列峰值、积压时长及关闭耗时。

## 3. 分阶段交付

以下为熟悉项目的一名开发者的净工作量估计。实际排期取决于三平台设备、测试覆盖和商店审核。每阶段通过验收才扩大范围。

| 阶段 | 预计投入 | 主要交付 | 通过条件 |
|---|---:|---|---|
| P0 现状与基线 | 0.5–1 人周 | 记录稳定版构建、功能清单、合成输出样本和测试环境，完成三平台 GPUI 编译与开窗验证 | 各平台有可复测的基线，记录最低工具链、显卡和打包约束 |
| P1 原生终端验证 | 2.5–4 人周 | 共享本地 PTY 核心，独立 GPUI 窗口，原生网格与输入，最小标签和四分屏，接通一条 SSH 测试路径 | 满足第 4 节的正确性与性能条件。未通过则暂停全面迁移 |
| P2 工作区与连接 | 3–5 人周 | 标签、拖动分屏、快捷键、搜索、广播、书签、设置、主题和布局恢复。补齐 SSH、串口、RFC 2217、Telnet、TCP | 能从旧版样本恢复工作区。逐协议通过连接、输入、调整大小、断开与重连测试 |
| P3 完整工作流 | 4–7 人周 | SFTP/SCP、隧道、Zmodem、日志、输出规则、AI、账号与同步、共享和远程协助 | 逐项对照稳定版。覆盖文件传输取消、只读共享、控制权撤回、网络中断恢复等场景 |
| P4 预览与切换 | 2–4 人周 | 三平台 CI 和独立预览包，签名、安装、升级、数据往返及回退演练 | 满足第 5 节门槛后按平台切换。未达标的平台继续使用旧版 |

总投入初估 **12–21 人周**，不含商店等待和委托测试时间。P1 结束后按实际工作量重估 P2–P4。若验证失败，保留回放测试与已验证的共享核心，继续优化现有版本的输入合并、事件传输或渲染。

### 第一批可独立评审的任务

1. **基线报告。** 对当前发行构建录制合成测试结果，区分冷启动、热启动、首个提示符和按键回显。盘点现有 30 个 Vue 组件及其关联行为，标记必须支持的平台和渠道。
2. **提取会话核心。** 移动事件中心、PTY broker 和启动取消逻辑，保持旧入口可用。将现有脚本化会话测试随模块迁移并纳入 CI，补齐快速关闭、同 ID 重开和慢消费者测试。
3. **离线终端回放。** 在无窗口环境用固定字节流测试光标、颜色、换行、滚动、备用屏、跨块 UTF-8 与分块转义序列。对照 xterm.js 的预期网格、光标和选择结果。
4. **打通一个真实本地会话。** 建立独立 GPUI 入口，连接输入、PTY、解析、绘制和退出。覆盖 Windows ConPTY、macOS 和 Linux PTY。关闭窗口后检查子进程和订阅已释放。
5. **验证性能和可用性。** 增加四分屏及 SSH 测试连接，复用原有主机校验和认证流程。提交对照报告、已知差距和继续或停止的建议。

## 4. 验收方法

在相同机器、系统、显示缩放、字体、终端尺寸、滚动历史和构建优化级别下比较。对照组用默认自动渲染并记录 WebGL 是否生效。内存按整个应用进程树统计，统一处理共享页，并单列 Shell 子进程。各平台只做同机对比。

| 场景 | 采样和判定 |
|---|---|
| 首次启动与热启动 | 分开记录启动到首个可输入提示符的时间。每组至少 10 次，报告中位数及范围 |
| 本地输入回显 | 固定本地回显程序，按键事件到对应字符呈现至少采样 500 次，报告 p50、p95。分别测空闲和四分屏持续输出。另测 SSH，单列网络往返耗时 |
| 多会话 | 分别打开 1、10、50、100 个会话，区分可见与后台标签。稳定 60 秒后记录内存、CPU、GPU、切换耗时，关回单会话后检查残留 |
| 持续输出 | 固定速率回放带行号的彩色日志 10 分钟，核对处理的字节数和行序，记录积压、帧时间及停止后的恢复时间 |
| 字符和交互 | 中文输入法预编辑与候选窗、中文全角、组合字符、表情、复制粘贴、缩放、跨屏 DPI、鼠标、Vim、tmux、真彩色和快捷键。三平台分别验收 |

**建议的 P1 继续条件**（先于首次对比确定，防止根据结果修改标准）：

- 三平台必测用例无崩溃、丢字节、输入串到其他会话、重复执行、子进程残留或输入法阻断。
- 在首个目标平台 Windows x64 上，四分屏负载下输入回显 p95 或 10 会话总内存至少一项降低 **20%**，另一项以及热启动中位数恶化均不超过 **10%**。其余平台在成为默认版本前独立达到相同要求。
- 至少进行三轮独立对比。若结果跨越门槛或不同轮次方向相反，先复测并定位瓶颈。拆分现有 10 毫秒输入合并策略的影响，避免将计时器差异误归因于渲染框架。

## 5. 数据兼容、发布与回退

1. **预览期隔离。** 使用独立应用标识、配置目录和测试账号。仅从副本导入设置、连接、书签和布局，默认关闭自动云同步。对 WebView 本地存储中的侧栏宽度、折叠状态等偏好，提供导出或说明将重置。禁止两个版本同时写同一份配置。
2. **验证数据往返。** 用脱敏样本演练旧版导入、原生版修改、旧版重新加载。保留未知字段、ID、路径和权限，按原有凭据存储机制验证授权。无法访问时要求重新授权，不导出明文密钥。验证取消、磁盘写入失败和异常退出后的恢复。
3. **保留旧版验证。** 延续 [0.4.2 CI](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/.github/workflows/ci.yml) 的前端构建、Vitest、Rust、Clippy、发布脚本测试及三平台打包。增加共享库与原生程序的独立构建和回放测试。覆盖 Windows x64、macOS arm64、Linux x64。单独验证 Windows MSIX 和 Mac App Store 沙箱，商店版继续禁用本地 Shell。
4. **按平台发布。** 先内部试用，再用户自选预览，最后切换默认下载。建议至少经过两个预览版本，且无未解决的崩溃、数据损坏、权限错误或核心功能阻断。保留旧版安装包和入口至少两个稳定发布周期。新旧代码的移除另行评审。
5. **回退演练。** 首次正式迁移前备份配置并验证可恢复。若出现数据损坏、错误写入、持续崩溃或核心协议不可用，暂停该平台原生版分发，恢复旧版入口。先停止同步并保留新数据副本，再用已验证的兼容导出或迁移前备份恢复，核对连接和布局后恢复同步。明确提示用户运行中会话需要重连，备份之后的变更需单独核对。

**下一次决策所需材料**为三平台基线和原生版对照表、功能差距清单、回退演练记录及修订后的工作量。原计划不变更默认入口、发行渠道或用户数据。
