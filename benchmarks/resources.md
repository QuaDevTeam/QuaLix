# QuaLix 解码成本、压缩倍数与原片画质

2026-12-01，Apple M5 Max、macOS 27.2.1、FFmpeg 9.0.2。六段不透明 SDR 游戏素材上，QuaLix 的无损 `playback` 档合计压缩 6.86 倍，软件解码平均使用 0.10 ms CPU/帧。`compact` 压缩 15.17 倍，解码使用 0.45 ms CPU/帧。同一组素材按统一画质门槛选最小文件，QuaLix 达到 22.79 倍，VP9 为 24.03 倍，AV1 为 30.83 倍。[全部原片与输出 SHA-256、逐档画质、时间与内存](m5-max-resources.json)

共重新完成 373 项编码和原片画质比较，包括九段主矩阵的 296 项、原尺寸片头的 17 项，以及十段素材上 playback 质量阶梯的 60 项。阶梯保留 q0 复测。另外对 35 组文件做硬解表面和 RGBA 读回。

## 测量条件

- 九段基准原片包含静止绘景、局部叠层、平移、片头、频繁切镜、Sintel、透明 UI 和带 alpha 的 PQ、HLG 渐变。SDR 为 384×216、54 帧，HDR 为 256×144、24 帧。另取片头原生 960×540 的全长 96 帧。所有对照都是 24 fps，最大 GOP 为 24。原片指送入各编码器的同一份 RGBA8 或打包 RGB10A2 像素，包含透明像素下的 RGB。九段的哈希与此前冻结的原片一致。
- 压缩倍数为原始打包字节总数除以完整文件字节总数。无损逐帧解码并比较 SHA-256。对有损输出，在黑、白底上逐帧计算质量。门槛要求最差帧 SSIM ≥ 0.99，最差帧像素 P95 的 SDR ΔE00 ≤ 2、HDR ΔEITP ≤ 1，最差时间差 RMS ≤ 0.01，alpha 误差为零。另查 HDR 平面输出的 10 位 alpha，保留 RGB PSNR 和最大通道误差。这些是游戏资产的验收条件，主观观感仍需观看验证。
- 编码从打包原片起算，包括所需的转换。解码通过同一管道交付完整 RGBA 或 HDR 平面数据。CPU 为子进程用户态与内核态用时之和，单位 ms/帧。表中编码测一次，解码取三个新进程中位数，RSS 取各片中最高的进程峰值。CPU 包括启动、读写和像素转换，FFmpeg 与 QuaLix 的程序开销也计入。软件编解码限制编解码器线程，个别库及系统组件仍可使用辅助线程。硬件服务、电量和整机功耗没有进程级归因。
- 原生表面、核心解码、播放器和管道各自计时。核心 P99 包含关键帧，按整段顺播重复测量。随机跳转另计 128 次。短样片只描述实际覆盖的帧型。

## 同一批六段不透明 SDR

**逐字节无损**。每行最差帧 SSIM 均为 1，RGB 和 alpha 最大误差均为 0。六段共 324 帧。

| 编解码器和设置 | 压缩倍数 | 编码 CPU ms/帧 | 编码 RSS MiB | 解码 CPU ms/帧 | 解码 RSS MiB |
| --- | ---: | ---: | ---: | ---: | ---: |
| QuaLix fast | 5.59× | 0.82 | 4.6 | 0.11 | 2.6 |
| QuaLix playback | 6.86× | 2.56 | 5.0 | 0.10 | 2.6 |
| QuaLix compact | 15.17× | 4.67 | 7.2 | 0.45 | 2.7 |
| QuaLix dense | 15.28× | 13.45 | 8.2 | 0.44 | 2.7 |
| H.264 x264rgb CRF 0 | 12.13× | 3.87 | 38.8 | 2.25 | 23.5 |
| HEVC x265 RGB lossless | 11.64× | 14.80 | 72.8 | 2.14 | 23.1 |
| VP9 libvpx RGB lossless | 10.98× | 19.73 | 59.5 | 2.39 | 23.0 |
| AV1 libaom RGB lossless | 12.14× | 18.63 | 25.3 | 2.01 | 23.1 |
| FFV1 level 3 | 3.83× | 3.04 | 34.1 | 3.24 | 19.1 |

**同一画质门槛**。对每种编码器、每段片分别在已测档位中挑选最小的合格文件，再合计体积。该比较量化实际测过的候选，编码 CPU 只含最终档位的一次编码。自动选档需要额外搜索。QuaLix 的 `perceptual dense` 实际包含选档和复核，六段均通过，达到 17.56×，编码 24.62 ms CPU/帧。

