<p align="center">
  <a href="https://video.quaengine.com/en/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="assets/brand/readme-dark.png">
      <img src="assets/brand/readme-light.png" width="100%" alt="QuaLix · QLX v7 RGBA, Adaptive VBR/CBR and PQ10 · a jade crystal prism emblem">
    </picture>
  </a>
</p>

<p align="center"><b>Cleanroom game video codec and multi-engine runtime for QuaEngine.</b><br>
Bit-exact lossless RGBA, perceptual VBR, strict CBR, and 10-bit PQ/HLG HDR on a single bounded surface across Web, Native, Cocos, Godot, and Unity.</p>

<p align="center"><a href="https://video.quaengine.com/en/">Live demo</a> · <a href="https://video.quaengine.com/docs/en/typescript/">TypeScript & WASM</a> · <a href="https://video.quaengine.com/docs/en/rust/">Rust & C ABI</a> · <a href="https://video.quaengine.com/docs/en/quack/">Quack bundling</a> · <a href="https://video.quaengine.com/docs/en/benchmarks/">v7 Benchmarks</a> · <a href="CLEANROOM.md">Cleanroom & IP</a> · <a href="README.zh-CN.md">简体中文</a></p>

## Decode & play in TypeScript / Browser

```ts
import { inspectQuaLix, openQuaLix } from '@quajs/qualix'
import { attachQuaLixToVideoElement, QuaLixCanvasPlayer } from '@quajs/qualix/web'

const info = inspectQuaLix(qlxBytes) // zero-WASM 32-byte header inspection
const player = await QuaLixCanvasPlayer.create(canvas, qlxBytes, {
  loop: true,
  pauseWhenHidden: true,
})

// Or drive an existing <video> element with masks/filters & VIDEO_RESULT events:
const handle = await attachQuaLixToVideoElement(videoEl, qlxBytes)
```

