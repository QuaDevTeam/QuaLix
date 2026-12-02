# 色彩一致性与有损母版

2026-11-30 在 Apple M5 Max 上，以同一份打包原片、相同帧率和 24 帧关键帧间隔比较三种输出。第一组由改动前留存的 CLI 产生 `compact q0`，第二组为 `dense q0`，第三组让 `perceptual` 在相同的 `dense` 搜索下自动选择。每个文件均用当前和留存的解码器核对完整输出，两个无损组另与原始像素逐位比较。压缩比例使用整文件字节，包含头部与索引。[大小、选档、时间与画质数据](m5-max-colour-mastering.json)

## 游戏素材

| 素材 | compact 无损，字节 | dense 无损，字节 | 自动档，字节 | 最终 q | 无损搜索节省 | 有损相对 dense 再节省 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| QuaEngine 运动 QA，72 帧 | 5,255,561 | 5,082,129 | 4,721,860 | 1 | 3.30% | 7.09% |
| QuaEngine 正式片头，96 帧 | 81,837,140 | 79,807,539 | 73,082,575 | 1 | 2.48% | 8.43% |
| 透明 UI，72 帧 | 1,460,773 | 1,262,317 | 1,050,178 | 1 | 13.59% | 16.81% |
| Sintel 暗场淡入，72 帧 | 23,121,405 | 22,509,366 | 22,509,366 | 0 | 2.65% | 0% |
| Sintel 第 744 至 815 帧，新保留段 | 15,203,574 | 14,462,818 | 14,462,818 | 0 | 4.87% | 0% |

