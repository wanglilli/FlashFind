<p align="center"><img src="docs/icon.png" width="124" alt="FlashFind"></p>
<h1 align="center">FlashFind</h1>
<p align="center"><strong>记得文件名的一部分，就能从 Mac 和外接盘里找到它。</strong></p>
<p align="center">Native file search for macOS · Rust · SwiftUI · AppKit</p>
<p align="center"><a href="https://github.com/wanglilli/FlashFind/releases/latest"><strong>下载 macOS 版</strong></a>　·　<a href="docs/BENCHMARKS.md">性能实测</a>　·　<a href="https://github.com/wanglilli/FlashFind/issues">反馈问题</a>　·　<a href="LICENSE">Apache 2.0</a></p>

想找最近修改过的设计稿，忘了存在哪个项目文件夹？按 **⌥ 空格**，输入 `设计 ext:pdf;sketch`，点击「修改时间」，就能从最新的版本开始看。选中文件后按空格预览，按 ⌘ 回车在访达中定位。

![FlashFind 原生界面，按修改时间降序排列的虚构设计文件示例](docs/preview.png)

## 一次搜索，多处查找

- **本机与外接盘一起搜**　分别添加常用文件夹、外接 SSD 或 U 盘。每个位置独立建库，可单独停用、刷新和移除。
- **拔掉硬盘也能查目录**　为指定磁盘打开离线保留，断开后仍可查询上次记录的文件名和路径。离线项有明确标记，重新连接后会核对卷标识并刷新。
- **先过滤，再排序**　保存常用条件，排除构建目录、缓存或隐藏文件。点击名称、所在目录、大小或修改时间，排序作用于全部命中项，再按每页 50 条显示。
- **结果随文件变化**　FSEvents 监听文件变动。普通文件和小目录采用增量更新，后台同步保留上次主动搜索的耗时和仍在当前页的选中项。
- **空闲释放索引映射**　Rust 引擎通过内存映射读取索引。无操作约 15 秒后释放映射，下次搜索重新打开。关闭窗口后仍可从菜单栏唤起。

FlashFind 按名称、路径和元数据查找文件，不读取正文建立全文索引。无需注册账号。文件名和路径以明文保存在本机的 `~/Library/Application Support/FlashFind/`，不会发送给 GitHub。若开启更新检查，应用会访问本项目的 GitHub Releases 接口。

## 安装与更新

需要 **Apple Silicon 和 macOS 14 或更高版本**。当前界面为简体中文。

1. 在 [Releases](https://github.com/wanglilli/FlashFind/releases/latest) 下载 arm64 DMG 和同名 SHA-256 校验文件。在下载目录执行 `shasum -a 256 -c FlashFind-0.4.0-arm64.dmg.sha256` 核对 0.4.0 安装包。
2. 打开 DMG，将 FlashFind 拖到「应用程序」。本版为本地临时签名，未经过 Apple Developer ID 签名与公证。macOS 可能阻止首次打开，也可按下文从源码构建。
3. 启动后选择「添加搜索位置」。默认不扫描全盘。右上角的设置按钮可管理排除规则、过滤器和离线索引。
4. 选择「FlashFind → 检查更新…」，或在「关于与更新」开启每天自动检查稳定版。默认关闭自动检查。发现新版本时可查看发布说明或下载安装包。更新前按 ⌘ Q 退出，再用新版替换原应用，设置保留。

## 常用查询

| 想找什么 | 输入 |
| --- | --- |
| 文件名里有“合同”的 PDF 或 Word 文档 | `合同 ext:pdf;docx` |
| 最近一周修改的表格 | `dm:last7days ext:xlsx;csv` |
| 某个搜索位置里大于 1 GB 的视频 | `vol:素材盘 ext:mov;mp4 size:>1gb` |
| 源码文件，跳过编译输出目录 | `ext:rs;swift !path:/target/` |
| 两组关键词任选一组 | `"Q4 Report" \| 季报` |
| 离线文件夹 | `offline: folder:` |

空格表示条件同时满足，竖线表示任选一组。支持 `*` 和 `?` 通配符。使用 `vol:` 时匹配所选搜索位置的名称。文件夹的大小列留空，排序时按零处理，不递归计算目录容量。

| 快捷键 | 操作 |
| --- | --- |
| ⌥ 空格 | 显示或隐藏搜索窗口 |
| ↓ / 回车 | 进入结果列表 / 打开文件 |
| 空格 / ⌘ 回车 | 快速查看 / 在访达中显示 |
| ⌘ ⇧ C | 复制完整路径 |
| ⌘ [ / ⌘ ] | 上一页 / 下一页 |
| ⌘ , / ⌘ Q | 设置 / 完全退出 |

## 性能与边界

在 Apple Silicon 本机的 400.4 万条合成记录上，按大小降序取前 50 项的中位耗时为 **10.10 ms**，按修改时间为 **11.15 ms**。包括 Rust 接口往返与 JSON 编解码，不含磁盘扫描和窗口绘制。[查看测试条件、P95 和复现步骤](docs/BENCHMARKS.md)。

按名称升序可以利用预排序索引。按大小、目录或时间排序需检查全部命中项，翻到较深的页也会增加工作量。大型目录变化、事件丢失、启动及重连可能触发整处重建。离线索引仅代表最后一次扫描结果。外接盘需要系统能提供唯一卷 UUID。

## 从源码构建

准备 Xcode Command Line Tools 和支持 Rust 2024 的近期稳定版工具链。

~~~sh
git clone https://github.com/wanglilli/FlashFind.git
cd FlashFind
bash scripts/build.sh
open dist/FlashFind.app
~~~

运行 `cargo test --locked --release` 测试核心，执行 `bash scripts/package.sh` 构建并校验 DMG。Rust 命令行工具位于 `target/release/flashfind`。应用源码在 [native](native)，索引和查询引擎在 [src](src)。

## 参与项目

欢迎提交 Issue 和 Pull Request。反馈搜索问题时请附 macOS 版本、查询表达式、预期结果和脱敏样例。请勿上传个人索引或包含真实目录的日志。

## 许可证

FlashFind 采用 [Apache License 2.0](LICENSE) 开源。各项第三方依赖沿用原有许可证，详情见 [第三方许可声明](THIRD-PARTY-NOTICES.txt)。

Copyright © 2026 wanglilli and FlashFind contributors.
