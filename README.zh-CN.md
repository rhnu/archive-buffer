# archive-buffer

[English](README.md)

`abuf` 是适用于 64 位 Windows 的命令行解压工具，支持 ZIP、RAR 和 7z。它在内存中逐层打开嵌套压缩包，按原有目录结构将最终文件写入磁盘。

## 安装

运行 x64 MSI 安装包，保留 **Add to my PATH** 选项。安装完成后打开新的终端。

## 解压

```powershell
abuf "照片.7z"
```

文件会解压到压缩包旁的 `照片.7z.unpacked` 目录。遇到已有的同名文件时，`abuf` 会停止并保留该文件。

| 用途 | PowerShell 示例 |
| --- | --- |
| 指定输出目录（`--output`） | `abuf "照片.7z" -o "D:\照片"` |
| 指定密码（`--password`） | `abuf "加密包.7z" -p '示例密码'` |
| 按顺序指定已改名的分卷（`--volume`） | `abuf "上集.mp4" -v "附件.bin" -v "补充.dat"` |

标准命名的分卷放在同一目录，传入第一卷即可。加密包也可以按提示输入密码。运行 `abuf --help` 可查看全部选项。

[分层解压与内存](docs/extraction.md) · [构建与安装](docs/build-and-install.md)

## 许可

archive-buffer 采用 [GPL-3.0-only](LICENSE)。随附的 7-Zip 库适用其自身的[许可条款](vendor/7zip-x64/7-Zip-License.txt)。
