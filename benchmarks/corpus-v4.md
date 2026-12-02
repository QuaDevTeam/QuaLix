# QuaLix 实验构建 4 在 16 个独立片源上的压缩效率

在 5 款游戏、6 段实拍、2 部动画和 3 段桌面录屏上，达到相同 RGB PSNR 时，QuaLix VBR 相对 H.264 RGB 的文件几何平均小 7.5%，相对 AV1 RGB 大 58.6%。相对四种常用 4:2:0 发布配置，全部 16 个片源都需要更多字节。2026-12-01 在 Apple M5 Max 本地重新构建实验构建 4 并完成测量。上次的游戏片头和 Sintel 另作重放控制，两次重编码的完整码流和解码像素均与上次的 SHA-256 相同。下列 16 个片源均为本轮新引入的素材。[逐点 CSV](corpus-v4-points.csv) · [原片指纹、完整码率曲线与解码成本](m5-max-corpus-v4.json)

## 相同画质需要多少字节

每个百分比表示达到相同画质时，QuaLix 相对该对照的完整文件大小变化。负值表示节省字节。每个片源先单独计算 BD-rate，再给每个片源相同权重，对字节倍率取几何平均。右列用 RGB SSIM 重新计算，检查排名对指标的敏感度。

| 对照配置 | 同 PSNR 的文件差 | QuaLix 较小 / 可比片源 | 同 SSIM 的文件差 |
| --- | ---: | ---: | ---: |
| H.264 RGB，前向预测 | −7.5% | 10 / 16 | −1.7% |
| HEVC RGB，前向预测 | +4.4% | 9 / 16 | +10.9% |
| VP9 RGB，前向预测 | +11.0% | 7 / 15 | +18.3% |
| AV1 RGB，前向预测 | +58.6% | 1 / 16 | +65.5% |
| H.264 4:2:0 | +78.7% | 0 / 16 | +126.2% |
| HEVC 4:2:0 | +94.3% | 0 / 16 | +145.1% |
| VP9 4:2:0 | +77.3% | 0 / 16 | +113.5% |
| AV1 4:2:0 | +118.9% | 0 / 16 | +178.0% |

RGB 对照保留全部色度、关闭后向预测。4:2:0 对照使用各编码器的发布配置，允许帧重排。两组都限制关键帧间隔为 24 帧。采样、预测结构、量化和编码实现同时影响差距。这次对照能量化完整配置的差额。VP9 RGB 在 Paint 上的有限 PSNR 共同区间不足 1 dB，SSIM 还少一个 Hearthstone 对照，分别计入 15 和 14 个片源。相对 H.264 RGB 的 10 次小文件中，有 8 次节省超过 5%。

![各片源与四种 RGB、四种 4:2:0 配置的等画质文件大小差](corpus-v4-bitrate.png)

## 每个片源的表现

下表的实际码率与画质取 QuaLix VBR 的中间档，每像素每帧预算 0.36 bit。三个百分比依次取完整有损曲线、完整有损曲线，以及默认无损与五种行业无损编码中最小文件的直接比较。PSNR 为全片 RGB，SSIM 为最低单帧 RGB SSIM。屏幕录制依原片比例缩为 640×430，其余为 640×360。

| 片源 | QuaLix 实际 Mb/s | PSNR dB / 最差帧 SSIM | 相对 H.264 RGB | 相对 AV1 4:2:0 | 无损相对最小行业文件 |
| --- | ---: | ---: | ---: | ---: | ---: |
| CS:GO | 1.991 | 27.68 / 0.7209 | −22.3% | +106.0% | +7.9% |
| Dota 2 | 1.989 | 32.76 / 0.7430 | +37.2% | +100.4% | +14.2% |
| Euro Truck Simulator 2 | 1.989 | 30.06 / 0.8342 | −16.5% | +109.8% | +8.1% |
| Hearthstone | 1.984 | 40.88 / 0.9805 | +82.0% | +91.9% | +0.5% |
| Minecraft | 1.991 | 28.03 / 0.5779 | +19.8% | +82.7% | +9.0% |
| Crowd Run | 1.991 | 23.75 / 0.7456 | −36.8% | +57.6% | +4.5% |
| Ducks Take Off | 1.990 | 23.68 / 0.7430 | −41.8% | +80.9% | +6.4% |
| Four People | 1.989 | 37.95 / 0.9601 | +10.6% | +179.4% | +2.3% |
| Park Joy | 1.991 | 23.22 / 0.6470 | −25.8% | +61.1% | +14.9% |
| Riverbed | 1.990 | 26.55 / 0.7255 | −38.9% | +108.3% | +9.0% |
| Rush Hour | 1.989 | 37.96 / 0.9486 | −2.5% | +107.2% | +6.4% |
| Big Buck Bunny | 1.990 | 41.55 / 0.9807 | +28.9% | +128.1% | −2.0% |
| Elephants Dream | 1.990 | 33.11 / 0.8030 | −17.5% | +147.6% | −35.5% |
| Paint | 0.216 | 逐像素一致 | −29.2% | +97.5% | −50.9% |
| Ubuntu desktop | 0.650 | 逐像素一致 | −2.3% | +103.9% | −18.1% |
| PDF reader | 2.378 | 37.37 / 0.9241 | +11.2% | +625.0% | −10.9% |

