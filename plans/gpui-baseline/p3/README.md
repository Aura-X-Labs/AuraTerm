# P3 原生工作流与复测

2026-12-26，基于 P2 的 `e2f9d1a`。本次只验证 Windows 和 Ubuntu 本地构建。**原生预览可试用，线上工作流尚未签收。** [P1 第 4 节](../p1/README.md)仍未通过。保持 Tauri 默认开发和发行入口，不切换商店、升级或打包流程。

## 启动及数据边界

在仓库根目录运行，沿用 [P0 构建条件](../README.md)和 [P2 工作区](../p2/README.md)。

```sh
cargo run --locked --manifest-path native/Cargo.toml --features workflows -- --profile ./native/target/lab.json
```

- `workflows` 包含 SSH。只开默认功能或 `--features ssh` 可保留原验证路径。请在普通预览窗口点击 Connect 创建 SSH 连接。单独的 `--ssh` 参数仍是验证入口。
- 示例工作区写到 `lab.json`，服务写到同目录 `lab.services/`。省略参数时使用预览目录下的 `workspace.json` 和 `workspace.services/`。不要指定稳定版目录。保存工作区和保存服务配置彼此独立。服务设置及密钥会立即写入预览目录，退出时不会自动删除。
- [进程内服务](../../../native/services/src/lib.rs)和应用现在通过 Cargo 共用[协议库](../../../native/protocols/src/lib.rs)。[命令适配器](../../../native/services/command/src/lib.rs)按签名注入状态，限制可调用命令。[会话路由](../../../native/src/workflows.rs)使用当前窗格租约，SSH 文件和隧道复用已校验指纹的连接。
- 点击窗口右上角的[工具菜单](../../../native/src/workspace_ui/menu.rs)或按 Ctrl+Shift+M，选择[工具操作](../../../native/src/workspace_ui/tools.rs)。账号、同步、协助和中继在「云端」菜单。macOS 也可使用系统菜单栏的「工具」或「云端」。Ctrl+Shift+P 开关底部结果面板，输入框按 Enter 提交、Esc 放弃、Ctrl+U 清空。多字段以 `|` 分隔。单行最多 4096 字节。密码保留最后一个字段的空格，按提示紧接分隔符输入。路径不支持分隔符。Copy 会复制整个结果区，可能包含邀请码、路径和终端内容，使用后可点 Clear。日志为明文。
- 账号入口连接真实 AuraXLab。只使用独立测试账号。登录不自动开启控制台。手动合并、发布分享、操作远端文件、删除账号都可能改变外部数据。下方自动复测不执行真实云端写入或删除。

## 操作与稳定版差异

### 文件与隧道

1. Connect 输入 `ssh HOST PORT USER SHA256:PIN`，下一步输入测试密钥路径。指纹应来自已独立核验的来源。Files → List 输入 `.`，点击目录进入，点 `..` 返回，点击文件预填下载表单。每页 12 项。拖单个本地文件到 SSH 窗格会预填上传表单，未浏览时目标目录为 `.`。
2. Upload 示例 `sftp | /tmp/example.txt | /tmp/inbox | WRITE`。WRITE 允许覆盖。Download 示例 `scp | /tmp/inbox/example.txt | /tmp/out | NEW`。两种模式都可双向传输。仅 SFTP 支持续传，将最后一项改为 `RESUME`。每窗格同时一项，进度在结果区，Cancel transfer 可中止。中断后检查两端残留文件，确认来源与内容一致再续传。目录与文本操作需要 SFTP 子系统。
3. New folder 输入 `父目录 | 名称`。Read 输入远端文件名。Write 输入 `路径 | REPLACE |内容`。Remove 输入 `路径 | file | DELETE` 或 `路径 | dir | DELETE`。只支持单行写入，未实现完整编辑器或批量队列。
4. Files → Enable Zmodem 输入 `ENABLE`，在当前窗格发起对端发送或接收。对端准备接收后，Zmodem send 填本地文件路径，单次上限 256 MiB。接收写入预览服务的 `downloads/`，先建临时文件，完成时禁止覆盖，取消或断连丢弃临时文件。Disable / cancel 停用。未启用时遇到传输头仍按 P2 保护路径结束会话。
5. Tunnels → Local / Remote 输入 `名称 | 监听端口 | 目标主机 | 目标端口`，Dynamic 输入 `名称 | 监听端口`。绑定回环地址。List 查看，Stop 输入名称。关闭或断开 SSH 后清理监听。重连后按需重建，未自动恢复隧道。

