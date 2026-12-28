# P1 原生终端本地验收

2026-12-28 的[增量绘制与三平台基准](../terminal-performance.md)单独记录当前构建、测量环境和未覆盖项目。下列历史数据保留原有结论。

2026-12-26，**结论为暂停全面迁移**。已实现五项原型能力，Windows x64 和 Ubuntu x64 在本机执行了下列测试。[第 4 节](../../GPUI-MIGRATION.md)要求三平台正确性和 Windows 同机成对测量。缺少 macOS P1、物理交互和可比的稳定版数据，保留 Tauri 默认入口。P0 的 macOS 开窗不计入本轮。

## 功能和正确性

| 能力 | 证据 | 边界 |
|---|---|---|
| 共享本地 PTY | [会话核心](../../../crates/session-core/src/pty_broker.rs)在成功注册时订阅，随后才启动事件泵。写入、调整尺寸和关闭校验会话实例。[回归测试](../../../native/tests/sessions.rs)先退出再重用 ID，同时尝试重复打开、从旧窗口发送和关闭 | 防止失败或过期的窗格操作另一个实例。普通本地入口沿用系统 Shell |
| 独立 GPUI 与原生网格 | [窗口和输入](../../../native/src/pane.rs)使用 alacritty_terminal。实时输出检查逐行比对原始记录和解析后的网格，含中文、组合字符及真彩色转义序列 | 未验证物理字体呈现、系统预编辑、候选定位、跨屏 DPI、表情、剪贴板和真实鼠标全流程 |
| 标签与四分屏 | Ubuntu 在独立 Xvfb 内用 xdotool 发送 Ctrl+Shift+D、Ctrl+Shift+T、Ctrl+Tab、Ctrl+Shift+W。Shell 数依次为 1、4、5、4，切换前后两个 Shell 分别写出对应标签与自身 PID，最终窗口正常退出 | 在本轮最初的 Ubuntu 原型中另测 Vim 9.1 写文件并退出、tmux 3.4 中执行命令并退出，后续构建仍要做真实桌面回归 |
| SSH | [回环服务](../../../native/src/ssh/loopback.rs)只在回环地址接受一次连接。临时密钥、固定主机指纹、PTY、尺寸修改、拒绝错误指纹、中文回显和关闭均有测试。GPUI 通过同一个 SSH 客户端接收编号回显 | 服务端无命令执行。另测的跨机 OpenSSH 不经过 GPUI |
| 持续负载和回收 | [测试入口](../../../native/src/probe.rs)及[采集脚本](../../../scripts/gpui-baseline/p1.py)记录实际进程树、队列、绘制间隔和按键样本 | 仅用于诊断。部分测试并行运行，含其他程序编译，不能用来计算迁移收益 |

Windows 使用 Rust 1.93.1，Ubuntu 24.04.5 使用 1.93.0。两端均用锁定依赖、release 优化和 SSH 功能。硬件、显示路径和缩放沿用 [P0 本机环境](../results/README.md)。Ubuntu 为 Xvfb + Xfwm4、Mesa llvmpipe。会话核心、模型、原生程序分别通过 Windows 24/7/10 项和 Ubuntu 25/7/10 项。两端 Python 各 19 项通过，Windows Rustfmt 和 Clippy 通过。

## 启动和回显

下列值均为毫秒。启动取预热后 10 次，从启动进程前至收到首个提示符绘制后的通知，再用独立命令确认可输入。每组按键为 500 个循环字母，上一编号回显到达 GPUI 下一帧后再发下一个。报告使用 p50 / p95。原始文件内用微秒。四分屏第一个窗格运行真实 PTY 回显，其余三个各按 1,000 行/秒输入合成日志。