| 编解码器 | 压缩倍数 | 编码 / 解码 CPU ms/帧 | 编码 / 解码 RSS MiB | 最差帧 SSIM | 最差帧 ΔE00 P95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| QuaLix | 22.79× | 11.75 / 0.38 | 8.0 / 2.7 | 0.9923 | 1.54 |
| H.264 RGB | 20.48× | 4.66 / 1.62 | 47.4 / 23.8 | 0.9923 | 1.47 |
| HEVC RGB | 18.56× | 14.00 / 1.69 | 75.3 / 22.7 | 0.9928 | 1.64 |
| VP9 RGB | 24.03× | 12.23 / 1.54 | 52.8 / 21.5 | 0.9939 | 1.81 |
| AV1 RGB | 30.83× | 21.05 / 1.35 | 25.3 / 23.6 | 0.9921 | 1.95 |
| ProRes 4444 | 2.16× | 7.42 / 2.67 | 28.5 / 21.5 | 0.9999 | 0.58 |

![六段不透明 SDR 合计，同一画质门槛下各编码器的压缩倍数、编码和解码 CPU 毫秒每帧](resource-tradeoffs.png)

## 连续运动与专用视频硬件

960×540 原生片头共 4 秒，原片 199.07 MB。下表对比同一输入。PSNR 针对原始 RGB 码值，SSIM 取最差帧。软件交付和原生硬件表面两列均为进程 CPU。

| 设置 | 文件 MB | RGB PSNR dB | 最差 SSIM | ΔE00 P95 | 编码 CPU ms/帧 | 软件交付 CPU ms/帧 | 硬解原生表面 CPU ms/帧 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| QuaLix playback q0 | 81.68 | ∞ | 1.0000 | 0 | 52.92 | 0.92 | — |
| QuaLix compact q0 | 35.75 | ∞ | 1.0000 | 0 | 94.37 | 5.66 | — |
| QuaLix playback q2 | 62.81 | 46.46 | 0.9937 | 1.54 | 48.90 | 0.79 | — |
| QuaLix dense q2 | 23.10 | 46.46 | 0.9937 | 1.54 | 226.43 | 5.10 | — |
| H.264 RGB CRF 8 | 18.86 | 51.61 | 0.9956 | 1.54 | 54.78 | 12.84 | — |
| H.264 4:2:0 CRF 18 | 1.26 | 39.09 | 0.9850 | 3.93 | 14.80 | 3.94 | 0.33 |
| HEVC 4:2:0 10 位 CRF 18 | 1.24 | 39.70 | 0.9883 | 3.89 | 48.16 | 6.75 | 0.33 |
| AV1 4:2:0 10 位 CRF 20 | 1.00 | 38.70 | 0.9867 | 4.12 | 15.64 | 3.88 | 0.29 |
| VideoToolbox H.264 编码，目标 0.5 bpp | 3.04 | 39.49 | 0.9801 | 5.10 | 1.45 | 4.88 | 0.41 |
| VideoToolbox HEVC 编码，目标 0.5 bpp | 2.92 | 40.34 | 0.9862 | 4.63 | 1.69 | 6.55 | 0.36 |

对于允许色度抽样的长过场，实测硬解的 H.264、HEVC、AV1 在文件大小和宿主解码 CPU 上都占优。六段 SDR 合计，三个软件编码的 4:2:0 发行档分别达到 144.80×、143.55×、145.17×，最差 ΔE00 P95 为 13.28、13.29、13.33。对于需要逐像素无损、带透明边缘或保留 RGB 的资产，上表的 RGB 档给出了相应代价。片头使用 `playback q2` 可降至 62.81 MB，像素与 `dense q2` 完全一致。

