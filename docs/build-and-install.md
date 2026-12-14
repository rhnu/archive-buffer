# 构建与安装

## 从源码构建

在 Windows x64 上安装 Rust 的 MSVC 工具链和 Visual Studio C++ 构建工具，然后在仓库根目录运行以下命令。

```powershell
cargo build --locked --release
.\target\release\abuf.exe --help
```

项目随附从 [7-Zip ZS 固定提交](https://github.com/mcmilk/7-Zip-zstd/commit/430e33f611df800852e19fb97f5a34dbd8a100c6) 构建的 Windows x64 完整版 `7z.dll`，扩展解码器已编入 DLL。常规构建直接复制这份运行库，无需安装 7-Zip。需要重新构建 DLL 时，使用随附的 `7-Zip-ZS-src.tar.gz` 并按[来源与构建说明](../vendor/7zip-x64/7-Zip-NOTICE.txt)操作。

分发时，将 `target/release/` 中的 `abuf.exe`、项目的 `LICENSE`、`7z.dll` 及其许可文件、来源声明和对应源码包放在一起。通过下载分发二进制时，在下载处提供该版本 archive-buffer 完整对应源码的获取方式。程序从可执行文件所在目录加载 DLL。[项目许可](../LICENSE) · [构建脚本](../build.rs)

## 生成 MSI

打包还需要 .NET SDK。在仓库根目录运行以下命令生成安装包。

```powershell
dotnet build .\packaging\archive-buffer.wixproj -c Release -p:AcceptEula=wix7
```

`AcceptEula=wix7` 表示接受 WiX 7 构建工具的条款。WiX 项目会从 Cargo 读取版本，构建 x64 Release 程序，并将程序和 7-Zip ZS 配套文件打包到 `target/msi/abuf-<版本>-x64.msi`。[WiX 构建工具条款](https://github.com/wixtoolset/wix/blob/v7.0.1/OSMFEULA.txt) · [构建入口](../packaging/archive-buffer.wixproj) · [安装包定义](../packaging/Package.wxs)

## 发布到 GitHub

推送任意 Git 标签都会触发[发布工作流](../.github/workflows/release.yml)。构建成功后，工作流会为该标签创建 GitHub Release，自动生成发布说明并附上 x64 MSI。安装包版本取自 `Cargo.toml`，打标签前请确认版本号。

## 安装范围与静默安装

双击 MSI 后可选择安装范围，在下一页更改安装目录和 PATH 选项。

| 安装范围 | 默认目录 | 默认加入 |
| --- | --- | --- |
| 当前用户（默认） | `%LOCALAPPDATA%\Programs\ABUF` | 用户 PATH |
| 所有用户（需要管理员权限） | `%ProgramFiles%\ABUF` | 系统 PATH |

安装后打开新终端，运行 `abuf --version` 即可查看版本。通过 Windows 的“已安装的应用”卸载时，安装器会移除它添加的 PATH 项。[安装向导](../packaging/UI.wxs)

静默安装示例使用版本 `0.3.0`，请按手中的 MSI 文件名替换。第一条命令安装给当前用户，第二条供管理员在提升权限的终端中为所有用户安装。

```powershell
msiexec /i abuf-0.3.0-x64.msi /qn /norestart
msiexec /i abuf-0.3.0-x64.msi ALLUSERS=1 /qn /norestart
```

两种方式都可追加 `ADD_TO_PATH=0` 跳过 PATH 设置，或追加 `INSTALLFOLDER="D:\Tools\ABUF"` 指定安装目录。

[中文使用说明](../README.zh-CN.md) · [English README](../README.md)
