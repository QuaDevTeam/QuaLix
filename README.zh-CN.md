<p align="center">
  <a href="https://video.quaengine.com/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="assets/brand/readme-dark.png">
      <img src="assets/brand/readme-light.png" width="100%" alt="QuaLix · QLX v7 RGBA、自适应 VBR/CBR 与 PQ10 · 翡翠八角棱镜徽标">
    </picture>
  </a>
</p>

<p align="center"><b>面向 QuaEngine 的 Cleanroom 游戏视频编解码器与多引擎播放运行时。</b><br>
在有界单画布内同时提供逐位无损 RGBA、自适应 VBR、严格 CBR 与 10-bit PQ/HLG HDR，覆盖 Web、Native、Cocos、Godot 与 Unity。</p>

<p align="center"><a href="https://video.quaengine.com/">在线演示</a> · <a href="https://video.quaengine.com/docs/typescript/">TypeScript 与 WASM</a> · <a href="https://video.quaengine.com/docs/rust/">Rust 与 C ABI</a> · <a href="https://video.quaengine.com/docs/quack/">Quack 打包</a> · <a href="https://video.quaengine.com/docs/benchmarks/">v7 性能实测</a> · <a href="CLEANROOM.md">Cleanroom 说明</a> · <a href="README.md">English</a></p>

## 在 TypeScript 与浏览器中解码播放

```ts
import { inspectQuaLix, openQuaLix } from '@quajs/qualix'
import { attachQuaLixToVideoElement, QuaLixCanvasPlayer } from '@quajs/qualix/web'

const info = inspectQuaLix(qlxBytes) // 零 WASM 快速解析 32 字节文件头
const player = await QuaLixCanvasPlayer.create(canvas, qlxBytes, {
  loop: true,
  pauseWhenHidden: true,
})

// 或将 QLX 解码直接挂载到现有 <video> DOM 节点（支持遮罩、滤镜与结束事件）：
const handle = await attachQuaLixToVideoElement(videoEl, qlxBytes)
```