把码率曲线换算为具体预算，CS:GO 达到 30 dB 约需 QuaLix 3.52、H.264 RGB 3.76、AV1 RGB 2.00、AV1 4:2:0 1.64 Mb/s。PDF 滚动达到 40 dB 约需 QuaLix 3.28、H.264 RGB 2.26、AV1 RGB 0.85 Mb/s。以上数值均在各自实测区间内插值得到。PDF 对 AV1 4:2:0 的 +625% 对应 28.26–39.34 dB 的共同区间。

六个片源另做了实测字节匹配。取 QuaLix 最差 SSIM 帧，再从同一坐标取三家重建和原片的 240×128 裁片。区域按 QuaLix 的平均绝对 RGB 误差在固定网格上选择，原图和所有裁片保留原尺寸。各对照与 QuaLix 的完整文件字节数相差至多 1.5%。在 CS:GO 的砖墙上，QuaLix 为 27.68 dB，H.264 RGB 为 26.26 dB，AV1 RGB 为 29.98 dB。在 PDF 上三者分别为 37.37、40.64、46.64 dB，细字周围能看到 QuaLix 的彩色误差。所列 PSNR 均为全片值。

对其中五个 16:9 片段，在同一批重建上另测 VMAF v0.6.1 NEG。两路使用相同的 sRGB 转换和双三次缩放，在 1080p、三倍画面高度的观看条件下逐帧评分。下表为各片段平均值。PDF 的画幅不属于这项观看协议。

| 接近 2 Mb/s 的片段 | QuaLix VBR | H.264 RGB | AV1 RGB |
| --- | ---: | ---: | ---: |
| CS:GO | 53.14 | 28.36 | 68.23 |
| Hearthstone | 91.69 | 94.41 | 95.82 |
| Park Joy | 44.33 | 16.55 | 45.84 |
| Four People | 86.22 | 84.34 | 88.31 |
| Big Buck Bunny | 89.51 | 88.37 | 92.18 |

## 游戏实录与 Bink 2

