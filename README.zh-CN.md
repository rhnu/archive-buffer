# archive-buffer

[English](README.md)

`abuf` 是适用于 64 位 Windows 的命令行解压工具。它在内存中逐层打开嵌套压缩包，按原有目录结构将最终文件写入磁盘。

支持 ZIP、RAR、7z、TAR 和九种单文件压缩格式，包括 Zstandard、LZ4、LZ5、Lizard、Brotli、Lzip、Gzip、XZ 和 Bzip2。随附的 7-Zip ZS 还能解压使用 Zstandard、LZ4、LZ5、Lizard 或 Brotli 的 7z 包，以及使用 Zstandard 方法 93 的 ZIP 包。

## 安装

运行 x64 MSI 安装包，保留 **Add to my PATH** 选项。安装完成后打开新的终端。

## 解压

```powershell
abuf "照片.7z"
```

文件会解压到压缩包旁的 `照片.7z.unpacked` 目录。遇到已有的同名文件时，`abuf` 会停止并保留该文件。

| 用途 | PowerShell 示例 |
| --- | --- |
| 直接解出 TAR 中的文件 | `abuf "项目.tar.zst"` |
| 还原单个文件 `日志.txt` | `abuf "日志.txt.lz4"` |
| 指定输出目录（`--output`） | `abuf "照片.7z" -o "D:\照片"` |
| 指定密码（`--password`） | `abuf "加密包.7z" -p '示例密码'` |
| 解压前尝试腾出物理内存（`--trim-memory`） | `abuf "大型压缩包.7z" -m` |
| 按顺序指定已改名的分卷（`--volume`） | `abuf "上集.mp4" -v "附件.bin" -v "补充.dat"` |

标准命名的分卷放在同一目录，传入第一卷即可。加密包也可以按提示输入密码。运行 `abuf --help` 可查看全部选项。

`-m` 默认关闭。启用后，`abuf` 在计算初始内存上限前，请求 Windows 收缩当前用户本次登录会话中其他进程的工作集。程序会保持运行，重新访问这些内存时可能短暂变慢。详见[内存与输出](docs/extraction.md#内存与输出)。

ZIP、RAR 和 7z 支持媒体前缀。TAR 和单文件压缩流从文件开头识别。原始 Brotli 流请保留 `.br`、`.brotli` 或 `.tbr` 后缀。详见[格式识别和命名](docs/extraction.md#格式识别和命名)。

## 进度与日志

手动运行时，`abuf` 会逐层列出压缩包，并在原处刷新当前阶段的进度。百分比针对当前阶段。总量未知时显示活动指示和已用时间。完成后会保留文件数、输出目录、耗时和峰值内存。

默认的 `--display auto` 在标准错误流重定向、CI 环境或功能受限的终端中使用纯文本日志。脚本或 AI 工具使用伪终端时，可以显式指定 `plain`。

```powershell
abuf "照片.7z" --display plain 2> abuf.log
```

使用 `--display progress` 可强制使用易读的输出格式。设置 `NO_COLOR` 可关闭颜色，保留终端进度条。

[分层解压与内存](docs/extraction.md) · [构建与安装](docs/build-and-install.md)

## 许可

archive-buffer 采用 [GPL-3.0-only](LICENSE)。随附的 7-Zip ZS 库适用其自身的[许可条款](vendor/7zip-x64/7-Zip-License.txt)。
