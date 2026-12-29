# P4 独立预览、升级和回退

2026-12-26。**三个平台均保留 Tauri 默认入口。** [第 5 节](../../GPUI-MIGRATION.md)要求逐平台验收。当前已完成 Windows、Ubuntu 内部安装演练。两个版本号表示两份实际构建，未对外发布两个预览版。原生版本独立于稳定版 0.4.2，不修改稳定版标签、网站、签名配置或更新源。

## 0.5.2 Windows 便携预览包

[Windows x64 portable preview](../../../.github/workflows/windows-portable.yml) 在推送 `release/v0.5.*` 分支或手动触发时构建默认功能的 Release 程序，校验版本和解压后的可执行文件，生成 ZIP 与 `SHA256SUMS.txt`。工作流只上传构建产物，发布前需核对构建源码与标签内容一致。保留便携版文件名 `auraterm-native.exe`。

便携包未做 Authenticode 签名。请对照 GitHub 预发布页的 SHA-256 校验下载文件，备份工作区并解压到新目录。用 `.\auraterm-native.exe --profile .\preview.json` 隔离测试。回退时关闭应用，恢复对应版本的工作区备份并启动旧目录中的程序。下方签名清单和安装器命令仅适用于独立安装包。

## 结果

| 检查 | Windows x64 | Ubuntu 24.04 x64 | macOS arm64 |
| --- | --- | --- | --- |
| 独立包 | Inno Setup EXE、旁加载 MSIX | amd64 DEB | .app、DMG 构建脚本 |
| 签名 | 临时 Authenticode 签名，核对各包签名者 | 独立签名清单及 SHA-256 | 已配置临时签名和 Developer ID 路径，未运行 |
| 安装、升级、降级 | EXE 在临时目录通过，未写卸载注册项和快捷方式 | fakeroot + 独立 dpkg 根目录和数据库通过 | 未运行 |
| 窗口 | AMD Radeon，缩放 1.5 | Xvfb、llvmpipe，缩放 1.0 | 未运行 |
| 原生测试 | 83 通过，1 忽略 | 84 通过，2 忽略 | 未运行 |
| 数据往返、损坏拒绝、恢复 | 通过 | 通过 | 未运行 |
| 商店 | MSIX 已签名、解包并核对身份、版本和程序哈希，未注册或上架 | 不适用 | 已加沙箱探针，未经 Apple 签名、沙箱实机验证或公证 |

本轮常规测试跳过外部 RFC 2217 设备，Ubuntu 还跳过另行启动的 P3 OpenSSH 测试。两平台运行时均按内部测试模式验签，不添加系统信任。Linux 隔离数据库不包含宿主依赖，演练仅在该空数据库中使用 `--force-depends`，另用 ldd 和实际开窗验证运行库。正式机器按包管理器正常处理依赖。

- [Windows 记录](windows-x64.json)和 [Linux 记录](linux-x64.json)含两个版本的文件名、哈希、测试公钥指纹及结果。安装包和临时密钥不入库。公钥只用于识别本次演练，不具备正式发行信任。
- 两端各通过 3 项发布脚本测试。Windows 还通过默认、SSH、无默认功能编译检查及全特性 Clippy。Ubuntu 另用 [写入故障脚本](../../../scripts/native-preview/faults.py)限制测试子进程可写文件大小，分别触发 EFBIG 错误和 SIGXFSZ 异常退出。两次均未发布半成品或改写源文件，重新导入后备份和工作区均通过校验。
- [脚本](../../../scripts/native-preview/rehearsal.py)从独立源码分别构建 0.1.0（P3，`c060fee`）和 0.2.0（P4）。首次安装、升级、显式回退后都比对安装文件哈希，再从安装位置开窗。首尾检查四分屏，中间检查工作流日志、规则、上下文和同步状态。拒绝非预期降级和追加字节的包，回退后核对保留的用户工作区。
- [三平台预览 CI](../../../.github/workflows/gpui-p4.yml)仅使用临时测试密钥，权限为只读。它和原有 ci.yml、gpui-p0.yml、release.yml 分开，不触发稳定版发布。同步分支前 GitHub 无法读取本地 P3 固定提交。本轮没有推送或执行远程 Actions。