VideoToolbox 编码显式关闭软件回退。原生解码探针将相同压缩样本无重编码转封装，要求创建硬解会话，并核查会话实际使用硬件。每帧等待输出可供 Metal 使用的表面。另以 FFmpeg 显式读回 RGBA 测应用需要 CPU 像素时的成本。六段小片的 AVC / HEVC / AV1 原生表面约用 0.51 / 0.50 / 0.51 ms CPU/帧，RGBA 读回约用 1.36 / 1.38 / 1.34 ms CPU/帧。原生进程峰值约 17.4 MiB，读回进程峰值为 26.4–26.9 MiB。内核、媒体引擎和系统服务的内存另计。[Apple 硬解会话要求](https://developer.apple.com/documentation/videotoolbox/kvtvideodecoderspecification_requirehardwareacceleratedvideodecoder) · [FFmpeg 硬件加速文档](https://ffmpeg.org/ffmpeg.html)

## 透明 UI、PQ 与 HLG

透明 UI 的无损压缩倍数分别为 QuaLix compact 205.91×、playback 74.62×、VP9 RGBA 71.59×、FFV1 3.37×。相应解码 CPU 为 0.16、0.07、0.92、3.72 ms/帧。QuaLix 的自动选档保留了完整 alpha，得到 260.45×、RGB PSNR 51.23 dB、最差 SSIM 0.9985。VP9 RGBA CQ16 达到 141.72×，alpha 最大误差 21 个 8 位码值。ProRes 4444 在该片的最大 alpha 误差为 1。

两段带 alpha 的 HDR 渐变使用相同打包样本与各自的传递函数。QuaLix compact 和 playback 都逐样本还原，达到 34.91×，解码约 0.15–0.16 ms CPU/帧。FFV1 与 VP9 无损分别为 15.43× 和 12.00×。VP9 CQ16 达到 101.09×，最差帧 P95 的 ΔEITP 在 PQ 为 4.11、HLG 为 2.56。ProRes 的打包两位 alpha 在回转后看似一致，独立检查 10 位平面时，最大 alpha 误差为 2。此处的结论限于两段渐变。

## 解码预算与设备

`playback` 让编码器搜索 LZ4 匹配和共享关键帧，全片使用块操作。解码只需要一张持久表面、每个 GOP 8 字节的索引和至多 32 KiB 块缓冲。文件读取另有 64 KiB。默认 `compact` 能额外使用至多 64 KiB 熵表。预算校验保留完整码流语法的上限。同一份紧凑档文件交给改动前后的解码器，在三轮交替测量中，q0 片头、平移、Sintel 的平均核心帧时间分别缩短 6.8%、10.8%、1.8%，透明 UI 和切镜分别增加约 2.0%、1.9%。编码档位与解码查表改动均沿用唯一的 QLX v2 码流。

| M5 Max 无损样片 | 档位 | 压缩倍数 | 核心解码 P99 ms | 随机跳转 P95 ms | 编码 / 解码峰值 RSS MiB |
| --- | --- | ---: | ---: | ---: | ---: |
| 1080p60 局部 UI，120 帧 | compact | 593.42× | 28.56 | 29.57 | 45.0 / 10.3 |
| 同上 | playback | 198.09× | 2.35 | 3.75 | 37.9 / 10.2 |
| 同上 | raw-keys | 29.71× | 0.40 | 1.06 | 43.3 / 10.3 |
| 4K120 PQ UI，4 帧 | playback | 8.20× | 10.54 | 10.13 | 114.5 / 33.9 |
| 同上 | raw-keys | 4.00× | 1.53 | 1.38 | 129.6 / 34.0 |
| 8K119.88 HLG 平移，4 帧 | playback | 8.66× | 41.00 | 42.88 | 442.1 / 128.9 |
| 同上 | raw-keys | 4.00× | 6.88 | 8.94 | 510.8 / 128.9 |

1080p60 UI 重播五遍，`playback` 的 600 次解码都在 16.67 ms 内，`compact` 有 20 次超时。4K 和 8K 的 `playback` 每轮关键帧都超过约 8.33 ms。8K 的一张 RGB10A2 表面本身占 126.56 MiB。四帧 UHD 样片用于暴露首帧与峰值内存，持续帧率、复杂动态内容和手机热稳定性需各自验证。

下表为同一台 M5 Max 上运行不同产物的实测。共同输入为完整 960×540 无损片头。各宿主逐帧核对同一份原片。移动模拟器和 Linux VM 借用宿主 CPU，CrossOver 运行 Windows x86-64 二进制。当前物理设备证据覆盖这台 Mac。

| 宿主 | playback 核心 P99 ms | compact 核心 P99 ms |
| --- | ---: | ---: |
| macOS ARM64 | 0.88 | 7.70 |
| iOS 27.2，iPhone 17 模拟器 | 0.93 | 7.10 |
| Android 15 ARM64 模拟器，2 vCPU、1536 MiB、16 KiB 页 | 1.04 | 9.11 |
| Linux ARM64 VM，1 vCPU、256 MiB | 1.79 | 9.07 |
| Windows x86-64，CrossOver | 1.19 | 36.80 |

Web SDK 可从文件按需读取。Chrome 158 Dedicated Worker 在两种模式下均校验了全部帧和跳转后的像素。960×540 片头的 WASM 线性内存，整文件模式为 playback 81.06 MiB、compact 37.25 MiB，按需读取时两者均为 3.25 MiB。此次最大单次读取 64 KiB。浏览器进程、文件系统页缓存和 GPU 表面独立占用内存。多轮尾延迟见下表和原始数据。[宿主调用方式](../docs/hosts.md)

| Chrome Worker，五次独立进程 | WASM 线性内存 MiB | 核心 P99 中位数 ms | 各轮 P99 范围 ms |
| --- | ---: | ---: | ---: |
| playback，整文件 | 81.06 | 1.0 | 1.0–1.1 |
| playback，文件按需读取 | 3.25 | 3.0 | 2.5–9.2 |
| compact，整文件 | 37.25 | 10.0 | 9.9–10.0 |
| compact，文件按需读取 | 3.25 | 10.8 | 10.7–11.2 |

实机 Metal 播放器以 24 fps 对该片头循环三次，两个档位各提交 288 帧。playback / compact 的进程 CPU 分别为单核的 3.96% / 15.02%，RSS 为 76.2 / 76.6 MiB，均解码到共享纹理，额外上传 0 字节，采到的 Metal 分配峰值均为 34.98 MiB。GPU 命令分别累计约 21.6 / 22.7 ms。设备级 AGX 计数包含其他进程。该桌面会话未返回有效的显示呈现时间戳，以上帧数按提交计。

## 游戏视频 Bink

原片哈希核对后，另附前次官方工具回读的五段不透明 SDR。Bink 1 和 Bink 2 均试过五个设置。在当前严格画质门槛下，两代各 25 项均未通过。Sintel 自动档 Bink 1 为 0.281 MB、最差 SSIM 0.9766、ΔE00 P95 4.10，Bink 2 为 0.187 MB、0.9660、4.95。历史原生片头播放器的单核 CPU 占比分别为 13.3% 和 12.1%，RSS 为 79.2 和 78.7 MiB。Bink 编码记录含 CrossOver 工具启动的墙钟时间，缺少与本轮同口径的编码 CPU、峰值 RSS。本轮主表使用重新运行的行业编码器数据。[Bink 原片与官方回读](m5-max-bink.json) · [原生播放器数据](m5-max-native-players.json)

## 复测

构建 release 版 `qualix-cli` 和 `qualix-ffi`，准备 FFmpeg、aomenc、Python 科学计算依赖、QuaEngine demo 及已冻结的 Sintel trailer。第一条命令在 macOS 附加硬件编码，其他系统可省略 `--apple-encoders`。质量工具在临时目录生成原片和还原文件。

```sh
python3 tools/activity_study.py --work .local/resources --report .local/cost.json --runs 3 --apple-encoders \
  --cases still overlay pan opening alpha-ui cuts ramp-pq10 ramp-hlg10 sintel --sintel "$SINTEL"
python3 tools/activity_study.py --work .local/opening-size --report .local/native.json --runs 3 --apple-encoders --resource-points --cases opening-native
python3 tools/activity_study.py --work .local/playback-ladder --report .local/playback.json --playback-sweep --runs 3 \
  --cases still overlay pan opening alpha-ui cuts ramp-pq10 ramp-hlg10 sintel opening-native --sintel "$SINTEL"
clang -O2 -fobjc-arc -Wno-deprecated-declarations tools/studies/vt-surfaces.m -framework Foundation -framework AVFoundation \
  -framework VideoToolbox -framework CoreVideo -framework CoreMedia -framework CoreFoundation -o .local/vt-surfaces
python3 tools/activity_study.py --work .local/resources --videotoolbox-from .local/cost.json --vt-surfaces .local/vt-surfaces \
  --cases still overlay pan opening cuts sintel --report .local/hardware-cost.json
python3 tools/measure-uhd.py --cases ui1080 --profiles fast playback compact raw-keys --report .local/1080.json
python3 tools/measure-uhd.py --cases ui4k pan8k --frames 4 --profiles fast playback compact raw-keys --report .local/uhd.json
node tools/studies/wasm-frames.mjs "$WASM" "$CLIP" 3 file
node tools/studies/browser-frames.mjs "$WASM" "$CLIP" "$EXPECTED_RAW" "$PLAYWRIGHT_ENTRY"
```
