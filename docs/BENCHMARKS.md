# FlashFind 0.4.0 性能记录

测试机器为 Apple Silicon Mac，macOS 15.7.2，arm64 Release 构建。基准使用一份 1,001,000 条记录的离线索引，复制为四个文件以模拟四个搜索位置。每份加入 128 个增量覆盖项。四个位置共 4,004,000 条记录，内容结构重复。测试返回 50 条且包含准确总数，计入 Rust C 接口往返和 JSON 编解码。磁盘建库、增量文件写入和窗口渲染单独处理。

| 空搜索场景 | 次数 | P50 | P95 |
| --- | ---: | ---: | ---: |
| 默认名称升序，索引已打开 | 500 | 0.134 ms | 0.211 ms |
| 每轮替换一个位置的增量索引 | 100 | 0.306 ms | 1.175 ms |
| 名称降序 | 21 | 0.207 ms | 0.230 ms |
| 大小降序 | 21 | 10.104 ms | 10.346 ms |
| 修改时间降序 | 21 | 11.152 ms | 37.071 ms |
| 所在目录降序 | 21 | 22.907 ms | 26.910 ms |

首次引擎调用耗时 11.90 ms，未清空操作系统缓存。排序耗时会受同名比例、路径长度、过滤条件和页码影响。以上数字不代表真实外接盘读写速度。

## 复现

下列命令会在临时目录创建 100 万个文件和 1,000 个目录。请预留空间，确保 target/million 尚不存在。正常完成后样本文件会清理，索引保存在 target/million/0.ffi。

~~~sh
bash scripts/build.sh
cargo test --release --locked
cargo run --release --locked --example million -- target/million 1000
cargo test --release --locked --test scale -- --ignored --nocapture
~~~

使用 `bash scripts/build.sh verify` 和 `./target/Smoke "$PWD/target/million/0.ffi"` 可运行原生窗口测试。它需要桌面会话，并会重新生成 docs/preview.png。展示图用虚构文件名和路径。窗口内存测试使用单份百万条目样本。