五款游戏还通过本机 CrossOver 调用 RAD 官方编码器和官方解码器各测五档。输入为逐像素核对的 PNG 序列，输出的全部 96 帧转回 RGBA。每个码流按第 24、48、72 帧分别请求单帧，并与官方顺序解码的输出核对。编码请求 24 帧关键帧间隔，实际码率取完整 BK2 文件字节数。这里比较画质与大小，官方 PNG 提取流程的开销单独排除在播放器 CPU/RSS 表之外。[RAD 编码设置](https://www.radgametools.com/binkhcwb.htm)

| 游戏 | 同 RGB PSNR 的 QuaLix 文件差 | 同 RGB SSIM 的 QuaLix 文件差 |
| --- | ---: | ---: |
| CS:GO | +11.3% | +28.5% |
| Dota 2 | −25.7% | +12.0% |
| Euro Truck Simulator 2 | −15.3% | +11.1% |
| Hearthstone | −51.9% | −30.1% |
| Minecraft | −0.1% | +41.6% |
| 五款游戏的几何平均 | −19.6% | +9.6% |

按 PSNR，QuaLix 在 4 / 5 段上文件较小，其中 Minecraft 相差不足 0.2%。改按 SSIM，只有 Hearthstone 仍领先。这两项结果都保留在报告中，游戏整体观看质量的结论仍需要受试者验证。

## 严格 CBR 与默认无损

95 个 QuaLix CBR 点全部命中完整文件的整数流量预算，同一文件内物理帧包长度最多相差 1 字节。下表用相同的 16 个片源改动 H.264 的接收缓冲。单帧结果对缓冲大小很敏感。

| CBR 对照 | QuaLix 同 PSNR 的文件差 | QuaLix 较小的片源 | 同 SSIM 的文件差 |
| --- | ---: | ---: | ---: |
| H.264 RGB，单帧 VBV、前向预测 | −44.1% | 16 / 16 | −34.6% |
| H.264 RGB，1 秒 VBV、前向预测 | +34.1% | 6 / 16 | +55.3% |
| H.264 4:2:0，1 秒 VBV、允许帧重排 | +112.0% | 0 / 16 | +199.3% |

默认无损在 16 段上全部逐字节还原。FFV1、H.264、HEVC、VP9、AV1 的 80 个无损对照也都逐字节还原。QuaLix 在 Paint、Ubuntu、PDF、Elephants Dream、Big Buck Bunny 上取得最小文件，共 5 / 16。相对每段中最小的行业文件，逐片中位数为 QuaLix 大 5.4%。Paint 和 Elephants Dream 的收益较大，等权几何平均为 QuaLix 小 4.2%。全部输入逐帧比较了 8 位 RGB 和 alpha。

## 分辨率与帧率复核

同一片段在更高分辨率上重测了五档 VBR。下表仍按共同 PSNR 区间计算完整文件大小差。三段复测沿用已有题材，单独列示。

| 片源 | 测试尺寸 | 相对 H.264 RGB | 相对 AV1 RGB | 相对 AV1 4:2:0 |
| --- | --- | ---: | ---: | ---: |
| CS:GO | 1920×1080 | −8.4% | +74.3% | +116.3% |
| Four People | 1280×720 | +6.1% | +36.5% | +279.7% |
| PDF reader | 1280×858 | +60.5% | +317.2% | +431.3% |

CS:GO 和 Four People 还各取连续 420 张原片，按原生 60 fps 播放 7 秒，画面为 1280×720，GOP 仍为 24 帧。在 CS:GO 上 QuaLix、H.264 RGB、AV1 RGB 的实际码率分别为 19.91、19.98、20.05 Mb/s，PSNR 为 32.85、33.61、35.58 dB。Four People 对应 19.91、19.70、19.72 Mb/s，PSNR 为 39.85、40.04、40.52 dB。

## 本机软件资源

表中为 16 个片源的中位数。编码按中间目标档计时，包含两遍编码和实际需要的输入转换。解码取各片源最接近 QuaLix 中间档实际字节数的文件，单独串行测三次，统一向管道交付完整 RGBA。CPU 单位为进程毫秒/帧，RSS 为进程峰值 MiB。FFmpeg 的解码进程还包含解封装与像素转换，因此 RSS 表示实际工具链资源。

| 编解码器 | 编码 CPU | 编码 RSS | 解码 CPU | 解码 RSS |
| --- | ---: | ---: | ---: | ---: |
| QuaLix VBR | 113.62 | 31.48 | 1.57 | 3.48 |
| QuaLix CBR | 82.44 | 29.95 | 1.63 | 3.48 |
| H.264 RGB | 14.14 | 82.19 | 1.37 | 23.20 |
| HEVC RGB | 66.57 | 140.37 | 1.71 | 23.25 |
| VP9 RGB | 53.68 | 89.34 | 1.45 | 21.53 |
| AV1 RGB | 90.85 | 47.73 | 1.97 | 26.19 |

在 720p60 CS:GO 的 420 帧上，QuaLix VBR 实际解码平均耗用 7.7 ms CPU/帧，进程峰值 6.4 MiB。此数值衡量单次写出完整 RGBA 的平均开销。此次扩展片源均在 Mac CPU 上运行，移动真机功耗、持续播放温度和观看者盲评仍待测量。

## 素材与复现

5 款游戏来自 Twitch 游戏实录集，6 段实拍来自 Xiph 托管的测试序列。直接按帧范围读取未压缩的 Y4M，并验证每个帧头。两部 Blender 动画使用公开 PNG 序列。3 段桌面素材使用数据集的原始参考录屏，编号为 1、42、77，依次为 Paint、Ubuntu 系统和 PDF 阅读器。选择片源与起始帧早于本轮的编码评分。素材、编码视频与图片裁片均存放在本地测量目录。[游戏与实拍数据集](https://media.xiph.org/video/derf/) · [Blender 逐帧素材](https://media.xiph.org/) · [屏幕内容研究](https://videoprocessing.github.io/screen-content-dataset) · [固定录屏版本](https://huggingface.co/datasets/nickossaf/Screen-Content-Video/tree/3ec6141f8da1f1bbbb4990593f883ed0691b79fd)

主体各取 4 秒、96 帧、24 fps。所有编码器读取同一份归一化 RGBA8，比较基准即这些像素。游戏和实拍来自 4:2:0，显式按限幅 BT.709 转换。桌面源为标注 SMPTE 170M 的限幅 4:4:4。全部使用同一 Lanczos 缩放，保留画面比例。这批独立片源均为不透明 SDR。源字节散列、帧范围、滤镜、工具版本、每一编码和解码散列均在 JSON 中。

每个片源先测 0.09、0.18、0.36、0.72、1.44 bit/像素/帧五档。因 Paint 和 Ubuntu 很快达到精确重建，全部三段桌面录屏统一追加 0.0025 至 0.04 的五个低档。开放编码器均由本机命令行调用。RGB 对照采用 x264 medium、x265 medium、libvpx good/cpu-used 3、libaom cpu-used 6。发布配置采用 H.264 / VP9 八位和 HEVC / AV1 十位 4:2:0，按固定 CRF 梯度编码，AV1 使用 SVT-AV1 preset 6。码率按完整文件计算，含头部和索引。软件解码得到完整 RGBA 后对全部帧评分。主体 1,331 个编码点，加上 105 个高分辨率点、10 个原生 60 fps 点，以及 25 个 Bink 2 游戏点，共 1,471 个结果。不同分辨率或档位均不重复计为独立片源。

RGB PSNR 综合全片三个通道的平方误差。RGB SSIM 用 FFmpeg 的全分辨率三个 RGB 平面计算，曲线用 −10 log₁₀(1−SSIM) 展开接近 1 的分数。本报告的 RGB SSIM 与上次按线性亮度和底色计算的 SSIM 定义不同。等画质码率对有限且非劣的点拟合 PCHIP，对两条曲线重叠区间的对数码率差积分。至少需要四个有效点和 1 dB 共同区间，全程无外推。精确还原单列为无损。数据集中每段只有一个固定片段，平均值对每个题材的采样权重敏感。[ITU 的 BD-rate 评估方法](https://www.itu.int/hub/publication/t-tut-asc-2020-hstp1/)

在含 NumPy、SciPy、scikit-image、Pillow、Matplotlib 的 Python 3.11+ 环境下，安装带 x264、x265、libvpx、SVT-AV1、libvmaf 的 FFmpeg，以及 `aomenc`。以下命令会在本地工作目录缓存素材、码流与逐点结果。[片源与固定帧范围](../tools/studies/corpus_sources.py) · [编码参数](../tools/studies/corpus_encoders.py)

```bash
cargo build --release --locked
work=.local/corpus-v4
python tools/corpus_study.py "$work"
python tools/corpus_study.py "$work" --sources paint ubuntu pdf --levels 5 6 7 8 9
hd=('QLX VBR' 'H.264 RGB' 'HEVC RGB' 'VP9 RGB' 'AV1 RGB' 'H.264 420' 'AV1 420')
python tools/corpus_study.py "$work" --width 1920 --sources csgo --families "${hd[@]}"
python tools/corpus_study.py "$work" --width 1280 --sources four-people pdf --families "${hd[@]}"
python tools/corpus_study.py "$work" --width 1280 --fps 60 --frames 420 --sources csgo four-people \
  --levels 2 --families 'QLX VBR' 'QLX CBR' 'H.264 RGB' 'AV1 RGB' 'H.264 RGB HRD CBR'
python tools/corpus_review.py "$work" visuals
python tools/corpus_review.py "$work" vmaf
python tools/corpus_review.py "$work" reel
python tools/corpus_review.py "$work" isolated
python tools/corpus_report.py "$work" "$work/report"
```

如已安装 RAD Video Tools，可在生成报告前运行 `python tools/corpus_bink.py "$work" "$RAD_EXE"`。CrossOver 的 wine 命令和 bottle 可通过 `--wine` 的 JSON 参数数组指定。六组原尺寸静帧和 24 秒无损动画在工作目录的 `matched/same-size-crops.png` 和 `matched/same-size-motion.webp`。动画逐帧核对 RGB 及帧时长。
