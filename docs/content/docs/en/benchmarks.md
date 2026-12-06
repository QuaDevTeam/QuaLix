---
title: "Benchmarks & quality"
description: "QLX M5 Max evaluation across 22 corpus clips, 7/7 game wins over Bink 2, 13 extended scenarios, decode latency/RSS, and full-reference playback quality methodology."
image: "/brand/qualix.png"
order: 9
---

Results below were recorded on Apple M5 Max over public and project corpora using identical normalized RGBA8 / R10G10B10A2 inputs and `GOP = 24`.

## Cross-CPU SIMD & horizontal-tile throughput (Apple M5 Max)

Preserving bounded single-surface memory and bit-exact ST/MT determinism (identical encoded and decoded SHA-256 across thread counts), the SIMD + horizontal-tile pipeline achieves:

| Scenario | Tiles | Encode (ST → MT) | Mean Decode (ST → MT) | Decode FPS (MT) | Quality |
| --- | ---: | ---: | ---: | ---: | ---: |
| `euro-truck-640` VBR 2M | 1 | 16.04s → 15.85s | 1.00 ms → **1.02 ms** | ~980 FPS | 31.40 dB |
| `four-people-720p` VBR 4M | 4 | 20.62s → **7.25s** | 2.09 ms → **1.05 ms** | ~952 FPS | 39.00 dB |
| `four-people-720p` Lossless q0 | 4 | 2.24s → **0.68s** | 16.26 ms → **4.77 ms** | ~210 FPS | Bit-exact |
| `pdf-1280` VBR 3M | 4 | 13.84s → **5.97s** | 1.46 ms → **0.72 ms** | ~1,389 FPS | 36.64 dB |
| `csgo-1080p` VBR 8M | 8 | 59.97s → **13.02s** | 7.18 ms → **1.99 ms** | **~503 FPS** | 28.61 dB |
| `csgo-1080p` Lossless q0 | 8 | 6.96s → **1.36s** | 40.53 ms → **5.93 ms** | **~169 FPS** | Bit-exact |
| `uhd-4k` VBR 20M (12f) | 12 | 143.00s → **17.78s** | 14.52 ms → **5.33 ms** | **~188 FPS** | 46.63 dB |
| `uhd-4k` Lossless q0 (12f) | 12 | 0.81s → **0.13s** | 11.70 ms → **1.64 ms** | **~610 FPS** | Bit-exact |

## 22-source corpus BD-rate summary (negative = smaller than reference)

| Reference Codec | Original 16 (PSNR) | Reserved 6 (PSNR) | Combined (PSNR) | QLX Smaller | Combined (SSIM) |
| --- | ---: | ---: | ---: | ---: | ---: |
| Development baseline (VBR) | +0.2% | −0.7% | −0.1% | 13 / 22 | −0.6% |
| Development baseline (strict CBR) | −5.5% | −6.1% | −5.7% | 19 / 22 | −6.4% |
| **AV1 RGB** | **−17.9%** | +2.0% | **−12.9%** | **12 / 22** | **−11.5%** |
| **Bink 2** | **−45.9%** | **−63.4%** | **−52.5%** | **6 / 6** | **−31.2%** |
| HEVC RGB | −46.6% | −31.9% | −43.0% | 21 / 22 | −41.1% |
| H.264 RGB | −48.7% | −35.0% | −45.3% | 22 / 22 | −42.2% |
| H.264 RGB HRD (1-frame buffer) | −66.6% | −67.8% | −66.9% | 22 / 22 | −61.2% |

- **Speed & memory advantage**: Average software decode CPU time for QLX VBR is **1.02 ms/frame** (`1.00 ms/frame` CBR) — **1.94× faster** than AV1 RGB (`1.97 ms/frame`) — with peak process RSS **3.82 MiB** vs `28.51 MiB` (**7.5× lower memory**).
- **Game capture results**: Across all 7 primary games plus 3 held-out AAA titles (`Fallout 4`, `Rust`, `The Witcher 3`), QLX achieves **−51.5% PSNR / −31.2% SSIM geometric mean BD-rate** vs Bink 2, sweeping all 7 main games on RGB PSNR, mean SSIM (including `euro-truck-640` at **0.8748** vs Bink 2 at `0.8723`), VMAF NEG, and worst-frame ΔE00 P95.

## Mid-rate (~1.99 Mb/s) game benchmark vs Bink 2

| Game | QLX Mb/s | QLX PSNR / Bink 2 | QLX SSIM / Bink 2 | QLX VMAF NEG / Bink 2 | QLX ΔE00 P95 / Bink 2 |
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

The [benchmark archive](https://github.com/QuaDevTeam/QuaLix/tree/main/benchmarks) includes the source-by-source measurements, game capture results, and test environment.
