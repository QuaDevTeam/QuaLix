# 自带 FFmpeg 的 QuaLix 导入工具

解压与打包机操作系统和 CPU 匹配的 `qualix-importer-<target>.zip`，保留整个目录。进入该目录即可导入视频，运行期间无需安装 FFmpeg 或下载组件。

```sh
./qualix encode opening.mp4 opening.qlx
./qualix encode cinematic.mov cinematic.qlx --quality perceptual --profile dense
```

Windows PowerShell 使用 `.\qualix.exe encode opening.mp4 opening.qlx`。整包可移动，也可以从其他工作目录用绝对路径调用。原片与输出路径相对于调用时的工作目录。输入轨道选择、场序、HDR 和透明度选项见同目录的 `import.md`。

| 包内路径 | 用途 |
| --- | --- |
| `qualix` 或 `qualix.exe` | QuaLix 编码、解码和检查 |
| `media-tools/` | 配套的 ffprobe 和 ffmpeg，供 CLI 作为独立进程调用 |
| `qualix-importer.json` | 目标架构、第三方组件版本、系统库依赖以及各文件的 SHA-256 |
| `notices/` | 第三方许可和声明 |
| `sources/` | 与媒体工具对应的上游源码归档、校验值和构建脚本 |

随包的 FFmpeg 以 LGPL 2.1 或更高版本配置构建，启用 dav1d、libvpx 和 zlib，以覆盖 AV1 软件解码、透明 WebM 和 PNG 等输入。完整源码和构建脚本可直接在包内取得。游戏侧集成使用 QuaLix 解码 SDK。[FFmpeg 许可说明](https://ffmpeg.org/legal.html)
