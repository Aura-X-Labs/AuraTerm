# P2 工作区与连接验证

2026-12-26，在 `92361f6` 上开发的独立 GPUI 原型。Windows 和 Ubuntu 已通过样本恢复和下列本地协议测试。串口使用 Linux 伪终端，网络协议使用本机回环。**不扩大迁移范围**。[P1 的第 4 节门槛](../p1/README.md)仍未通过，当时保留 Tauri 默认入口，没有切换发行渠道。

## 运行

从仓库根目录执行。默认启动使用系统 Shell 和用户环境。仅导入可信、脱敏的副本，避免从不受信任的位置启动 Shell。

```sh
cargo run --manifest-path native/Cargo.toml --locked --features ssh
cargo run --manifest-path native/Cargo.toml --locked --features ssh -- --import native/tests/fixtures/settings.json native/tests/fixtures/connections.json
cargo run --manifest-path native/Cargo.toml --locked --features ssh -- --profile test.json
```

第一条使用默认工作区。第二条从[旧版设置](../../../native/tests/fixtures/settings.json)和[连接样本](../../../native/tests/fixtures/connections.json)创建内存副本。第三条使用指定的独立快照。输入文件不存在、版本不识别或解析失败时会报告错误。全新的 `--profile` 路径从空白配置开始。

| 操作 | 用法 |
|---|---|
| 标签 | Ctrl+Shift+T 或 macOS 的 ⌘T 新建本地终端，Ctrl+Tab 前进，Ctrl+Shift+Tab 后退。Rename 修改当前窗格标题。Ctrl+Shift+W 关闭当前窗格，关闭最后一个时退出 |
| 分屏 | Ctrl+Shift+E 向右或 Ctrl+Shift+O 向下，再选择已有窗格、新建会话或书签。右键后台标签可选其中的窗格并插入当前窗格的任意一侧或与其交换。Ctrl+Shift+D 将至多四个窗格排成四格。每个标签最多 16 屏 |
| 拖动 | 拖动窗格标题，或从标签栏拖入该标签的焦点窗格。边缘插入，中心交换，拖动分隔线调比例。移动现有会话时保留 PTY、历史和输入状态 |
| 搜索 | Ctrl+Shift+F，输入关键字后回车。F3、Shift+F3 或「视图」中的上一处和下一处匹配循环定位。按物理行忽略大小写匹配，支持历史、中文和组合字符，不跨行或匹配正则 |
| 广播 | 点窗格标题左侧圆圈选择当前标签内至少两屏，须包含焦点屏。Ctrl+Shift+B 开关，橙色边框标出目标。切换焦点、打开表单或改布局时关闭。逐目标处理光标模式和括号粘贴，鼠标报告与终端自动回复只发回源会话 |
| 书签 | 「视图 → 书签」切换左侧分组列表，可搜索、在新标签打开、改名或确认删除。「文件 → 添加书签」或侧栏的「+」添加当前连接 |
| 设置与保存 | Settings 调整深浅主题、字号及启动恢复。Ctrl+Shift+S 或 Save 显式保存整个快照。未保存修改在退出时丢弃。单屏 Ctrl+加减号缩放临时生效 |
| 连接 | 点击「+」或按 Ctrl+Shift+N（macOS 也可按 ⌘N）打开「新建会话」。回车提交，Esc 取消，Ctrl+U 清空，Ctrl+V 粘贴。Ctrl+Shift+X 断开，Ctrl+Shift+R 按原目标重新连接并重建网格 |

### 新建会话输入