## 本地复测

从仓库根目录运行。需要 Rust 1.93.1、Python 3.11 以上、OpenSSL 和 [P0 平台依赖](../README.md)。Windows 另需 Inno Setup 6、Windows SDK 的 SignTool、MakeAppx 和 FXC。Ubuntu 使用 dpkg、fakeroot 和可用的 X11 桌面。macOS 使用 Xcode 命令行工具及可开窗的 arm64 会话，直接下载构建只启用 workflows。

```sh
cargo test --locked --workspace --all-features
cargo clippy --locked --workspace --all-targets --all-features -- -D warnings
python -m unittest discover -s scripts/native-preview -p 'test_*.py'
git worktree add --detach ../AuraTerm-previous c060fee
cargo build --manifest-path ../AuraTerm-previous/native/Cargo.toml --target-dir ../AuraTerm-previous/native/target --locked --release --features workflows
cargo build --locked --release
python scripts/native-preview/release.py drill --old ../AuraTerm-previous/native/target/release/auraterm-native --current native/target/release/auraterm --out native/target/p4/rehearsal
```

Windows 将两个可执行文件改为 .exe 后缀。输出目录必须是新路径。若自行设置 CARGO_TARGET_DIR，确保两个版本分开存放。演练仅接收本地可信源码构建的程序，最终会运行它们。成功后得到每版安装包、`release.json`、`release.sig`，以及本次测试公钥和 `drill.json`。本次 Windows 工作树下的目录为 `native/target/p4/verified` 和 `native/target/p4/ubuntu`。Ubuntu 原件在独立 P4 目录 `native/target/p4/verified`。

以上命令使用 0.1.0 作为旧版。若要验证 0.5.1 → 0.5.2 → 0.5.1，将旧版源码提交 `c060fee` 换成 `v0.5.1`，并给 `drill` 加上 `--previous-version 0.5.1`。本页原有的安装记录和文件哈希仅适用于 2026-12-26 的 0.1.0 与 0.2.0 演练。

先在独立渠道核对公钥指纹，再解压并从目标版本目录执行 `openssl dgst -sha256 -verify ../local-test-public.pem -signature release.sig release.json`，将各包 SHA-256 和清单逐项比较。也可直接在仓库内用下方 verify 命令做完整核对。Ubuntu 写入故障复测命令为 `python3 scripts/native-preview/faults.py native/target/release/auraterm`。

### 正式签名路径

`python scripts/native-preview/release.py package BINARY NEW_DIR` 只构建签名候选包，不上传下载站或变更默认入口。下列正式凭据未在演练中使用。不要把签名私钥、证书密码或公证凭据写入仓库、Actions 产物和命令日志。

