---
title: "v7 Benchmarks & quality"
description: "QLX v7 M5 Max evaluation across 22 corpus clips, 7/7 game wins over Bink 2, 13 extended scenarios, decode latency/RSS, and full-reference playback quality methodology."
image: "/brand/qualix.png"
order: 9
---

Results below were recorded on Apple M5 Max (`2026-12-02`) using frozen `target/release/qualix` (`SHA-256 = 40e6ecfde2d979c4e215211560489fd2afbc46d7883e7849440c7d5b5ed5af8b`). All codecs ingest identical normalized RGBA8 / R10G10B10A2 frames with fixed `GOP = 24` and single-threaded software decode.

## 22-source corpus BD-rate summary (negative = smaller than reference)

| Reference Codec | Original 16 (PSNR) | Reserved 6 (PSNR) | Combined (PSNR) | QLX v7 Smaller | Combined (SSIM) |
| --- | ---: | ---: | ---: | ---: | ---: |
| QLX v6 VBR | +0.2% | −0.7% | −0.1% | 13 / 22 | −0.6% |
| QLX v6 Strict CBR | −5.5% | −6.1% | −5.7% | 19 / 22 | −6.4% |
| **AV1 RGB** | **−17.9%** | +2.0% | **−12.9%** | **12 / 22** | **−11.5%** |
| **Bink 2** | **−45.9%** | **−63.4%** | **−52.5%** | **6 / 6** | **−31.2%** |
| HEVC RGB | −46.6% | −31.9% | −43.0% | 21 / 22 | −41.1% |
| H.264 RGB | −48.7% | −35.0% | −45.3% | 22 / 22 | −42.2% |
| H.264 RGB HRD (1-frame buffer) | −66.6% | −67.8% | −66.9% | 22 / 22 | −61.2% |

- **Speed & memory advantage**: Average software decode CPU time for QLX v7 VBR is **1.02 ms/frame** (`1.00 ms/frame` CBR) — **1.94× faster** than AV1 RGB (`1.97 ms/frame`) — with peak process RSS **3.82 MiB** vs `28.51 MiB` (**7.5× lower memory**).
- **Euro Truck Simulator 2 turnaround & 7/7 Bink 2 sweep**: Across all 7 primary games plus 3 held-out AAA titles (`Fallout 4`, `Rust`, `The Witcher 3`), QLX v7 achieves **−51.5% PSNR / −31.2% SSIM geometric mean BD-rate** vs Bink 2, sweeping all 7 main games on RGB PSNR, mean SSIM (including `euro-truck-640` rising from `0.8659` to **0.8748** vs Bink 2 `0.8723`), VMAF NEG, and worst-frame ΔE00 P95.

## Mid-rate (~1.99 Mb/s) game benchmark vs Bink 2

| Game | QLX v7 Mb/s | v7 PSNR / Bink 2 | v7 SSIM / Bink 2 | v7 VMAF NEG / Bink 2 | v7 ΔE00 P95 / Bink 2 |
| --- | ---: | ---: | ---: | ---: | ---: |
| CS:GO | 1.990 | **29.23** / 28.14 dB | **0.8542** / 0.8392 | **62.11** / 59.85 | **8.32** / 10.56 |
| Dota 2 | 1.989 | **34.53** / 31.31 dB | **0.9136** / 0.9026 | **76.28** / 74.69 | **7.48** / 11.31 |
| Euro Truck 2 | 1.990 | **31.08** / 29.40 dB | **0.8748** / 0.8723 | **70.04** / 69.29 | **6.88** / 9.38 |
| Hearthstone | 1.943 | **52.48** / 33.74 dB | **0.9982** / 0.9733 | **96.65** / 90.39 | **1.14** / 11.35 |
| Minecraft | 1.989 | **30.01** / 28.08 dB | **0.8340** / 0.8211 | **63.71** / 58.40 | **11.73** / 13.95 |
| StarCraft | 1.960 | **46.49** / 37.04 dB | **0.9913** / 0.9539 | **92.79** / 86.73 | **2.82** / 7.53 |
| GTA V | 1.990 | **36.64** / 35.15 dB | **0.9219** / 0.9115 | **78.72** / 75.82 | **6.35** / 6.84 |

## Playback quality & perceptual validation gates

Both `tools/compare.py` and `tools/playback_quality.py` composite straight-alpha textures linearly over black and reference white mattes (100 cd/m² SDR, 203 cd/m² HLG HDR) before scoring:

| Metric / Check | Threshold & Definition |
| --- | --- |
| **Lossless verification** | Per-frame SHA-256 pixel equality including straight alpha |
| **Structure & model score** | Native-resolution SSIM & `vmaf_v0.6.1neg` (1080p BT.1886 display model) |
| **Chromatic error** | SDR D65 CIELAB `CIEDE2000` (`--quality perceptual` gate: CIE76 ΔE*ab ≤ 2.0); HDR BT.2124 `ΔEITP ≤ 1.0` |
| **Ramp banding & local flicker** | Preserves monotonic 16-step unit RGB gradients and bounds 16×16 static-region flicker RMS (≤ 0.01 L*/100 SDR, ≤ 1/720 I HDR) |

Raw CSV tables, Metal `--capture-linear` verification, and AAA blind-test breakdowns are archived in the repository's `benchmarks/` directory ([corpus-v7.md](https://github.com/QuaDevTeam/QuaLix/blob/main/benchmarks/corpus-v7.md) · [game-scenarios-v7.md](https://github.com/QuaDevTeam/QuaLix/blob/main/benchmarks/game-scenarios-v7.md)).
