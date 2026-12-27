# AuraTerm 0.4.2 迁移基线

> 以下是迁移时的历史记录。当前版本的构建和测试命令见[开发说明](../../README_CN.md)。

P0 记录稳定版构建、功能范围、环境、固定负载和 GPUI 窗口验证。先查[各平台结果](results/README.md)，再按下列步骤复测。完整行为见 [30 个 Vue 组件与渠道清单](components.md)，工具链、显卡和打包要求见[平台说明](platforms.md)。[迁移路线第 4 节](../GPUI-MIGRATION.md)的同机发行版性能和真实交互属于 P1。

## 复测 P0

从当前仓库根目录分别检出[旧版对照工具](https://github.com/Aura-X-Labs/AuraTerm/tree/905285e822ca5dae1e752dff5309dbc8baf2c105)和 [0.4.2 稳定版](https://github.com/Aura-X-Labs/AuraTerm/tree/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02)，在两个独立工作树中复测，保留各自的锁文件。下例需要本地 Git 历史、Python 3.13、Node 24 和平台工具链。选用未占用的目录和报告文件名。Windows 上可用 PowerShell，若 npm 脚本被策略阻止，使用 `npm.cmd`。

```sh
git worktree add --detach ../AuraTerm-baseline-tools 905285e822ca5dae1e752dff5309dbc8baf2c105
git worktree add --detach ../AuraTerm-042 d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02
cd ../AuraTerm-baseline-tools
python scripts/gpui-baseline/reference.py ../AuraTerm-042
python -m unittest discover -s scripts/gpui-baseline -p "test_*.py"
python scripts/gpui-baseline/workload.py logs --file p0-full.bin
python scripts/gpui-baseline/fixture.py p0-full.bin
python scripts/gpui-baseline/p0.py --output window.json
cargo run --locked --release --manifest-path crates/terminal-model/Cargo.toml --example replay -- p0-full.bin
```

从工具工作树切换到 0.4.2 工作树后再安装依赖，确保两条 Node 命令加载稳定版的 xterm.js。完整发行构建需要[各系统的额外依赖](platforms.md)，保留 npm 包装脚本以同步版本。使用 `--no-bundle` 只构建程序，复核安装包时按平台表换成 `--target <目标>`。最后再次核对锁文件。不要在个人账号下启动对照版或将测试包发布到正式渠道。

```sh
cd ../AuraTerm-042
npm ci --ignore-scripts --no-audit --no-fund
npm run build
node ../AuraTerm-baseline-tools/crates/terminal-model/tests/xterm.mjs
node ../AuraTerm-baseline-tools/scripts/gpui-baseline/xterm.cjs ../AuraTerm-baseline-tools/p0-full.bin
npm run tauri build -- --no-bundle
python ../AuraTerm-baseline-tools/scripts/gpui-baseline/reference.py .
```

[旧版三平台工作流](https://github.com/Aura-X-Labs/AuraTerm/blob/905285e822ca5dae1e752dff5309dbc8baf2c105/.github/workflows/gpui-p0.yml) 单独检出稳定版，禁用 npm 安装脚本并重建前端，并保留两端回放日志、样本摘要和开窗 JSON。稳定版安装包的构建记录来自[对照提交自己的 CI](platforms.md)。[当前工作流](../../.github/workflows/gpui-p0.yml) 验证原生程序开窗和离线回放。向 `p0/gpui-baseline-*` 分支推送指定路径的变更或在 GitHub 手动运行即可触发。即使开窗失败，工作流仍尝试执行离线步骤并保留失败状态。

## Windows 原始构建记录

以 `git archive d6ed0e9` 导出的独立副本为对照，保留其 npm 和 Rust 锁文件。工作目录原有 `node_modules` 中的 xterm.js 是 5.5.0，未用于此次测试。未运行用户配置下的桌面程序。

| 项目 | 本机结果 |
|---|---|
| 系统 | Windows x64 25H2，构建 26200.8737，Ryzen 7 6800H，16 个逻辑处理器 |
| 显示驱动清单 | AMD Radeon Graphics 32.0.21045.35002、OrayIddDriver 17.50.19.949。GPUI 实测为 Radeon、缩放 150%。Tauri 的实际 WebGL 状态仍待独立开窗核实 |
| 工具链 | rustc 和 cargo 1.93.1，x86_64-pc-windows-msvc，Node 20.20.0，npm 10.8.2，Python 3.13.9。稳定版 CI 使用 Node 24 和 Rust stable，P0 工作流固定 Rust 1.93.0 |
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

另有 12,000 行快速样本。两种长度的 SHA-256、转义记录和复测方法见[合成输出](fixtures/README.md)。

## P1 三平台性能与交互采样

已完成的 Windows 与 Ubuntu 诊断见 [P1 本地验收](p1/README.md)。下表仅跟踪第 4 节正式对照，需在同一台机器上使用两个发行构建采样。

| 平台 | 冷、热启动至可输入提示符 | 空闲与四屏回显、SSH 与 RTT | 会话资源、持续输出 | IME、渲染、关闭回收 |
|---|---|---|---|---|
| Windows x64 | 待测 | 待测 | 已验证离线行序，资源与定速待测 | [四屏模拟中文输入和关闭通过](native.md)，系统 IME 和实际呈现待测 |
| macOS arm64 | 待测 | 待测 | 已验证离线行序，资源与定速待测 | [虚拟 Metal 四屏通过](results/README.md)，实机 IME 和实际呈现待测 |
| Linux x64 | 待测 | 待测 | 已验证离线行序，资源与定速待测 | [X11 软件渲染四屏通过](results/README.md)，物理 GPU、Wayland、IME 和实际呈现待测 |

每台机器单独建立记录。稳定版在 `AuraTerm-042` 工作树中运行 `npm ci --ignore-scripts` 和 `npm run tauri build -- --no-bundle`，原生版在 `AuraTerm-baseline-tools` 工作树中运行 `cargo build --manifest-path native/Cargo.toml --release --locked --features ssh`。下文的 Python 命令均在工具工作树中执行。使用分开的测试系统账号或配置目录，禁用同步，避免访问个人密钥和书签。每轮交替启动顺序，固定 CPU 电源策略、缩放、分辨率、刷新率、字体与实际字号、历史、行列数、shell 及编译优化级别。记录启动参数和测量工具误差。

1. 冷、热各至少 10 次。冷启动在重启并稳定后首次打开，热启动先预热再完全退出。记录启动请求、首帧、首个可输入提示符三时点。用无个人启动脚本的固定 shell，对照提示符后能立即输入。统计从启动请求至可输入提示符的时间，首帧另存。
2. 在会话中运行 `python scripts/gpui-baseline/workload.py echo`。等待 READY，依次循环输入 a 到 z 的单个按键，逐个等对应编号与字符**显示**后再输入下一个。500 次后自动退出，Esc 可中断。通过同一时间源的输入事件与呈现轨迹或高速录像计时，禁止用程序收到字符或写入 stdout 的时刻代替显示。漏号、错屏、重复时保留轨迹并判正确性失败。
3. 分别测试单屏空闲、四屏持续输出、受控 SSH 三组。四屏的一格执行 echo，其余三格各运行 `python scripts/gpui-baseline/workload.py logs`。SSH 端运行相同 echo，独立记录网络往返时间。另记旧版 [queueTerminalInput](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/TerminalComponent.vue) 约 10 毫秒合并等待的入队和 flush 时刻，保留未经修正的原始结果，另做相同合并条件下的诊断。旧版 [rendererMode](https://github.com/Aura-X-Labs/AuraTerm/blob/d6ed0e91b05fafa3a7727c4621a78aa4f6dd6c02/src/settings.ts) 保持 auto，逐轮确认可见终端实际启用 WebGL 或回落 DOM。中途切换渲染器的轮次重测。
4. 每组 1、10、50、100 个总会话，分开记一格可见和四格可见，其余在后台。稳定 60 秒后采集完整进程树内存、CPU、GPU、标签切换时长，单列 Shell 与子进程。为每个平台固定一种共享页统计法，如进程树私有驻留集之和，禁止直接相加重复计算共享页。判定统一取一格可见、九个后台的 10 会话进程树总量，Shell 已包含在总量中。关回单会话并退出，复查子进程、订阅和内存。
5. 独立运行 logs 默认目标为 1,000 行/秒、10 分钟。记录真实耗时、生产与消费字节、行序、队列峰值、最长积压、帧时间、停止后恢复和关闭耗时。工具按绝对时间调度，过载时延长总耗时，保留所有行。仅对未改写的原始二进制采集运行 verify；ConPTY 等会转换控制序列，另在解析入口核对该层的收发计数和可见行序，保留差异。终端截图或只保留历史末尾不足以证明完整性。
6. 在三平台分别手测中文预编辑、候选窗、宽字、组合字符、表情、鼠标选择、粘贴、真彩色、缩放、跨屏 DPI、快捷键、Vim、tmux、快速关闭和同 ID 重开，记录用例、结论和复现方式。任何崩溃、漏字、错屏、重复执行、残留或 IME 阻断都禁止通过。

### 计算性能门槛

```sh
python scripts/gpui-baseline/compare.py --template measurements.json
python scripts/gpui-baseline/compare.py --input measurements.json
```

第一条命令生成空白 JSON。旧版脚本用 `tauri` 保存对照数据，当前分支的脚本已改用 `baseline`。按上述步骤采集后填写同机条件 `setup` 和至少三个独立轮次，每轮 `webgl` 是实际布尔值。两个程序分别填写毫秒数组 `cold_ms`、`warm_ms`、`idle_ms`、`quad_ms`、`ssh_ms`、`rtt_ms` 及 MiB 数组 `memory_10_mib`。只存测量值，误差、原始轨迹和功能结果另附，禁止写账号或会话内容。

输出各组数量、范围、中位数与最近秩 p95，百分比为原生相对旧版变化，负值为改善。各轮的四屏 p95 或 10 会话内存中位数至少同一项下降 20%，另一项与热启动中位数至多上升 10%。任一指标方向反转、跨越对应门槛或轮次间 WebGL 状态变化时要求复测。退出码 0 仅表示数值通过，1 表示复测或未达标，2 表示输入无效。仍需独立审查三平台功能、采样条件、资源残留和数据回退。
