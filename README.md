# spacescan

Windows 磁盘占用扫描器。Rust 单文件实现，不依赖任何第三方 crate，直接调 Win32。

起因：SpaceSniffer 2.1.0.21 在 Win10 上扫 C 盘会频繁「未响应」。查明原因是它给每个文件调
`GetCompressedFileSize()`，碰上被系统独占的文件就失败，然后把错误逐条写进日志控制台——
控制台和主窗口同一个 UI 线程，几万条 append 直接把消息泵堵死，Windows 判 AppHang。
这个实现把「错误」变成计数器，一个字节都不往界面刷。

## 特性

- **并行遍历**：工作队列 + Condvar，线程数默认取 CPU 核数（`--threads` 可调）
- **真实占用**：`GetCompressedFileSizeW`，压缩/稀疏文件按磁盘实际占用算，同时保留逻辑大小
- **不刷屏**：拒绝访问、取不到压缩大小、跳过的重解析点，全部只计数，结束时一行汇总
- **不跟随重解析点**：junction / symlink / OneDrive 占位不进去，不会重复计数也不会打转
- **超长路径**：内部统一加 `\\?\` 前缀，超过 260 字符照扫
- **自包含报告**：输出单个 HTML，squarified treemap，点击下钻、右键/Esc 返回、名称过滤、悬停看全路径
- **零依赖**：`std` + 手写 `kernel32` 绑定，`cargo build --offline` 就能过

## 用法

```
spacescan.exe <目录> [--out report.html] [--json data.json] [--threads N]
```

示例：

```
spacescan.exe C:\ --out C:\scan-c.html
spacescan.exe D:\deepseek --json d.json --threads 8
```

控制台输出：耗时、目录/文件数、总占用与逻辑大小、跳过计数、Top 20 大项。
报告默认写在当前目录，文件名由扫描路径派生，也可以用 `--out` 指定。

## 构建

需要 Rust 1.70+，Windows。

```
cargo build --release
```

产物：`target\release\spacescan.exe`（约 300 KB，无运行时依赖）。

## 说明与限制

- **Windows only**。Linux/macOS 得换目录遍历和 `st_blocks`。
- **未去重硬链接**：同一个文件被多个目录硬链接时会被重复计入（WizTree 这类读 MFT 的实现才有 FileId 去重）。
- **建议以管理员身份运行**：否则 `System Volume Information`、其他用户目录、`C:\ProgramData` 下部分受保护目录会被拒绝——程序只记数，不会卡住。
- 扫描速度取决于盘上文件数：本机 10.9 万文件 / 20 GB 约 14 秒（4 线程），比读 MFT 的方案慢，但不需要管理员权限也能跑完，且绝不会挂死界面。

## License

MIT
