---
title: "五大宿主目标与 HDR 呈现"
description: "QuaLix 在 Web/Vue/React/Svelte、Native wgpu/Metal、Cocos Creator、Godot 4.7 与 Unity 6.3 宿主上的集成与跨架构构建方式。"
image: "/brand/qualix.png"
order: 4
---

QuaEngine 负责编排播放、暂停、跳转、循环及 QPK 生命周期；宿主在收到视频资源字节流后检查四字节签名 `51 4C 58 07`（`b"QLX\x07"`），分派到对应解码器，按时钟算出目标帧号 `floor(seconds × fps_num / fps_den)` 并把像素上传到节点纹理，同时维护播放结束事件。

## 五个打包目标

| 打包目标 | 嵌入入口 | 宿主交互细节 |
| --- | --- | --- |
| **Web / Vue / React / Svelte** | `@quajs/qualix` / `@quajs/qualix/web` | 通过 `QuaLixCanvasPlayer` 或 `attachQuaLixToVideoElement` 驱动画布/`<video>`，上传脏行 `[firstRow, endRow)` |
| **Native (`wgpu` / Metal)** | Rust `qualix` crate（`default-features = false`）或 `include/qualix.h` | `VideoBackend` 按需流式解码，支持 `open_into` 共享画布与 Metal `RGBA16Float` HDR EDR |
| **Cocos Creator 3.8+** | `@quajs/qualix/cocos` + Creator 原生 C ABI | Web 通过 `createQuaLixSpriteTexture` 上传 `RGBA8888` 纹理；原生通过 C 静态库解码 |
| **Godot 4.7+** | `bindings/godot` / `QuaLixClip` GDExtension | 持有写时复制 `PackedByteArray` 并更新 `ImageTexture`（完整支持着色器、遮罩与 Alpha） |
| **Unity 6.3** | `bindings/unity`（`QuaLixClip` + `QuaLixTexture` C# P/Invoke） | `GCHandle.Alloc` 钉住包内 `ArraySegment<byte>`，SDR 用 `Texture2D`，`RawImage` 设置 `uvRect = (0, 1, 1, -1)` |

> [!TIP]
> 在 Unity 与 HDR 材质中，`PQ10` 和 `HLG10` 输出 `A2B10G10R10_UNormPack32` 打包的 BT.2020 编码码值，需要由宿主显示材质负责转换与显示映射；SDR 与通用 Web/Creator 宿主使用全范围 `R8G8B8A8`。

## 跨平台构建与暂存（`stage-sdk.py`）

使用仓库自带脚本可将头文件、对应架构静态/动态库、WASM 与第三方声明一键暂存给宿主工程：

```sh
cargo build --locked --release -p qualix-ffi
cargo build --locked --release -p qualix-ffi --target wasm32-unknown-unknown
cargo build --locked --release -p qualix-godot

python3 tools/stage-sdk.py web    .local/export/web    --wasm target/wasm32-unknown-unknown/release/qualix_decoder.wasm
python3 tools/stage-sdk.py native .local/export/native --lib target/release/libqualix_decoder.a
python3 tools/stage-sdk.py cocos  .local/export/cocos  --lib target/release/libqualix_decoder.a --wasm target/wasm32-unknown-unknown/release/qualix_decoder.wasm
python3 tools/stage-sdk.py godot  .local/export/godot  --lib target/release/libqualix_godot.dylib
python3 tools/stage-sdk.py unity  .local/export/unity  --lib target/release/libqualix_decoder.dylib
```

针对 iOS 真机或静态链接环境，可单独导出 staticlib：

```sh
cargo rustc --locked --release -p qualix-ffi --target aarch64-apple-ios --crate-type staticlib
```

## 宿主调用规范与内存核算

- **单画布独占与 GPU 同步**：使用 `qlx_open_into` 或 `Decoder::open_into` 时，必须在确认 GPU 已完成上一帧纹理采样后再调用下一次 `decode()` 或关闭解码器。
- **动态与静态工作集预算**：固定质量与自适应码流共享单张 `width × height × 4` 输出参考画布；`115` 行循环条带运动缓存与 `8×8` 环路元数据及 `5` 抽头维纳行缓存复用同一片暂存内存，流式接口另计 64 KiB 读缓冲。详见 [自适应画面语法](/docs/adaptive-pictures) 中的解码暂存公式。
- **Godot 扩展预注册**：导出到独立 Godot 项目后，运行 `python3 tools/register-godot.py PATH_TO_PROJECT` 将扩展预写入扩展列表，保留项目自有插件。
