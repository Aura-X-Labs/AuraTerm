# AuraTerm 原生验证程序

在仓库根目录运行 `make run` 启动 GPUI 原生预览版，包含 SSH 和 P3 工作流。使用 `make run NATIVE_ARGS=--p3-smoke` 运行自动关闭的窗口测试。使用 `make build-native` 构建优化版，使用 `make test-native` 运行原生测试。

原生程序只在显式指定 `--import` 或 `--preview-data` 时读取旧版设置和书签副本，不访问稳定版主机信任库和凭据，默认关闭云同步。普通本地会话使用系统 Shell 和当前用户的环境，Shell 本身仍会运行用户的启动脚本。请在测试环境中运行，不要把此程序打入商店包。

## P4 独立预览

当前原生预览版本为 **0.5.1**。主要变化和兼容性限制见[更新日志](../Changelog.md#051)。

在仓库根目录运行 `cargo build --locked --release --features workflows --manifest-path native/Cargo.toml`。在 macOS 直接下载构建中不要使用 `--all-features`，其中包含仅供沙箱验证的 `mac-app-store` 特性。用 `--version` 核对版本，用 `--preview-data plan LEGACY_COPY` 在导入前检查脱敏副本。详见[签名、升级、数据迁移和回退手册](../plans/gpui-baseline/p4/README.md)。

## P3 原生工作流

在仓库根目录运行 `cargo run --locked --manifest-path native/Cargo.toml --features workflows`。底部工具栏提供文件、隧道、输出规则与日志、AI、账号、同步、协助和设备共享。此构建包含 SSH。使用独立测试账号，手动同步、分享和删除账号会影响真实服务。详见[操作格式、隔离测试和剩余差异](../plans/gpui-baseline/p3/README.md)。

## P2 工作区与连接

[操作、复测和已知限制](../plans/gpui-baseline/p2/README.md) 记录了各协议的输入格式、快捷键和旧版样本。用 `cargo run --locked --manifest-path native/Cargo.toml --features ssh` 启动完整预览。点击 Connect 新建连接，拖动标签或窗格标题分屏。点击 Save 或 Ctrl+Shift+S 将设置、书签和布局写入独立快照。未保存的修改在关闭时丢弃。

## 启动和验证

终端快照、历史搜索和分屏保存的验证结果见[原生终端性能与可靠性复核](../plans/gpui-baseline/native-optimization.md)。P1 本地测试见 [P1 验收记录](../plans/gpui-baseline/p1/README.md)。测试入口 `--p1` 只在明确指定时运行。需要真实 PTY 时请使用隔离测试环境。

在 AuraTerm 根目录运行。工具链声明为 Rust 1.93，本机验证版本为 1.93.1。依赖锁定 GPUI 0.2.2 和 alacritty_terminal 0.26.0。参见[三平台构建条件与测量步骤](../plans/gpui-baseline/README.md)。

GPUI 0.2.2 固定依赖 taffy 0.9.0。为兼容其声明的 grid 0.18 接口，[本地兼容包](compat/grid/src/lib.rs)仅转发 crates.io 上的 grid 1.x，最低版本为 1.0.1。升级到支持 taffy 0.9.2 或更高版本的 GPUI 后，可移除该包和 Cargo 补丁。

```sh
cargo run --locked --manifest-path native/Cargo.toml
cargo run --locked --manifest-path native/Cargo.toml -- --window-smoke
python scripts/gpui-baseline/p0.py --output window.json
cargo test --locked --manifest-path native/Cargo.toml -p auraterm-protocols
cargo test --locked --manifest-path native/Cargo.toml --workspace --all-features
cargo test --locked --manifest-path crates/session-core/Cargo.toml
cargo test --locked --manifest-path crates/terminal-model/Cargo.toml
```

`--window-smoke` 在真实窗口打开四个本地会话。测试进程清空 Shell 继承的环境，指定 Windows 的 `cmd.exe /D` 或 Unix 的 `/bin/sh -i`，避免加载个人启动脚本。它逐一聚焦并通过 GPUI 模拟输入包含中文和分屏编号的 echo 命令。每屏必须在聚焦绘制时读到对应结果，再进入下一帧。窗口内等待上限为 20 秒。

推荐用 [P0 脚本](../scripts/gpui-baseline/p0.py) 构建并执行该检查。脚本在独立临时目录运行程序，给开窗进程 60 秒，核对成功标记、四个会话关闭记录和退出码。报告使用新文件名，记录 GPU、缩放、工具链和二进制摘要。物理按键、系统输入法候选窗、字体缺字和屏幕实际呈现时刻仍需另测。见[各平台说明](../plans/gpui-baseline/platforms.md)。

| 操作 | 默认按键 |
|---|---|
| 新建标签、补齐当前标签至四分屏、关闭聚焦分屏 | Ctrl+Shift+T、Ctrl+Shift+D、Ctrl+Shift+W |
| 切换标签、反向切换 | Ctrl+Tab、Ctrl+Shift+Tab |
| 选择和聚焦 | 左键拖选，点击分屏聚焦 |
| 复制、粘贴 | Ctrl+Shift+C、Ctrl+Shift+V，macOS 也可用 Cmd+C、Cmd+V |
| 字号放大、缩小、恢复 | Ctrl+=、Ctrl+-、Ctrl+0 |
| 查看历史 | 滚轮。应用接管鼠标时，按住 Shift 可本地选择或滚动 |

本地终端每个会话最多排队 128 条输入，排队和正在写入的数据合计上限为 8 MiB。粘贴按编码后的字节数计算，包含终端要求的粘贴标记。超限时，这一次输入会被整条拒绝，窗口底部会提示原因。程序恢复读取后可重试，超过单次上限的文本请分段粘贴。

关闭最后一个分屏会关闭窗口。退出时 stderr 记录每个会话收到的字节数、观测到的队列峰值、最大排队时间和关闭耗时，均不含终端内容。时间单位为微秒，关闭耗时覆盖撤销订阅、请求关闭和等待解析线程退出，异步回收子进程另行检查。

### SSH

默认不启用 SSH。全特性测试通过回环地址和临时密钥验证主机指纹、认证、PTY、改变行列、中文回显和断开，并验证指纹不符时拒绝连接。要手动连接已授权的测试主机，可传入独立测试密钥文件的路径和事先核对过的主机指纹。

```sh
cargo run --locked --manifest-path native/Cargo.toml --features ssh -- --ssh HOST PORT USER SHA256:FINGERPRINT TEST_KEY_PATH
```

此模式下新标签和分屏均使用同一测试目标，每个会话单独连接。只支持单跳和无需口令的测试私钥。不会自动记录首次信任或覆盖主机指纹。普通预览窗口支持手动重连，尚未接入密码、MFA、跳板机和自动重连。

### 模块与局限

- [session-core](../crates/session-core/src/lib.rs) 持有 PTY、启动票据与事件中心。每个会话先订阅再启动。读取端队列上限为 64 个块，原生消费者独立使用 32 个事件的有界队列。关闭接收端可以解除阻塞。仅合并重绘通知。
- [terminal-model](../crates/terminal-model/README.md) 按会话解析原始字节并提取一次性回复。隐藏标签继续解析，绘制时只复制可见网格。当前未覆盖全部字形样式、链接和输入法交互。
- 应用和服务通过 [auraterm-protocols](protocols/src/lib.rs) 共用连接探测、串口参数、RFC 2217、Telnet 和 [Zmodem 检测](protocols/src/zmodem.rs)。应用启用 `ssh` 时才引入 [SSH 认证](protocols/src/ssh_auth.rs)。P3 须在 Files 主动启用 Zmodem。未启用时识别到传输头会报告并关闭该会话，防止二进制进入网格。
- [验收记录](../plans/gpui-baseline/native.md) 列出未完成的门槛。原生程序不回写稳定版配置，开发命令的调整不影响稳定版安装和更新。