| 输入示例 | 行为 |
|---|---|
| 书签名称、分组、主机或协议 | 搜索书签，用 ↑ ↓ 选择，按 Enter 打开 |
| `192.168.1.10`、`alice@demo.test:2222`、`ssh alice@demo.test` | 预填 SSH 表单，端口默认 22。核对指纹后再提交 |
| `local` | 新建本地 Shell |
| `tcp 127.0.0.1 3000` | 透明字节流，不解释 Telnet IAC |
| `telnet 127.0.0.1 2323` | Telnet IAC、NVT、终端类型和 NAWS。服务端允许时发送网格尺寸 |
| `serial COM100 115200 8 1 none none` | 设备后按顺序指定波特率、数据位、停止位、校验、流控。省略使用 9600、8、1、none、none。Linux 可填设备路径 |
| `rfc2217 127.0.0.1 2217 adopt` | adopt 仅查询，不改变服务器串口参数。也可改用与串口相同的参数。要求对端接受 COM-PORT 和双向 BINARY |
| `ssh HOST 22 USER SHA256:PIN` | 需启用 ssh 特性。填写事先核对的主机指纹，再输入无口令测试私钥路径。旧版书签缺指纹时一并输入指纹和路径。该命令使用单跳公钥。原生版书签登录与旧版凭据兼容性见 [SSH 说明](../../../native/README.md#ssh) |

地址、端口和设备均为示例。Telnet 和裸 TCP 没有传输加密。串口、RFC 2217 和裸 TCP 调整本地网格时不向设备注入窗口控制字节。此阶段的基线为手动重连。当前 SSH 会话另支持密码、跳板机、MFA 和自动重连。

## 数据与实现边界

- [布局树](../../../native/src/layout.rs)只维护几何与索引，[工作区](../../../native/src/workspace.rs)持有会话实体。隐藏标签继续解析输出。调整比例限制在 15% 至 85%。
- [预览快照](../../../native/src/profile.rs)读取 v1 的 tabs、paneLayout、focusedPaneId 和 activeTabId。去重、折叠失效引用、排除临时协助和中继会话。额外的 nativeGroups 记录每组分屏。恢复时本地 Shell 重新启动，外部会话离线等待手动重连。不会恢复进程或历史输出。
- 默认文件是 Windows 的 `%LOCALAPPDATA%/auraterm/workspace.json` 或 Linux 的 `$XDG_CONFIG_HOME/auraterm/workspace.json`，未设置 XDG 时使用 `~/.config`。最多 100 个会话、8 MiB。写入同目录临时文件，刷盘后替换，拒绝覆盖没有工作区标记的文件。Unix 新文件权限 0600。
- 保留非敏感设置、书签和会话扩展数据，过滤密码、私钥、口令、自动登录规则和连接后命令等字段。快照仍包含主机、用户名、路径、标题和未知扩展字段，需按私人配置保管。没有云同步、旧版回写或配置降级导出。
- [协议适配](../../../native/src/transport.rs)通过[串口链路](../../../native/src/serial_link.rs)处理串口读写。当前应用和服务通过[协议库](../../../native/protocols/src/lib.rs)共用串口参数、RFC 2217 和 [Telnet 编解码](../../../native/protocols/src/telnet_codec.rs)。网络和串口 I/O 在工作线程执行。输入采用 128 条有界命令队列，连接事件队列容量 32，队满时反馈错误。SSH 沿用固定指纹认证路径。

## 回归记录

| 检查 | Windows x64 | Ubuntu x64 |
|---|---|---|
| 全特性 Rust 测试 | 71 通过，0 失败，1 忽略 | 72 通过，0 失败，1 忽略 |
| GPUI 窗口 | AMD Radeon，1100 × 720，150% | Xvfb、xfwm4、Mesa llvmpipe 软件渲染，1100 × 720，100% |
| 两项窗口冒烟 | 四个 PTY 中文回显，广播 2 屏、排除 2 屏，搜索、中文书签、主题、换位和改比例通过 | 相同检查通过 |
| 实际桌面事件 | 未单独运行 X11 脚本 | xdotool 导入样本、交换窗格、分隔比例从 37% 拖至 50%、保存、正常关闭、重启恢复后台标签和焦点、输入 TCP 命令、双次连接收发、断开通过 |
| 本地串口 | 未接物理测试对 | 同一 TTY 对两次打开、TX/RX、调整网格、关闭和关闭后拒绝写入通过 |

[集成测试](../../../native/tests/p2.rs)对 TCP、Telnet 和 RFC 2217 各执行两次连接、输入、resize、对端断开和关闭，检查原始字节、IAC 转义、NAWS 和串口参数协商。[SSH 测试](../../../native/src/ssh/tests.rs)在同一监听端口和同一临时主机密钥上两次完成认证、PTY、尺寸回显、中文输入和关闭，并拒绝不匹配指纹。两端忽略的是需要独立在线设备的 RFC 2217 互操作测试。未验证真实串口电气行为、第三方设备、macOS P2 或物理桌面性能。

本轮发现并修复 X11 窗口管理器关闭时重入 GPUI 平台对象的问题。现在等当前关闭回调返回，再检查是否仍有窗口并退出。自动化脚本两次通过 Alt+F4 正常关闭，校验退出码。

```sh
cargo test --locked --manifest-path native/Cargo.toml --all-features
cargo clippy --locked --manifest-path native/Cargo.toml --all-features --all-targets -- -D warnings
cargo test --locked --manifest-path crates/terminal-model/Cargo.toml
cargo run --locked --manifest-path native/Cargo.toml --features ssh -- --window-smoke
cargo run --locked --manifest-path native/Cargo.toml --features ssh -- --p2-smoke
```

Linux 另需 Xvfb、xfwm4、xdotool、D-Bus 和 Python 3。在独立 X11 测试显示器运行[交互脚本](../../../native/tests/workspace_x11.py)，要求默认 1100 × 720 窗口、100% 缩放。脚本使用临时预览目录和回环监听端口。

```sh
cargo build --locked --manifest-path native/Cargo.toml --all-features
env -u WAYLAND_DISPLAY xvfb-run -a -s '-screen 0 1440x900x24' dbus-run-session -- sh -ec '
  xfwm4 --compositor=off &
  sleep 1
  AURA_ISOLATED_X11=1 python3 native/tests/workspace_x11.py native/target/debug/auraterm
'
```