| 测试环境 | 热启动中位数（范围） | 空闲 | 四分屏 | SSH 回环 |
|---|---:|---:|---:|---:|
| Windows | [498.73（450.57–531.73）](windows/prompt.json) | [25.56 / 33.05](windows/idle.json) | [26.00 / 32.15](windows/quad.json) | [25.91 / 32.96](windows/ssh.json) |
| Ubuntu | [139.62（127.97–156.48）](ubuntu/prompt.json) | [24.34 / 25.59](ubuntu/idle.json) | [32.14 / 51.69](ubuntu/quad.json) | [21.29 / 25.66](ubuntu/ssh.json) |

Ubuntu 的首次 SSH 运行收到 7 字节后未确认首个响应，单独重跑通过。增加窗口激活检查后，两端各三轮 SSH 成功，p95 分别为 Windows 32.76、32.73、32.85，Ubuntu 26.26、26.06、34.70。另一次 Ubuntu 空闲测试超时，记录为 `responses=0, pending=false, active=false, focused=true, painted=false`。无法断定两次超时的根因相同。改在不同的 Xvfb 中显式激活各自窗口，再测[空闲](ubuntu/active-idle-idle.json)、[四屏](ubuntu/active-quad-quad.json)、[SSH](ubuntu/active-ssh-ssh.json)均通过，p95 为 26.44、23.97、26.37。原始结果按各自的二进制 SHA-256 分开保存。这些变化需要独立复核。没有重发已提交的按键。

跨机测试用 Windows OpenSSH 的 `-tt` 连接 Ubuntu，在远端运行 `workload.py echo`，等 READY 后每次写一个字母并核对编号和字母。[500 次写入到管道读回](windows/lan.json)全部匹配，p50 / p95 为 30.97 / 46.44。另测 [30 次 ICMP](windows/rtt.json)为 94 / 110，时间窗口和协议不同，不作相减。未测实际像素呈现。

## 持续输出

在共享会话接口注入固定记录，每毫秒一条，连续 600 秒，每条由独立事件承载。每次均核对 600,000 行、38,400,000 字节。应用内采样从消息入口到网格和绘制，绕过系统 PTY 的字节变换。另在 Ubuntu 使用 `script -qefc "stty -onlcr; python3 scripts/gpui-baseline/workload.py logs" /dev/null` 捕获真实 PTY 流，十分钟后通过逐字节检查、[固定 SHA-256](../fixtures/logs.json) 和原生模型回放。

| 运行 | 队列峰值（上限 32） | 最大等待 ms | 相邻绘制 p95 / 最大 ms | 最后入队至下一帧 ms |
|---|---:|---:|---:|---:|
| [Windows](windows/stream.json) | 29 | 6.71 | 23.57 / 93.88 | 29.20 |
| [Ubuntu](ubuntu/stream.json) | 24 | 11.05 | 16.70 / 47.87 | 21.50 |

绘制间隔包含调度延迟。最后一行入队至下一帧只描述本次队列消化和重绘，不能替代停止负载后按键恢复时间。

## 多会话

每种布局在同一进程内逐步增加真实 Shell，稳定 60 秒后采样。表内为整个进程树 USS（MiB，私有驻留页），每次检查实际 Shell 数。末列为关回单会话后的值。报告另含 Shell USS、CPU 单核百分比、GPU 与切换耗时。Windows 按进程树最繁忙的 GPU 引擎计，空闲快照读数为 0，Ubuntu 软件渲染缺少硬件计数器，保留 null。

| 运行 | 1 | 10 | 50 | 100 | 回到 1 |
|---|---:|---:|---:|---:|---:|
| [Windows 一格可见](windows/scale1.json) | 31.01 | 82.11 | 306.64 | 589.63 | 35.90 |
| [Windows 四格可见](windows/scale4.json) | — | 69.79 | 293.93 | 578.96 | 40.18 |
| [Ubuntu 一格可见](ubuntu/scale1.json) | 48.36 | 50.03 | 63.28 | 80.03 | 65.50 |
| [Ubuntu 四格可见](ubuntu/switchcheck-scale4.json) | — | 89.39 | 114.30 | 101.74 | 88.46 |

