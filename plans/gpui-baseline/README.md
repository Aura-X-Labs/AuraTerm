# AuraTerm 0.4.2 迁移基线

**尚不具备切换依据。** 已验证 Windows 稳定版发行构建、前端及离线负载。Windows 仍缺两个发行程序同机测量，macOS 和 Linux 尚未实机复测。保留 Tauri 默认入口。完整行为见 [30 个 Vue 组件与渠道清单](components.md)，决策门槛见 [迁移路线第 4 节](../GPUI-MIGRATION.md)。

## 已执行

以 `git archive d6ed0e9` 导出的独立副本为对照，保留其 npm 和 Rust 锁文件。工作目录原有 `node_modules` 中的 xterm.js 是 5.5.0，未用于此次测试。未运行用户配置下的桌面程序。

| 项目 | 本机结果 |
|---|---|
| 系统 | Windows x64 25H2，构建 26200.8737，Ryzen 7 6800H，16 个逻辑处理器 |
| 显示驱动清单 | AMD Radeon Graphics 32.0.21045.35002、OrayIddDriver 17.50.19.949。实际渲染设备、缩放与 WebGL 状态待开窗核实 |
| 工具链 | rustc 和 cargo 1.93.1，x86_64-pc-windows-msvc，Node 20.20.0，npm 10.8.2，Python 3.13.9。CI 使用 Node 24 和 Rust stable |
| 发行依赖 | Tauri 2.11.5，portable-pty 0.8.1，Vue 3.5.41，xterm.js 6.0.0，Unicode 11 |
| 前端 | `npm ci --ignore-scripts --no-fund --no-audit`，`npm run build` 成功，166 个模块。Vitest 35 个文件共 444 项通过，jsdom 提示未实现 canvas.getContext |
| 发布脚本与基线工具 | Python 原套件 18 项、基线 7 项通过。Windows 交互终端向 echo 输入 abcd，收到编号 1 到 4 的逐键响应，退出码 0 |
| 发行程序 | `npm run tauri build -- --no-bundle` 成功。离线依赖缓存，3 个 Cargo 并行任务，Rust release 构建 14 分 15 秒。PE 版本 0.4.2，16,779,264 字节，未打包、签名或启动 |

该次构建的 `auraterm.exe` SHA-256 为 `17f1330b95dd621861bcfe99a5f7c03f81e57c29be55db64bd1ee21d64402708`。仅用于识别本机样本，构建时间会写入程序。两个锁文件、两个依赖清单和 Tauri 配置已与归档逐字节核对。

### 离线合成输出

每行 64 字节，含真彩色 SGR、九位行号、中文、组合字符和 CRLF。默认样本 600,000 行、38,400,000 字节，SHA-256 为 `74a882fd51cabd0a9b031c4dd0522bcfc5a85e43ce47136257ec56f88536ae23`。生成后逐字节核对。随后用三个独立 Node 进程，在 80 × 24、历史 10,000 行的 xterm.js 实例上，每批写入 1,000 行，回调后逐行校验文本。三个进程均通过。

| 计时范围 | 第一次 | 第二次 | 第三次 | 中位数 |
|---|---:|---:|---:|---:|
| 累加各批 write 到回调的墙钟时间，毫秒 | 6783.40 | 6572.89 | 6659.84 | 6659.84 |

这组数据仅用于确认离线解析可复现。读取文件与逐行断言在计时外，未连接 PTY、WebView、GPU 或网络。运行时另有编译和依赖下载任务，数字不能作为发行程序性能判定，三次运行不计入三轮配对对比。

在按 0.4.2 锁文件安装好依赖的源码根目录执行下列命令。若分开检出，令脚本路径指向新检出，工作目录保持在对照版。文件生成使用排他创建，复测时使用新文件名。

```sh
python -m unittest discover -s scripts/gpui-baseline -p 'test_*.py'
python scripts/gpui-baseline/workload.py logs --file fixture.bin
python scripts/gpui-baseline/workload.py verify fixture.bin
node scripts/gpui-baseline/xterm.cjs fixture.bin
```

## 三平台采样记录

[原生清单](../../native/Cargo.toml) 声明 Rust 1.93，当前测试工具链是 1.93.1。尚未通过较旧工具链矩阵测得最低可用补丁版本。按 [锁文件](../../native/Cargo.lock) 中 GPUI 0.2.2 的默认特性、构建脚本和平台源代码，开窗前需核对以下条件。

| 平台 | 构建和图形检查 |
|---|---|
| Windows x64 | D3D11 设备初始化请求功能级别 11.1、11.0 或 10.1。发行编译需要 Windows SDK 的 fxc.exe，可设 `GPUI_FXC_PATH`。本机已找到 SDK 10.0.26100.0 的 x64 编译器 |
| macOS arm64 | 默认使用 Metal。先确认 Xcode 的 `xcrun -sdk macosx metal` 和 `metallib` 工具可用，再在实际屏幕检查输入法和缩放 |
| Linux x64 | 默认启用 Wayland、X11、xkbcommon 和 font-kit。blade-graphics 0.7.0 默认走 Vulkan，分别记录会话类型、驱动和实际使用的设备 |