### 日志、规则、AI

- Output → Start log 在 `logs/` 新建独立会话文件，Stop log 关闭。只记录终端输出，包含 ANSI 和对端回显，可能包含敏感内容。工具输入不进入 PTY。窗格标题显示 REC、REPLY、ZMODEM 或 CONTROL。
- Match 填正则，Auto reply 填 `表达式 | 回复文本 | ENABLE`，命中后追加回车。按窗格保留一条临时规则，跨块保留 4096 字节，冷却 2 秒。Clear rule 清除。未提供稳定版的持久化多规则、主机范围配置和网格高亮。
- AI → Configure 输入 `openai-compatible | 模型 | HTTPS 基址` 或 `anthropic | 模型 | default`。本机模拟服务可使用 IPv4 回环 HTTP 地址。Set key、Clear key 与 Test 管理配置。Ask 仅发问题。Review context 预览选区或当前网格，Ask with context 只发同窗格已审阅的快照和问题。Cancel 可中止流，Copy reply 手动复制，不自动执行。

### 账号、同步与书签分享

- Account 提供注册、验证码、登录、刷新、启用或暂停控制台、退出。Delete account 需确认当前账号邮箱、再次输入密码，最终确认会真实删除账号。只用本地替身测试确认判断，未向服务端发送删除请求。
- Sync → Status / Test 查看配置和连通性。Pull copy 输入 `PULL` 取副本。Merge 输入 `SYNC` 将当前书签和显示偏好放入暂存区，调用共用合并逻辑。同步开启稳定版可同步设置子集，关闭凭据、主机信任记录和定时同步。只在审核冲突与待删项后用 Confirm deletes 输入 `CONFIRM DELETES`。Apply copy 输入 `APPLY` 将暂存书签、字号和主题替换到内存。点 Save 或 Ctrl+Shift+S 才保存工作区。合并可能写云端，Apply copy 仅控制本地工作区。
- Share folder 输入 `组路径 | 标题 | SHARE`，使用 24 小时、一次兑换。Shares 查看，Revoke 输入 `路由 | REVOKE`。Redeem 填邀请码或链接，显示导入预览。Import preview 输入 `计划 ID | IMPORT`，使用默认冲突决策并排除凭据和登录脚本，随后 Apply copy。Subscribe、Subscriptions、Refresh 和 Forget 管理订阅，刷新也需预览。

### 协助和设备共享

- Assist → Host 输入 `SHARE`。Join 输入 `邀请码 | 显示名`。主持人从 Status 或通知取连接 ID，Allow view 或 Deny 分别批准和拒绝。访客 Request control 后，主持人在被共享的窗格用 Grant 60s 输入 `连接 ID | CONTROL`。Release、Revoke、Remove 和 End 分别释放、撤权、移除和结束。Switch here 需重新确认，Extend 请求延时。默认单次邀请、单访客、手动切换。
- Relay → Devices / Status 查看设备和共享。Share view 输入 `SHARE`。Share 60s 输入 `CONTROL` 只临时开启远程输入许可，仍需批准控制。Attach 输入 `设备 ID | 会话 ID` 只读附着。Request attach 另附 `| CONTROL` 申请可控附着。Peers 查看请求。审批、撤权和停止共享独立操作。未允许对端新开 Shell、串口或书签会话。
- 会话本地写入还要检查协议、租约和期限。撤权推进授权版本，拒绝先前延迟到达的授权结果。撤权会同时关闭其他窗格的远程输入。访客窗格不能广播、自动回复、再次分享或写入恢复快照。

## 可复测记录

在仓库根目录执行下列命令。Windows 需要 P0 记录的 Windows SDK 和 FXC。Ubuntu 开窗使用独立 X11 桌面，基础套件只使用临时目录和本机回环。

```sh
cargo check --locked --manifest-path native/Cargo.toml
cargo check --locked --manifest-path native/Cargo.toml --features ssh
cargo fmt --manifest-path native/Cargo.toml -- --check
cargo clippy --locked --manifest-path native/Cargo.toml --all-features --all-targets -- -D warnings
cargo test --locked --manifest-path native/Cargo.toml --all-features
cargo build --locked --manifest-path native/Cargo.toml --all-features
cargo run --locked --manifest-path native/Cargo.toml --all-features -- --p3-smoke
cargo run --locked --manifest-path native/Cargo.toml --all-features -- --p2-smoke
cargo run --locked --manifest-path native/Cargo.toml --all-features -- --window-smoke
```

