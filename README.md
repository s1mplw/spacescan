# spacescan

Windows 磁盘占用扫描器，**原生 GUI**。Rust 单进程实现，不依赖任何第三方 crate：
自己绑 Win32 + GDI 画窗口和 treemap。

起因：SpaceSniffer 2.1.0.21 在 Win10 上扫 C 盘会频繁「未响应」。查明原因是它给每个文件调
`GetCompressedFileSize()`，碰上被系统独占的文件就失败，然后把错误逐条写进日志控制台——
控制台和主窗口同一个 UI 线程，几万条 append 直接把消息泵堵死，Windows 判 AppHang。
这个实现把「错误」变成状态栏上的计数器，一个字符都不往界面刷；扫描全程在工作线程，界面不卡。

## 特性

- **原生窗口**：纯 Win32 + GDI 双缓冲绘制，无运行时依赖，无 WebView
- **嵌套 treemap**：目录块里直接嵌子块，块内渐变填充、独立标题条（名称 + 大小），层级一眼看清
- **右侧详情面板**：选中项的完整路径、逻辑/实际占用、子项统计，一键「在资源管理器中打开」，下方是本层占用排行（可点）
- **可点击面包屑**：工具栏里点任意层级直接跳回
- **交互**：左键进入、右键/Esc 返回、F5 重扫、Ctrl+O 换目录、悬停高亮 + 浮动提示
- **并行遍历**：工作队列 + Condvar，线程数默认取 CPU 核数
- **真实占用**：`GetCompressedFileSizeW`，压缩/稀疏文件按磁盘实际占用算，同时保留逻辑大小
- **不刷屏**：拒绝访问、锁定的文件、跳过的重解析点，全部只计数，扫描期间状态栏实时刷新
- **不跟随重解析点**：junction / symlink / OneDrive 占位不进去，不重复计数也不打转
- **超长路径**：内部统一加 `\\?\` 前缀，超过 260 字符照扫
- **启动即选目录**：双击运行弹系统「选择文件夹」框，也可以命令行传路径跳过选择

## 用法

```
spacescan.exe                 # 弹文件夹选择框
spacescan.exe D:\             # 直接扫 D 盘
```

命令行版（脚本/无界面环境）：

```
spacescan-cli.exe <目录> [--threads N] [--top N]
```

## 构建

需要 Rust 1.70+，Windows：

```
cargo build --release
```

产物：
- `target\release\spacescan.exe` —— GUI
- `target\release\spacescan-cli.exe` —— 命令行

## 说明与限制

- **Windows only**。
- **未去重硬链接**：同一文件被多个目录硬链接时会被重复计入（读 MFT 的实现才能按 FileId 去重）。
- **建议以管理员身份运行**：否则 `System Volume Information`、其他用户目录、`C:\ProgramData`
  下部分受保护目录会被拒绝——程序只记数，不会卡住。
- 速度取决于盘上文件数：本机 12.9 万文件 / 22 GB 约 8 秒（4 线程），整盘 C: 95.5 万文件 / 89.9 GB 约 130 秒。

## License

MIT