- 所有平台从外部安全环境读取 `PREVIEW_SIGNING_KEY` 指向的 RSA 签名私钥和 `PREVIEW_TRUSTED_PUBLIC_KEY` 指向的独立可信公钥。清单绑定版本、架构、渠道、内部标志及各包 SHA-256。正式打包不回退到临时密钥。
- Windows 从当前用户证书库按 `PREVIEW_CERT_SHA1` 定位证书。使用 `PREVIEW_TIMESTAMP_URL`、SHA-256 和时间戳签署程序、安装器、卸载器及 MSIX。通过 [SignTool](https://learn.microsoft.com/en-us/windows/win32/seccrypto/signtool) 核验信任。临时测试证书不提供系统信任，不要为本次测试修改根证书库。
- macOS 直接下载需要 `PREVIEW_DEVELOPER_ID` 与钥匙串中的 `PREVIEW_NOTARY_PROFILE`。正式 package 会把签名 DMG 提交给 Apple，批准后装订票据并检查，参见 [Apple 公证文档](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution)。该操作需要发行授权。Mac App Store 验证另用 `--features mac-app-store` 编译，阻断本地 Shell、恢复和探针中的启动路径。 [沙箱探针](../../../scripts/native-preview/sandbox.py)只验证受限包的权限和本地拒绝逻辑，不能替代商店安装测试。
- Linux 使用独立签名清单核对 DEB。当前只提供离线升级，没有配置 APT 源或后台自动更新。

### 升级和程序回退

先关闭应用、停止同步并做下方数据备份。分别在目标平台核验包，公钥须来自独立可信来源。内部演练额外加 `--internal`，并按平台记录核对测试公钥文件哈希。正式验证默认拒绝内部包。以下示例在 0.5.1 和 0.5.2 之间升级和回退，`--installed` 应填写操作前实际安装的版本。

```sh
python scripts/native-preview/release.py verify NEW_DIR --public-key TRUSTED_PEM --installed 0.5.1
python scripts/native-preview/release.py verify OLD_DIR --public-key TRUSTED_PEM --installed 0.5.2 --rollback
```

验证通过后，Windows 使用同一预览安装目录运行 EXE，显式回退才加 `/PREVIEWROLLBACK=1`。MSIX 是独立旁加载路径，不和 EXE 混装。Ubuntu 使用系统包管理器安装选定 DEB。macOS 关闭应用后保留旧 .app，再用 DMG 中同名预览应用替换。三个平台均不覆盖 Tauri 的安装目录。安装后核对版本和开窗再恢复连接。

## 数据迁移和恢复

仅处理经审核的脱敏副本。迁移工具只读指定文件，**不扫描真实配置目录，不接管稳定版凭据库**。开始前保留原始配置和凭据存储的受保护备份。下列命令用 `APP` 代表当前预览版可执行文件。每个目标目录须尚不存在，上级目录须已存在且受当前用户控制。

```sh
APP --preview-data plan legacy-copy
APP --preview-data import legacy-copy trial
APP --preview-data verify trial/before
APP --profile trial/workspace.json
APP --preview-data backup trial/workspace.json rescue
APP --preview-data verify rescue
APP --preview-data export trial/workspace.json legacy-edited
APP --preview-data verify legacy-edited
APP --preview-data restore trial/before restored-legacy
APP --preview-data restore rescue restored-preview
```

1. 源目录包含 `settings.json` 和 `connections.json`。plan 检查格式与 ID，不写入。取消时停在这一步。import 创建工作区及 `before/` 脱敏迁移前备份。工作区经修改后原校验值失效，使用 backup 生成新恢复点。
2. export / restore 通过稳定版 Rust 设置与连接读取器重新加载文件，检查目标数据，再发布暂存目录。保留书签和会话 ID、路径、布局、焦点与兼容扩展。测试包括原生编辑后再读、中文路径、模拟写入失败、取消、残缺目录、文件损坏及重复 ID。Unix 文件权限 0600，外层目录 0700。Windows 继承父目录 ACL，未做跨用户 ACL 迁移。校验摘要用于发现损坏，不能替代独立可信备份。
3. 不带出主密码、密钥、登录规则、历史、快捷命令、AI 配置或远程授权。未知扩展字段会保留，不能把脱敏过滤当作任意数据的秘密检测器。WebView 本地的侧栏尺寸、折叠状态等重置。导出不包含日志、下载、独立服务目录和凭据。测试使用合成锁定状态验证无授权时拒读。真实系统钥匙串需重新授权。不要直接覆盖正在使用的稳定版目录。
4. 异常中断后忽略 `.aura-pending-*`，保留现场，用未改动源和新的目标重试。若出现数据损坏、权限异常、持续崩溃或核心协议不可用，停止该平台分发及同步，保留新数据副本，先恢复 Tauri 入口。优先使用未改动的稳定配置。需要原生版的新修改时，在隔离副本中比较 legacy-edited 与 restored-legacy，核对连接、布局和备份后的变更，再恢复授权和同步。所有活动会话需要重连。本次验证了稳定版读取器，未操作真实稳定版桌面和个人账户。

## 是否切换

运行 `python scripts/native-preview/gate.py` 查看[逐平台证据](readiness.json)。`--require windows-x64`、`--require linux-x64`、`--require macos-arm64` 在不合格时返回非零。判定只读，不会自动改下载链接。P1 性能及正确性、P3 双设备与线上服务、正式签名、MSIX 安装或 macOS 公证及商店验证仍有缺口。按原计划先内部验证，再自选预览，建议至少两个用户预览版本。各平台分别审批，旧安装包和入口仍须保留至少两个稳定发布周期。