`@quajs/qualix` embeds its cleanroom `qualix-ffi` WebAssembly decoder inline, requiring no external `.wasm` fetch configuration in browsers, Dedicated Web Workers (`openReader`), or Node.js (`>= 20`). Use `@quajs/qualix/header` for zero-WASM inspection in constrained runtimes such as QuickJS. See the [TypeScript & WASM guide](https://video.quaengine.com/docs/en/typescript/).

## Embed in Rust or C (`include/qualix.h`)

```rust
use qualix::{DEFAULT_BUDGET, Decoder};
use std::io::Cursor;

pub fn decode_opening(bytes: &[u8]) -> std::io::Result<()> {
    let mut decoder = Decoder::open(Cursor::new(bytes), DEFAULT_BUDGET)?;
    let info = decoder.info();
    let frame = decoder.decode(0)?;
    upload_rgba_rows(frame.pixels, info.width, frame.height, frame.dirty_rows);
    Ok(())
}
```

Playback-only native targets depend on `qualix = { ..., default-features = false }` (`#![forbid(unsafe_code)]`, only `lz4_flex` block decompression). `Decoder::open_into` / `qlx_open_into` also accept a caller-owned GPU pixel buffer (such as an Apple Silicon `MTLBuffer`) so frames reconstruct directly into shared memory without an extra copy. See the [Rust & C ABI guide](https://video.quaengine.com/docs/en/rust/).

## Bundle by default in Quack

```ts
import { defineConfig } from '@quajs/quack'
import { QuaLixPlugin } from '@quajs/qualix/quack'

export default defineConfig({
  source: './assets',
  output: './dist/game.qpk',
  format: 'qpk',
  // Enabled by default for single-track QPK video assets (muxed A/V containers pass through intact):
  qualixVideo: { mode: 'vbr', bitrate: '1.5M', keyInterval: 24 },
  // Or target lossless sprites in specific folders:
  plugins: [new QuaLixPlugin({ mode: 'lossless', paths: ['ui-fx'] })],
})
```

Logical asset names (e.g. `opening/title-motion.mp4`) remain intact unless `rewriteExtension: true` is passed, updating `mimeType` (`video/x-qualix`) and extracted video metadata so Web, Native `wgpu`, Cocos Creator, Godot 4.7, and Unity 6.3 decode QPK slices seamlessly. See [Quack bundling](https://video.quaengine.com/docs/en/quack/) and the [Engine targets guide](https://video.quaengine.com/docs/en/hosts/).

## QLX v7 modes & Apple M5 Max benchmarks

**Single-version rule (`.agents.md`)**: QLX encoders write only version `7` (`51 4C 58 07`); decoders reject any older version cleanly with zero backward-compatibility code.

| Mode / Capability | Format Flag | Key Techniques |
| --- | --- | --- |
| Lossless q0 (UI / Pixel Art) | `--quality 0` | Whole-frame `(dx, dy)` translation, shared materialized keys, LZ4 lanes/diffs + bounded prefix residuals |
| Adaptive Perceptual VBR / Strict CBR | `--vbr` / `--cbr` (`drop_bits = 255`) | Exact straight alpha, bilinear grids (`Tag 5`), piecewise planar (`Tag 9`), `4×4`/`8×8`/`16×16` cosine (`Tag 8`) with causal 2-px OBMC, IBC, `8×8` CCC, CfL, 5-level AQ, deblocking & 5-tap Wiener loop filter |
| 10-bit Wide Gamut HDR | `pq10` / `hlg10` | BT.2020 `R10G10B10A2` with straight 2-bit alpha & Metal `RGBA16Float` EDR reference player |

Measured on Apple M5 Max (`2026-12-02`, 22-source corpus + 7 game captures at `GOP = 24`, single software thread, full logs in [`benchmarks/corpus-v7.md`](benchmarks/corpus-v7.md) & [`benchmarks/game-scenarios-v7.md`](benchmarks/game-scenarios-v7.md)):

| Comparison vs QLX v7 | Same RGB PSNR BD-rate | Same SSIM BD-rate | Notes |
| --- | ---: | ---: | --- |
| **vs AV1 RGB** | **−12.9%** (12 / 22 smaller) | **−11.5%** | Decode **1.02 ms/frame** (1.94× faster), peak RSS **3.82 MiB** vs `28.51 MiB` (7.5× lower) |
| **vs Bink 2 (6–7 games)** | **−52.5%** (6 / 6 comparable; 7 / 7 game win) | **−31.2%** | Wins **7/7** games on PSNR, mean SSIM (incl. Euro Truck 2 `0.8748` vs `0.8723`), VMAF NEG, and ΔE00 P95 |
| **vs H.264 RGB** | **−45.3%** (22 / 22 smaller) | **−42.2%** | Single-frame HRD comparison expands to **−66.9%** PSNR / **−61.2%** SSIM |
| **Strict CBR vs QLX v6 CBR** | **−5.7%** (19 / 22 smaller) | **−6.4%** | All 137 CBR streams hit byte budget exactly (`≤ 1 byte` packet variance) |

## CLI, repository tools & tests

```sh
# CLI encoding / decoding / hardware validation
cargo build --release --locked -p qualix-cli
target/release/qualix encode opening.mp4 opening.qlx --vbr 1.5M
target/release/qualix solidify opening.qlx opening.c opening
target/release/qualix inspect opening.qlx

# Verify Rust, WASM/TypeScript, Python, and svedocs documentation suites
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
pnpm install && pnpm run build:wasm && pnpm test
python3 -m unittest discover -s tools/tests -p 'test_*.py'
pnpm --dir docs install && pnpm --dir docs run build
```

See [CLEANROOM.md](CLEANROOM.md) for cleanroom provenance, [THIRD_PARTY/](THIRD_PARTY/) for third-party notices, [docs/README.md](docs/README.md) for the documentation workflow, and [LICENSE](LICENSE) for Apache-2.0 licensing.