| 项目 | Windows x64 | Ubuntu x64 |
| --- | --- | --- |
| 全特性调试构建和原生常规测试 | 79 通过，1 忽略 | 80 通过，2 忽略 |
| GPUI 三种开窗检查 | 通过，AMD Radeon，缩放 1.5 | 通过，Xvfb、Mesa llvmpipe，缩放 1.0 |
| 默认、SSH 单独检查及全特性 Clippy | 通过 | 本轮只复测全特性编译和运行 |
| 独立 OpenSSH 文件与隧道套件 | 未运行 | 另跑 1 项通过 |
| 稳定版共用服务专项回归 | 68 通过，409 未选 | 未另跑稳定版 |
| X11 操作脚本 | 不适用 | 导入、拖动分屏、保存、重启、焦点、TCP 和关闭通过 |

两端常规测试均跳过需要单独设备的 RFC 2217 实机项。Ubuntu 另一个忽略项为 OpenSSH，通过下方脚本启动后单独执行。原生计数包含已有 P1/P2 回归，不与稳定版专项计数相加。

Windows 首次按名称查询发现一个未识别计数。重新按进程 ID 对比，单跑 P3 后等待 3 秒，以及连续跑完三个窗口后等待 4 秒，均未发现新增的 auraterm-native、cmd、conhost 或 OpenConsole 进程。仅覆盖受控测试 Shell。

- [原生测试](../../../native/tests/p3.rs)覆盖二进制 Zmodem 85,000 字节逐字节收发及中止清理、正则中文分块与冷却、日志启停、只读拒绝、超时、撤权、旧授权与旧会话失效、未登录同步失败保留本地数据、书签计划一次性应用、AI 回环 SSE 流及取消。使用合成密钥，检查设置文件不含明文。另有文件拖放参数和删除账号本地确认测试。
- `--p3-smoke` 使用临时配置和受控 Shell，通过 GPUI 输入路径提交正则及合成回显，检查规则命中、日志不含输入的正则、上下文预览和同步状态。Windows 首次检查使用唯一回显次数，无法区别重绘。最终检查使用不同的正则和输出标记。两端均打印 `AURATERM_P3_SMOKE log=ok rule=ok private_prompt=ok context=ok sync_status=ok`。
- Ubuntu 用普通测试用户执行 `python3 native/tests/p3_loopback.py`，需要 OpenSSH 服务端、ssh-keygen 和已构建的 native/target。脚本创建临时主机密钥和客户端密钥，仅在回环高端口启动临时服务，退出后停止服务及清理目录。SFTP/SCP 中文样本双向逐字节相等，SFTP 从 512 字节恢复、建目录和文本读写删除通过。64 MiB 上传进入进度状态后取消。三种隧道均验证双向收发及停止。另在监听存活时切断测试 TCP 流，确认退出事件、句柄注销及端口释放，重连后可再次列目录。
- 在隔离的 Xvfb 和窗口管理器会话中执行 `AURA_ISOLATED_X11=1 python3 native/tests/workspace_x11.py native/target/debug/auraterm`。仅在专用测试桌面使用该标志。
- Windows 的 68 项专项结果来自 [P3 当时的稳定版](https://github.com/Aura-X-Labs/AuraTerm/blob/c060feeceb06bf4945349fe7dc8390a91affe809/src-tauri/Cargo.toml)。在当前工作树中用以下命令复测原生服务和共享协议。

```sh
cargo test --manifest-path native/Cargo.toml --locked -p auraterm-services -p auraterm-protocols
```

## 尚未签收的场景

1. 用两个独立测试账号或设备验证登录、邮件验证、控制台注册、同步冲突和批量删除确认、真实分享兑换及订阅更新。账号删除只做替身测试。
2. 双端复测邀请过期、依次审批、60 秒实际到期、强制撤权、回放窗口尺寸、参与者离线后恢复及关闭共享。已测 SSH 断网重连不能证明云端重连。尚未实现自动跟随活动标签及远端新开会话。
3. 用隔离 AI 服务账号检查提供商错误、用量限制和真实取消。手工复测桌面文件拖放、非 ASCII 路径、超大传输、慢磁盘和真实串口 Zmodem 互操作。
4. 本轮没有 macOS、物理 Linux GPU、签名、商店沙箱、升级或 P1 性能复验。仅限独立预览。
