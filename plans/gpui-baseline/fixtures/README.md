# P0 合成终端输出

[logs.json](logs.json) 保存两个固定长度样本的 SHA-256 和六条转义记录，覆盖首行、红色分量从 255 回到 0 的边界及两个样本的末行。样本全部由 [workload.py](../../../scripts/gpui-baseline/workload.py) 合成，不含会话记录、时间戳或账号数据。

| 用途 | 行数 | 字节数 | 内容 |
|---|---:|---:|---|
| CI 快速复测 | 12,000 | 768,000 | 完整样本的前 12,000 行 |
| 三平台基线 | 600,000 | 38,400,000 | 每秒 1,000 行持续 10 分钟所需的完整输出 |

每条记录固定 64 字节。将 JSON 字符串解码后直接编码为 UTF-8，保留 ESC、真彩色 SGR、九位行号、中文、分解形式的 `e` 加 U+0301 以及 CRLF。记录从 1 开始。摘要覆盖生成的二进制文件，在三平台上应完全一致。

## 在仓库根目录复测

选择尚未使用的文件名。`--file` 直接写入原始字节，跳过限速，不受终端编码和 Shell 重定向影响。

```sh
python scripts/gpui-baseline/workload.py logs --lines 12000 --file p0-ci.bin
python scripts/gpui-baseline/fixture.py p0-ci.bin
python scripts/gpui-baseline/workload.py logs --file p0-full.bin
python scripts/gpui-baseline/fixture.py p0-full.bin
```

[校验器](../../../scripts/gpui-baseline/fixture.py) 按字节数选择样本，核对转义记录、每行字节和完整摘要。成功时输出包含 `lines`、`bytes` 和 `sha256` 的 JSON，失败时退出码非零。两次回放应使用同一个已校验文件。

```sh
node scripts/gpui-baseline/xterm.cjs p0-full.bin
cargo run --locked --release --manifest-path crates/terminal-model/Cargo.toml --example replay -- p0-full.bin
```

Node 使用对照版锁定的 xterm.js 6.0.0。两个解析器均按 80 × 24、10,000 行历史、每批 1,000 行回放并检查行序。离线回放无法衡量屏幕呈现时延。定速输出、回显和实际窗口的采样方法见[基线报告](../README.md)。
