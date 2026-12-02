---
title: "CLI 命令参考"
description: "qualix 命令行全部子命令参考：encode、encode-raw、decode、inspect、bench、quality、synth、solidify 与 pack10/unpack10。"
image: "/brand/qualix.png"
order: 6
---

构建命令行工具：`cargo build --release --locked -p qualix-cli`，生成的可执行文件位于 `target/release/qualix`。为防止覆盖已有资产，所有文件输出目的地均须为尚不存在的新路径（文件先写入同目录临时文件 `.qualix-*.partial`，校验通过后再原子发布）；在 `decode` 时指定 `-` 可直接流式输出到 `stdout`。

## 子命令总览

| 命令 | 语法与核心参数 | 说明 |
| --- | --- | --- |
| `encode` | `qualix encode INPUT OUT.qlx [--vbr RATE \| --cbr RATE \| --quality 0..4\|perceptual] [--profile compact\|dense\|fast\|playback\|raw-keys] [--key-interval N]` | 导入任意媒体或原始流并编码为 QLX v7，可选 `--fps`、`--stream`、`--field-order` 与输入色彩标记 |
| `encode-raw` | `qualix encode-raw RAW OUT.qlx W H FPS COLOR [--vbr RATE \| --cbr RATE \| --quality LEVEL] [--key-interval N] [--profile NAME]` | 从紧密排列的 `RGBA8` / 小端 `R10G10B10A2` 文件直接编码；`COLOR` 取 `srgb8`、`pq10` 或 `hlg10` |
| `decode` | `qualix decode IN.qlx OUT.raw\|- [gbrap10le]` | 解码整条 QLX v7 流；10-bit 片段可附加 `gbrap10le` 导出 10-bit 平面序列 |
| `inspect` | `qualix inspect IN.qlx` | 校验头部并打印 `ClipInfo` 与打开时解码器堆内存占用 |
| `bench` | `qualix bench IN.qlx [PASSES]` | 独立测量打开耗时、首帧、逐帧 P50/P95/P99/max、超限次数与 128 次固定种子跳转 P95（无纹理上传） |
| `quality` | `qualix quality REF.raw DEC.raw COLOR` | 计算逐像素 PSNR、RGB/Alpha 最大码值误差与逐帧一致率 |
| `synth` | `qualix synth OUT.raw W H FRAMES COLOR ui\|pan\|particles\|cuts` | 生成确定性程序化 UI/平移/粒子/硬切测试原片 |
| `solidify` | `qualix solidify IN.qlx OUT.c SYMBOL` | 生成可编译链接进原生二进制的只读 `qlx_asset_<SYMBOL>[]` C 常量数组与长度 |
| `pack10` / `unpack10` | `qualix pack10\|unpack10 IN OUT W H gbrp10le\|gbrap10le` | 在 `gbrp10le`/`gbrap10le` 平面与打包 `R10G10B10A2` 像素间互转 |

## 速率控制与选档 JSON 输出

运行 `--vbr`、`--cbr` 或 `--quality perceptual` 时，CLI 会在成功后向 `stdout` 输出结构化 JSON，供构建脚本记录实测体积与帧类型分布：

```json
{
  "mode": "vbr",
  "target_bps": 700000,
  "actual_bps": 699680.0,
  "bytes": 349840,
  "picture_bytes": 349008,
  "padding_bytes": 0,
  "framing_bytes": 832,
  "min_packet_bytes": 126,
  "max_packet_bytes": 16946,
  "frames": 96,
  "exact_frames": 0,
  "grid_frames": 0,
  "cosine_frames": 93,
  "region_frames": 0,
  "held_frames": 0,
  "fixed_lossless_stream": false,
  "profile": "fast"
}
```