以上为构建前检查，不能代替实际开窗。另见 [各平台打包和沙箱检查项](components.md#平台和渠道复测)。

| 平台 | 冷、热启动至可输入提示符 | 空闲与四屏回显、SSH 与 RTT | 会话资源、持续输出 | IME、渲染、关闭回收 |
|---|---|---|---|---|
| Windows x64 | 待测 | 待测 | 已验证离线行序，资源与定速待测 | [四屏模拟中文输入和关闭通过](native.md)，系统 IME 和实际呈现待测 |
| macOS arm64 | 待测 | 待测 | 待测 | 待测 |
| Linux x64 | 待测 | 待测 | 待测 | 待测 |

每台机器单独建立记录。稳定版在干净的 0.4.2 副本运行 `npm ci` 和 `npm run tauri build -- --no-bundle`，原生版运行 `cargo build --manifest-path native/Cargo.toml --release --locked --features ssh`。使用分开的测试系统账号或配置目录，禁用同步，避免访问个人密钥和书签。每轮交替启动顺序，固定 CPU 电源策略、缩放、分辨率、刷新率、字体与实际字号、历史、行列数、shell 及编译优化级别。记录启动参数和测量工具误差。

1. 冷、热各至少 10 次。冷启动在重启并稳定后首次打开，热启动先预热再完全退出。记录启动请求、首帧、首个可输入提示符三时点。用无个人启动脚本的固定 shell，对照提示符后能立即输入。统计从启动请求至可输入提示符的时间，首帧另存。
2. 在会话中运行 `python scripts/gpui-baseline/workload.py echo`。等待 READY，依次循环输入 a 到 z 的单个按键，逐个等对应编号与字符**显示**后再输入下一个。500 次后自动退出，Esc 可中断。通过同一时间源的输入事件与呈现轨迹或高速录像计时，禁止用程序收到字符或写入 stdout 的时刻代替显示。漏号、错屏、重复时保留轨迹并判正确性失败。
3. 分别测试单屏空闲、四屏持续输出、受控 SSH 三组。四屏的一格执行 echo，其余三格各运行 `python scripts/gpui-baseline/workload.py logs`。SSH 端运行相同 echo，独立记录网络往返时间。另记旧版 [queueTerminalInput](../../src/terminal/TerminalComponent.vue) 约 10 毫秒合并等待的入队和 flush 时刻，保留未经修正的原始结果，另做相同合并条件下的诊断。旧版 [rendererMode](../../src/settings.ts) 保持 auto，逐轮确认可见终端实际启用 WebGL 或回落 DOM。中途切换渲染器的轮次重测。
4. 每组 1、10、50、100 个总会话，分开记一格可见和四格可见，其余在后台。稳定 60 秒后采集完整进程树内存、CPU、GPU、标签切换时长，单列 Shell 与子进程。为每个平台固定一种共享页统计法，如进程树私有驻留集之和，禁止直接相加重复计算共享页。判定统一取一格可见、九个后台的 10 会话进程树总量，Shell 已包含在总量中。关回单会话并退出，复查子进程、订阅和内存。
5. 独立运行 logs 默认目标为 1,000 行/秒、10 分钟。记录真实耗时、生产与消费字节、行序、队列峰值、最长积压、帧时间、停止后恢复和关闭耗时。工具按绝对时间调度，过载时延长总耗时，保留所有行。仅对未改写的原始二进制采集运行 verify；ConPTY 等会转换控制序列，另在解析入口核对该层的收发计数和可见行序，保留差异。终端截图或只保留历史末尾不足以证明完整性。
6. 在三平台分别手测中文预编辑、候选窗、宽字、组合字符、表情、鼠标选择、粘贴、真彩色、缩放、跨屏 DPI、快捷键、Vim、tmux、快速关闭和同 ID 重开，记录用例、结论和复现方式。任何崩溃、漏字、错屏、重复执行、残留或 IME 阻断都禁止通过。

### 计算性能门槛

```sh
python scripts/gpui-baseline/compare.py --template measurements.json
python scripts/gpui-baseline/compare.py --input measurements.json
```

首条生成空白 JSON。按上述步骤采集后填写同机条件 `setup` 和至少三个独立轮次，每轮 `webgl` 是实际布尔值。两个程序分别填写毫秒数组 `cold_ms`、`warm_ms`、`idle_ms`、`quad_ms`、`ssh_ms`、`rtt_ms` 及 MiB 数组 `memory_10_mib`。只存测量值，误差、原始轨迹和功能结果另附，禁止写账号或会话内容。

输出各组数量、范围、中位数与最近秩 p95，百分比为原生相对旧版变化，负值为改善。各轮的四屏 p95 或 10 会话内存中位数至少同一项下降 20%，另一项与热启动中位数至多上升 10%。任一指标方向反转、跨越对应门槛或轮次间 WebGL 状态变化时要求复测。退出码 0 仅表示数值通过，1 表示复测或未达标，2 表示输入无效。仍需独立审查三平台功能、采样条件、资源残留和数据回退。
