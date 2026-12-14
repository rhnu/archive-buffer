# archive-buffer

[简体中文](README.zh-CN.md)

`abuf` extracts nested archives on 64-bit Windows. It opens each layer in memory and writes the final files to disk with their folder structure intact.

Supported formats include ZIP, RAR, 7z, TAR and nine single-file compression formats — Zstandard, LZ4, LZ5, Lizard, Brotli, Lzip, Gzip, XZ and Bzip2. The bundled 7-Zip ZS library also decodes 7z archives using Zstandard, LZ4, LZ5, Lizard or Brotli and ZIP archives using Zstandard method 93.

## Install

Run the x64 MSI installer. Keep the **Add to my PATH** option selected, then open a new terminal.

## Extract an archive

```powershell
abuf "photos.7z"
```

The files appear in `photos.7z.unpacked` beside the archive. If an output file already exists, `abuf` stops and leaves that file intact.

| To | PowerShell example |
| --- | --- |
| Extract the contents of a compressed TAR | `abuf "project.tar.zst"` |
| Recover a single file named `logs.txt` | `abuf "logs.txt.lz4"` |
| Choose an output folder (`--output`) | `abuf "photos.7z" -o "D:\Photos"` |
| Supply a password (`--password`) | `abuf "private.7z" -p 'example password'` |
| Try to free RAM before extraction (`--trim-memory`) | `abuf "large.7z" -m` |
| Open renamed volumes in order (`--volume`) | `abuf "first.mp4" -v "second.bin" -v "third.dat"` |

For a split archive with standard filenames, keep the volumes together and pass the first one. If an archive needs a password, you can enter it at the prompt. Run `abuf --help` for all options.

With `-m`, `abuf` asks Windows to trim the working sets of other processes in your current logon session once before setting the initial memory limit. Apps stay open and may briefly slow down when they access those pages again. Trimming is off by default. Inaccessible processes are skipped, and trimming errors do not stop extraction.

ZIP, RAR and 7z archives can follow a media prefix. TAR and compressed streams must start at the beginning of the file. Keep the `.br`, `.brotli` or `.tbr` extension for raw Brotli. If a stream has no original name, `abuf` removes the compression suffix or uses `data` if the suffix does not match.

## Progress and logs

In a terminal, `abuf` lists each archive layer and updates progress in place. Percentages apply to the current stage. When the total is unknown, a spinner shows activity alongside the elapsed time. The final summary includes file counts, the destination, elapsed time, and peak memory.

The default `--display auto` selects plain logs when stderr is redirected, in CI, or in a limited terminal. Scripts and AI tools running in a pseudo-terminal can request plain logs explicitly.

```powershell
abuf "photos.7z" --display plain 2> abuf.log
```

Use `--display progress` to request human-readable output. Set `NO_COLOR` to disable colors while keeping the progress bar in a terminal.

[Extraction and memory use (中文)](docs/extraction.md) · [Building and installing (中文)](docs/build-and-install.md)

## License

archive-buffer is licensed under [GPL-3.0-only](LICENSE). The bundled 7-Zip ZS library has its own [license terms](vendor/7zip-x64/7-Zip-License.txt).