片头相对原 `compact` 无损文件共缩小 10.70%，UI 共缩小 28.11%。所有选中档的 alpha 误差均为 0。Sintel 两段素材分别在第 4 和第 25 帧检出 q1 暗场偏移，此处从 1 开始计数。独立 SDR 中灰渐变用例也选择 q0，q1 在第一帧就合并了可见的渐变台阶。没有压缩增益的用例也保留在报告中。[Blender 素材署名与许可](https://durian.blender.org/sharing/)

独立复测用源分辨率的 SSIM 和 D65 CIEDE2000。表中 SSIM 取任一帧、任一底色的最低值。色差 P95 先在每帧的全部像素求分位数，再取所有帧和底色中的最大值。两条不透明游戏视频另测 VMAF NEG 的 1080p / 3H 条件，每帧与该原片的自比分配对。

| 素材 | 最差帧 SSIM | ΔE00 最差帧 P95 | ΔE00 单像素峰值 | VMAF P05 | 与原片自比的最大单帧 VMAF 降幅 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 运动 QA q1 | 0.999877 | 0.237 | 0.972 | 100.00 | 1.01 |
| 正式片头 q1 | 0.998618 | 0.668 | 1.191 | 96.18 | 1.29 |
| 透明 UI q1 | 0.998396 | 0.478 | 0.954 | 不适用 | 不适用 |

原片自比的片头 VMAF P05 为 97.45。原片与自动档逐帧配对可以区分素材本身的模型分数和压缩损失。透明 UI 使用黑白两底的色差、结构和时间误差。项目有损门槛、观看条件与可复核的输入参数已记入方法文档。[画质方法](../docs/playback-quality.md) · [CIEDE2000 参考](https://hajim.rochester.edu/ece/sites/gsharma/ciede2000/)

## HDR 与颜色

| 十位诊断素材 | dense 无损，字节 | 自动档，字节 | q | 黑白底最大 ΔEITP |
| --- | ---: | ---: | ---: | ---: |
| 运动彩色渐变、发光层和 alpha，PQ / HLG 各一份 | 100,900 | 100,900 | 0 | 0 |
| 中灰逐通道单码抖动，PQ | 373,365 | 373,365 | 0 | 0 |
| 同一份中灰逐通道抖动，HLG | 373,365 | 12,282 | 1 | 0.418 |
| 中灰稀疏的中性单码抖动，PQ | 132,256 | 12,282 | 1 | 0.704 |

后两条专门构造了可消除的低位抖动，用来验证 PQ 和 HLG 都能实际选择有损。中灰逐通道抖动使用完全相同的打包像素，只更改 HDR 传递函数，PQ 的逐帧色差 RMS 越界，HLG 则通过。两条运动彩色渐变从上一版无损的 105,577 字节减至 100,900 字节，同时逐位保留十位原片。HDR 评测采用 BT.2124，HLG 参照 1000 cd/m² 显示和 γ=1.2。[ITU-R BT.2124](https://www.itu.int/rec/R-REC-BT.2124)

色彩回归含 **152 组独立数值参考**，覆盖 D65 白、RGB 原色与间色、sRGB 分段点、PQ 近黑与高光、HLG 分段点、混合颜色和透明度。另用三帧交错图逐一覆盖 SDR 每通道 256 码和全部 256 级 alpha、HDR 每通道 1024 码和全部四级 alpha，检查十位 GBR(A) 导入与输出。交换红蓝、误扩展限幅范围、跳过传递函数、在信号码值域合成，以及 PQ/HLG 错标均被检出。[数值表](../tools/tests/colour-vectors.csv) · [整链路结果](m5-max-colour-conformance.json)

在旧 SDK 的 WASM 上核对了三种格式的字节、颜色标记和跨键跳转。正式片头自动档的 96 帧也通过旧 WASM 逐字节解码。五个 Quack 目标分别通过同一新码流的 QPK 成员校验，PQ 有损样片经 C 固实化与静态链接后，全片像素散列与 CLI 一致。Metal 实际着色器在两种底色上输出 RGBA16Float，并读取窗口 CAMetalLayer 的实际色域与 EDR 配置。采样时屏幕 headroom 为 1，实际呈现回调为 0。这里的画面数据覆盖解码与合成前着色器输出，物理屏幕亮度仍待实测。[Metal 母版全片回读](m5-max-colour-render.json)

## 成本与观看验收

正式片头的离线编码分别耗时 4.55 秒、29.59 秒和 61.11 秒。五遍顺序解码的单帧 P99 分别为 0.745、0.718 和 0.703 ms。透明 UI 的自动档 P99 为 0.211 ms，原无损档为 0.159 ms。表中大小由文件精确计数，这些时间来自本机单次编码和指定次数的解码，适用范围为本次素材与设备。

在 Metal 上回读全部 96 帧后，片头自动档的双底色最差 SSIM 为 0.998617，ΔE00 最差帧 P95 为 0.669。独立启动参考播放器时，它在 4.04 秒内提交 96 帧，进程 CPU 为单核的 6.88%，峰值 RSS 为 76.23 MiB，GPU 命令累计 11.96 ms，Metal 设备已分配内存的采样峰值为 34.98 MiB。此时整机 AGX 利用率样本均值为 2.79%，其中包含其他进程和系统合成器。核心计时、进程内存与设备采样可分别在原始结果中核对。[着色器画质与播放器资源](m5-max-colour-render.json)

高密度搜索、全参考颜色比较和选档都在离线端运行。解码继续复用四字节每像素的一张画布，并按块申请至多 32 KiB 暂存。4K PQ 与 8K HLG 分别用四帧走完整条新编码路径，并各顺序解码五遍。两段均选择无损，相对原无损组分别缩小 13.05% 和 7.62%。画布分别为 31.64 和 126.56 MiB，流式读取缓冲另占 64 KiB。两段均有 5/20 个采样超过约 8.33 ms 的帧预算，P99 分别为 9.43 和 40.23 ms。较长序列的快速关键帧结果另有记录。[本轮 UHD 与内存数据](m5-max-colour-uhd.json) · [既有快速关键帧对照](motion-quality.md)

观看测试已为 SDR 和 HDR 分别制作随机顺序的 DCR 试次，包含隐藏原片、自动选档与固定 q4 对照。SDR 五段、HDR 四段，每组准备 24 份空表。本轮完成评分的人数为 0。感知门槛和客观数据用于选档，实际人眼等效性仍需对应设备、观看距离和游戏合成背景上的盲评。[主观观看流程](../docs/playback-quality.md#主观观看) · [ITU-T P.910](https://www.itu.int/rec/T-REC-P.910/en)

## 复现

使用新的工作目录与报告路径。现行工具用同一构建的 `compact` 档作为内部对照。Sintel 文件和两份 QuaEngine 原始视频均核对散列。色彩向量可独立重新生成并与仓库 CSV 做字节比较。

```sh
cargo build --release --locked
uv run tools/tests/make_colour_vectors.py | cmp - tools/tests/colour-vectors.csv
uv run tools/colour_conformance.py --report colours.json
uv run tools/colour_study.py --sintel sintel-trailer.mp4 --vmaf --work .local/repro-masters --report masters.json
uv run tools/colour_study.py --cases ui4k-pq10 pan8k-hlg10 --work .local/repro-uhd --report uhd.json
```

在有 Metal 的 macOS 上按宿主文档构建播放器后，可以连同旧 SDK 的 WASM 检查整条颜色路径，并复测保留码流的着色器结果。本轮编码器、解码器、绑定、数值向量与评测工具的源码指纹可用 `shasum -a 256 -c benchmarks/colour-source-sha256.txt` 核对。[源码与协议指纹](colour-source-sha256.txt)

```sh
uv run tools/colour_conformance.py --wasm path/to/qualix_decoder.wasm --player ./qualix-player --layer --report gpu-colours.json
uv run tools/colour_study.py --render-from masters.json --work .local/repro-masters --player ./qualix-player --cases ui sparse-pq10 midtone-hlg10 opening --report rendered.json
```
