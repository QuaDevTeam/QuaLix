---
title: "Rust 与 C ABI 接入"
description: "在原生桌面、移动端与嵌入式 C/ObjC/C++ 宿主中嵌入 qualix Rust crate 或 include/qualix.h，实现共享画布零拷贝解码。"
image: "/brand/qualix.png"
order: 2
---

核心库 `qualix` 以 `#![deny(unsafe_code)]` Rust 编写，运行时仅依赖纯安全的 `lz4_flex` 块解码接口；热点像素算子提供隔离且与标量参考逐位一致的跨 CPU SIMD 加速（AArch64 NEON、x86_64 运行时动态派发 AVX2/SSE4.1、WebAssembly SIMD128 与安全标量回退），并在原生多核 CPU 上通过零第三方依赖的持久化工作线程池并行执行水平分片、运动补偿与环路滤波（支持环境变量 `QUALIX_THREADS` 指定线程数）。启用默认特性可同时进行无损或自适应编码，原生播放器只需要禁用默认编码特性（`default-features = false`）以保持最低依赖体积。

## Rust 原生解锁与共享画布 (`open_into`)

```rust
use qualix::{DEFAULT_BUDGET, Decoder};
use std::io::Cursor;

let data: &[u8] = include_bytes!("../assets/opening.qlx");
let mut decoder = Decoder::open(Cursor::new(data), DEFAULT_BUDGET)?;
let info = decoder.info();

let frame = decoder.decode(0)?;
upload_texture(frame.pixels, frame.dirty_rows.start, frame.dirty_rows.end);
```

在支持统一内存（Unified Memory）的渲染后端中（如 Apple Silicon 上的 Metal `MTLBuffer`），可以通过 `Decoder::open_into` 把宿主持有的独占可写像素缓冲直接借给解码器作为唯一参考画布，从而彻底省去像素拷贝：

```rust
let mut shared_surface = vec![0u8; info.frame_bytes()?];
let mut decoder = Decoder::open_into(reader, DEFAULT_BUDGET, &mut shared_surface[..])?;
// 每次调用 decode() 前须等待上一帧的 GPU 纹理读取完成
let frame = decoder.decode(target_frame)?;
```

## C ABI（`include/qualix.h`）

`qualix-ffi` 编译产物（`libqualix_decoder.a` / `.dylib` / `.so` / `.dll`）暴露了清晰的所有权与生命周期可控 C 接口，支持直接指向 QPK 等外部容器内的非对齐只读切片：

```c
#include "qualix.h"

QlxInfo info;
QlxDecoder *clip = NULL;
if (qlx_probe(pack_slice, slice_len, &info) == 0 &&
    qlx_open(pack_slice, slice_len, QLX_DEFAULT_BUDGET, &clip, &info) == 0) {
    QlxFrame frame;
    if (qlx_decode(clip, frame_idx, &frame) == 0) {
        upload_rows(frame.pixels, frame.first_row, frame.end_row);
    }
    qlx_close(clip);
}
```

C 侧同样提供了 `qlx_open_into`（借用独占像素表面）和 `qlx_open_stream`（通过 `QlxReadAt` 同步回调按偏移流式读取）。调用方在传入 `qlx_open_stream` 时须注意：工作集预算参数已包含内部 64 KiB 读缓冲。

## macOS 原生 HDR（Metal + EDR）参考播放器

仓库 `examples/metal-player.m` 演示了如何连接 `libqualix_decoder.a` 与 Metal/QuartzCore 输出真实线性 BT.2020 广色域及 HDR EDR：

```sh
cargo build --release --locked -p qualix-ffi
clang -O2 -fobjc-arc -Wno-deprecated-declarations -Iinclude examples/metal-player.m examples/metal/render.m \
  target/release/libqualix_decoder.a -framework Cocoa -framework MetalKit \
  -framework Metal -framework QuartzCore -o qualix-player

./qualix-player --check-hdr
./qualix-player opening.qlx 1
./qualix-player --capture-linear opening.qlx render.rgba16f
```

- **UMA 直采与上传回退**：在支持统一内存且行对齐的设备上，将 `MTLBuffer` 的存储传给 `qlx_open_into`，GPU 纹理视图直接采样同一画布；其他设备或设置 `QLX_METAL_COPY_UPLOAD=1` 时仅上传 `[first_row, end_row)` 脏行。
- **传递函数映射**：`PQ10` 经 EOTF 转为以 100 cd/m² 为单位的扩展线性 BT.2020；`HLG10` 经逆 OETF 转为场景线性并结合 HLG 元数据合成；输出为 `RGBA16Float` 与开启 EDR 的 `CAMetalLayer`。设置 `QLX_TRACE_PRESENTATION=1` 可采集每次实际呈现的单调时间与源帧号。
