---
title: "视频素材导入与色彩管线"
description: "通过 qualix encode 将 MP4/MOV/WebM/MKV、VFR、隔行与 HDR10 母版转为单轨固定帧率 QLX v7，并可构建自带 FFmpeg 的离线导入包。"
image: "/brand/qualix.png"
order: 5
---

离线打包机可将常见封装或原始像素直接交给 `qualix encode`。标准 CLI 会从 `PATH` 调用已安装的 `ffprobe` 与 `ffmpeg`（已验证 9.0.2），而通过 `tools/bundle-importer.py` 生成的自包含离线包则内置可执行文件旁 `media-tools/` 目录下的 FFmpeg 9.1 与 ffprobe。

## 常用导入命令与码控选择

```sh
# 1. 默认逐比特无损导出（适合透明 UI 动效与像素艺术）
qualix encode opening.mp4 opening.qlx

# 2. 自动感知选档并输出详细测量报告 JSON
qualix encode cutscene.mov cutscene.qlx --quality perceptual --profile dense > selection.json

# 3. 镜头自适应 VBR（Quack 默认游戏片头与过场策略）
qualix encode opening.mp4 opening-vbr.qlx --vbr 2.5M

# 4. 严格恒定码率 CBR（恒定物理包步长与读取带宽预算）
qualix encode capture.mov capture-cbr.qlx --cbr 800k --key-interval 24

# 5. 指定全局轨号、有理帧率、场序与色彩标记
qualix encode pal.mpg pal.qlx --stream 2 --fps 60000/1001 \
  --field-order tff --input-matrix bt470bg --input-primaries bt470bg --input-transfer bt709 --input-range limited
```

码率支持十进制前缀，`800k` 表示 `800,000 bit/s`，`2.5M` 表示 `2,500,000 bit/s`；`--quality`、`--vbr` 与 `--cbr` 三选一。当整份无损码流本身已能装入 VBR 预算时，VBR 会自动保持逐字节无损。

## 时间线与画幅处理

默认自动选择容器主视频轨（自动跳过封面图），可用 `--stream` 手动覆盖 ffprobe 流序号。声轨与字幕交由宿主管理。

| 输入特征 | 归一化输出行为 |
| --- | --- |
| **固定帧率** | 完整保留原始序列与有理分数（含 `24000/1001`、`30000/1001`、`120000/1001`）；容器舍入时可用 `--fps` 纠正 |
| **可变帧率或覆盖 `--fps`** | 从首个 PTS 沿目标 CFR 网格采样并保留最后一帧显示区间 |
| **隔行与混合场** | 按场标记使用 `bwdif` 去隔行；25i 转 50p、30000/1001i 转 60000/1001p，支持 `--field-order progressive\|tff\|bff` |
| **非方形像素与旋转** | 先展平到方形显示宽高比，再应用显示旋转与镜像；任意角旋转保留透明边 |
| **已有 QLX 源片** | 直接重读既有像素与颜色，支持重采样、`--key-interval` 调整或按目标码率重编 |

## 色彩管理与 Straight Alpha

- **SDR 输出**：全范围 sRGB `R8G8B8A8`。若输入为 BT.709 原色与 BT.709/SMPTE 170M 传递函数，导入器经 `lutrgb` 先还原线性光再按精确 sRGB 曲线重新编码。
- **HDR10 输出（`PQ10` / `HLG10`）**：保持原传递函数并输出全范围 BT.2020 `R10G10B10A2`（RGB 每通道 1024 个码值，2-bit 直通 Alpha 四级量化）。
- **缺失标记推断**：未标记 RGB 默认全范围 sRGB；未标记 YUV 默认限幅，SD 按 BT.601、HD 按 BT.709；由 PQ/HLG 自动推断 BT.2020 原色。可用 `--input-range`、`--input-matrix`、`--input-primaries` 与 `--input-transfer` 显式覆盖（例如线性 Display P3：`--input-primaries smpte432 --input-transfer linear`）。
- **Straight Alpha**：QLX 固定保存非预乘 Alpha，导入器自动还原已标记的预乘透明通道，未标记素材可传 `--input-alpha premultiplied`；带透明通道的 WebM 使用 `libvpx` 解码。

## 原始像素与自包含离线导入包

无容器头的采集流可通过 `--raw PIXEL_FORMAT WIDTHxHEIGHT INPUT_FPS` 直接馈入（如 `p010le`、`nv12`、`yuv420p`），或用 `pack10` / `encode-raw` 直接处理紧密排列的 RGBA8 / `R10G10B10A2`：

```sh
qualix encode capture.p010 capture.qlx --raw p010le 3840x2160 60000/1001 \
  --input-transfer smpte2084 --input-matrix bt2020nc --input-primaries bt2020 --input-range limited

qualix pack10 frames.gbrap10le frames.raw 3840 2160 gbrap10le
qualix encode-raw frames.raw hdr.qlx 3840 2160 120 pq10 30 0 dense
```

构建不依赖系统 FFmpeg、自带 LGPL 2.1+ FFmpeg 9.1（含 `dav1d`、`libvpx`、`zlib`、禁用 GPL/nonfree 及完整源码存档）的跨主机独立导入 zip 包：

```sh
python3 tools/bundle-importer.py
python3 tools/bundle-importer.py --target x86_64-pc-windows-gnu
```

回归测试验证：`python3 -m unittest discover -s tools/tests -p 'test_media*.py' -v`。
