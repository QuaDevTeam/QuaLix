---
title: "Rust Crate API 参考"
description: "纯 Rust 编解码核心库 qualix 的公开符号参考：ClipInfo、Color、Decoder、Frame、MemoryUsage、Encoder 与 RateMode。"
image: "/brand/qualix.png"
order: 12
---

仅用于播放端的原生项目请添加：

```toml
qualix = { version = "0.1.0", default-features = false }
```

## 元数据与常量（`qualix::format`）

- `SIGNATURE: [u8; 3] = *b"QLX"` · `FORMAT_VERSION: u8 = 7` · `ADAPTIVE_QUANTIZATION: u8 = 255` · `MAX_FRAMES: u32 = 1 << 24` · `DEFAULT_BUDGET: usize = 160 * 1024 * 1024`
- `enum Color { Srgb8 = 1, Pq10 = 2, Hlg10 = 3 }`
- `struct ClipInfo`：字段包含 `width`、`height`、`fps_num`、`fps_den`、`frames`、`key_interval`、`color`、`drop_bits`；公开方法 `frame_bytes(self)`、`validate(self)`、`ClipInfo::read(r: &mut impl Read)`。

## 流式与共享画布解码器（`qualix::decode`）

- `Decoder::open(reader: R, budget: usize) -> io::Result<Decoder<R, Vec<u8>>>`（要求 `R: Read + Seek`）— 校验文件头、EOF 索引及工作集预算后分配内部参考画布。
- `Decoder::open_into(reader: R, budget: usize, pixels: &'a mut [u8]) -> io::Result<Decoder<R, &'a mut [u8]>>` — 直接借用宿主持有的 `width × height × 4` 可写画布零拷贝解码。
- `decoder.info(&self) -> ClipInfo` — 返回已验证的文件头。
- `decoder.memory_usage(&self) -> MemoryUsage` — 分别报告 `surface`、`key_index`、`block_scratch` 与总和 `bytes()`。
- `decoder.decode(&mut self, frame: u32) -> io::Result<Frame<'_>>` — 支持顺序解码与任意随机跳转，返回 `Frame { pixels: &[u8], dirty_rows: Range<u32> }`。

## 编码器与码率控制（需开启 `encode` 特性）

- `Encoder::new(writer: W, info: ClipInfo) -> io::Result<Encoder<W>>`（`W: Write`），链式配置搜索档位：`with_raw_keys()`、`with_fast_search()`、`with_playback_search()`、`with_dense_search()`。
- `write_frame(&mut self, pixels: &[u8])` · `finish(self) -> io::Result<W>` · `finish_counted(self) -> io::Result<W>`。
- `encode_bitrate(self, input: &mut R, writer: W, mode: RateMode, bps: u64) -> io::Result<RateReport>` — 执行整片自适应 `RateMode::Vbr` 或严格定包长 `RateMode::Cbr` 编码并产出 `RateReport`。