上表四次成功运行均记录 100 次关闭，关回一个后核对 broker 中剩余的会话，退出后检查已采样进程是否仍存活。未覆盖脱离进程树的后代。Ubuntu 回收后内存高于初值，仍需多次开关循环区分分配器保留和泄漏。切换时间从选择标签至后续 GPUI 帧回调。Ubuntu 首轮四格未取得完整切换序列，测试改为确认切换完成后才允许下一阶段，10 秒未确认即失败。之后 Ubuntu 复测成功，Windows 追加复测有一次返回失败，原日志尾部仅保留关闭计数，无法据此确定原因。已修改采集脚本保留错误和已完成阶段。

### Ubuntu 稳定版对照

在隔离 HOME、XDG、D-Bus 和 Xvfb 内运行 `d6ed0e9` 的 Tauri 0.4.2。用独立离线缓存执行 `npm run tauri build -- --no-bundle`，源码输入校验通过，程序 SHA-256 为 `68df5bc037d6aa33aaf1f3c5bc65111ecc58569915d36f7d58804f8ae0c2ab35`。确认能输入命令，调用命令面板新建本地终端，关闭窗口正常退出。

初次对照发现默认 Shell 不同。同为 1100×720 时网格又分别为 119×28 和 121×33。后续固定 Bash，把 Tauri 窗口设为 1100×720、GPUI 设为 1082×620，用 `stty size` 确认活动网格均为 119×28。十会话单格可见，60 秒后读取主进程与直接子进程的 `smaps_rollup` 私有页。[三组原始记录](ubuntu/bash-memory.json)中，Tauri 为 511.47、505.87、512.34 MiB，GPUI 为 88.31、104.34、112.27 MiB。后两组并发，未核实实际字体和 WebGL，未递归检查间接子进程。不能据此判定性能过线。

## 复测与决策

在仓库根目录运行。Python 采集进程树需 psutil（实测 Windows 7.0.0，Ubuntu 5.9.8）。每次使用新的报告目录，测试期间不要手动切换测试窗口或输入。Windows 可执行文件加 `.exe`，指定过 `CARGO_TARGET_DIR` 时按实际位置替换。Linux 需要[已就绪的显示和窗口管理器](../platforms.md)，在 Xvfb 中建议每个测试单独启动显示，使用 `xdotool windowactivate --sync` 激活对应测试窗口。

```sh
cargo build --release --locked --features ssh --manifest-path native/Cargo.toml
cargo test --locked --all-features --manifest-path native/Cargo.toml
cargo test --locked --manifest-path crates/session-core/Cargo.toml
cargo test --locked --manifest-path crates/terminal-model/Cargo.toml
python -B -m unittest discover -s scripts/gpui-baseline -p "test_*.py"
python scripts/gpui-baseline/p1.py native/target/release/auraterm p1-run prompt idle quad ssh scale1 scale4 stream
python scripts/gpui-baseline/p1_gate.py --input plans/gpui-baseline/p1/checks.json
```

最后一条按当前证据返回 1 和 `hold`。[验收矩阵](checks.json) 中 null 表示证据不完整，部分通过的项目仍保留 null。真实测试时用 `p1_gate.py --template` 创建新矩阵，逐项附上证据，用 [compare.py](../../../scripts/gpui-baseline/compare.py) 生成的配对结构填入对应平台的 `paired`，`setup.platform` 使用矩阵的平台名。仅填入[正式计时](../README.md#p1-三平台性能与交互采样)，诊断报告不能替代配对数据。

继续条件是三平台正确性验收完备，且 Windows 至少三轮独立同机发行构建对照中，四分屏回显 p95 或十会话内存至少同一项降低 20%，另一项与热启动中位数恶化均不超过 10%。方向反转或跨越阈值时复测。尚未取得重启后的冷启动、真实屏幕呈现、三平台完整输入法与交互、稳定版 10 毫秒输入合并拆分，以及符合上述控制条件的三轮 Windows 数据。macOS 本轮未执行。其他平台在成为默认版本前各自独立过线。