`@quajs/qualix` 内嵌纯 Rust 编译的 WebAssembly 解码器（`qualix_decoder.wasm`），无需额外配置 `.wasm` 静态路由；支持浏览器、Dedicated Web Worker（按成员偏移流式读取 `openReader`）与 Node.js（`>= 20`），`@quajs/qualix/header` 可在 QuickJS 等轻量环境执行零 WASM 头探测。详见 [TypeScript 与 WASM 接入指南](https://video.quaengine.com/docs/typescript/)。

## 在 Rust 与 C ABI（`include/qualix.h`）中嵌入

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

仅用于播放端的原生项目只需引入 `qualix = { ..., default-features = false }`（`#![forbid(unsafe_code)]`，仅依赖 `lz4_flex` 安全块解码）。传入 `Decoder::open_into` 或 `qlx_open_into` 还可把 Apple Silicon `MTLBuffer` 等外部像素画布直接借给解码器零拷贝重建。详见 [Rust 与 C ABI 指南](https://video.quaengine.com/docs/rust/)。

## 默认接入 Quack 构建管线

```ts
import { defineConfig } from '@quajs/quack'
import { QuaLixPlugin } from '@quajs/qualix/quack'

export default defineConfig({
  source: './assets',
  output: './dist/game.qpk',
  format: 'qpk',
  // QPK 构建默认自动压缩单轨视频（检测到混流音视频时原样直通保护音轨）：
  qualixVideo: { mode: 'vbr', bitrate: '1.5M', keyInterval: 24 },
  // 也可针对特定 UI 动效目录保留无损 q0：
  plugins: [new QuaLixPlugin({ mode: 'lossless', paths: ['ui-fx'] })],
})
```

默认保持原始逻辑资源路径（如 `opening/title-motion.mp4`）不变，同时更新 `mimeType: 'video/x-qualix'` 与元数据，使 Web/Vue/React/Svelte、Native `wgpu`、Cocos Creator、Godot 4.7 与 Unity 6.3 无需改写游戏剧本路径即可直接使用。详见 [Quack 与 QPK 集成](https://video.quaengine.com/docs/quack/) 与 [五大宿主指南](https://video.quaengine.com/docs/hosts/)。

## QLX v7 核心特性与 Apple M5 Max 实测表现

**单版本策略（[`.agents.md`](.agents.md)）**：全库仅生成并解码版本 `7`（`51 4C 58 07`），不保留任何旧版本回退路径或兼容开关。

| 编码模式 | CLI 标志 | 核心技术构成 |
| --- | --- | --- |
| 无损 q0（UI / 像素风） | `--quality 0` | 整帧重叠平移、组间共享具体化关键帧、LZ4 通道分层/差分与有界规范前缀码残差 |
| 自适应 VBR / 严格 CBR | `--vbr` / `--cbr`（`drop_bits = 255`） | 精确 Straight Alpha、双线性网格（Tag 5）、分段平面（Tag 9）、`4×4`/`8×8`/`16×16` 余弦变换（Tag 8）配 2px 因果 OBMC、IBC、`8×8` CCC、CfL、5 档 AQ、去块与对称 5 抽头维纳滤波 |
| 10-bit 广色域 HDR | `pq10` / `hlg10` | BT.2020 `R10G10B10A2`（含 2-bit Straight Alpha）与 macOS Metal `RGBA16Float` EDR 参考播放器 |

2026-12-02 Apple M5 Max 实测汇总（22 段主语料 + 7 款游戏录屏，`GOP = 24`、单线程软件解码；完整数据见 [`benchmarks/corpus-v7.md`](benchmarks/corpus-v7.md) 与 [`benchmarks/game-scenarios-v7.md`](benchmarks/game-scenarios-v7.md)）：

| 对比基准 | 同 RGB PSNR 码率差 | 同 SSIM 码率差 | 实测摘要 |
| --- | ---: | ---: | --- |
| **vs AV1 RGB** | **−12.9%**（12 / 22 胜出） | **−11.5%** | 均值解码 CPU 仅 **1.02 ms/帧**（快 **1.94×**），峰值 RSS **3.82 MiB** 对 `28.51 MiB`（低 **7.5×**） |
| **vs Bink 2（6–7 款游戏）** | **−52.5%**（可比 6/6；7 款全面优势） | **−31.2%** | 主语料七款游戏 PSNR、均值 SSIM（含《欧卡 2》`0.8748` vs `0.8723`）、VMAF NEG、ΔE00 P95 **7/7 全胜** |
| **vs H.264 RGB** | **−45.3%**（22 / 22 胜出） | **−42.2%** | 单帧 HRD 严格对比进一步扩至 **−66.9%** PSNR / **−61.2%** SSIM |
| **严格 CBR vs QLX v6 CBR** | **−5.7%**（19 / 22 胜出） | **−6.4%** | 全部 137 条 CBR 码流精确贴合总字节预算，物理包长差 ≤ 1 字节 |

## CLI、工具链与完整校验

```sh
# 命令行编码、导出 C 固实常量与检查
cargo build --release --locked -p qualix-cli
target/release/qualix encode opening.mp4 opening.qlx --vbr 1.5M
target/release/qualix solidify opening.qlx opening.c opening
target/release/qualix inspect opening.qlx

# 运行 Rust、WASM/TypeScript、Python 与 svedocs 文档站验证
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
pnpm install && pnpm run build:wasm && pnpm test
python3 -m unittest discover -s tools/tests -p 'test_*.py'
pnpm --dir docs install && pnpm --dir docs run build
```

Cleanroom 工程来源见 [CLEANROOM.md](CLEANROOM.md)，第三方依赖声明见 [THIRD_PARTY/](THIRD_PARTY/)，文档站开发与部署流程见 [docs/README.md](docs/README.md)，开源许可协议为 [Apache 2.0](LICENSE)。
