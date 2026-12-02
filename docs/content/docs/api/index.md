---
title: "API 参考"
navTitle: "API 参考"
description: "QuaLix 完整公开 API 手册：TypeScript/WASM (@quajs/qualix)、纯 Rust Crate (qualix) 与原生 C ABI (include/qualix.h)。"
image: "/brand/qualix.png"
order: 10
---

按语言查阅完整类型、结构体与函数说明：

- [TypeScript / WASM API 参考](/docs/api/typescript)
- [Rust Crate API 参考](/docs/api/rust)
- [C ABI (`include/qualix.h`) API 参考](/docs/api/c-abi)

## 模块入口总览

### TypeScript（`@quajs/qualix`）

| 子路径入口 | 运行环境 | 主要导出 |
| --- | --- | --- |
| `@quajs/qualix` | 浏览器 / Worker / Node | `openQuaLix`、`decodeQuaLixFrame`、`loadQuaLixRuntime`、`getQuaLixRuntimeSync`、`unpackRgb10A2ToRgba8`、`inspectQuaLix`、`isQuaLix` |
| `@quajs/qualix/header` | 纯 JS / QuickJS（零 WASM） | `isQuaLix`、`inspectQuaLix`、`colorCodeToProfile`、`colorProfileToCode`、`QLX_MAGIC`、`QLX_MIME_TYPE` |
| `@quajs/qualix/web` | 浏览器 DOM / Canvas | `QuaLixCanvasPlayer`、`attachQuaLixToVideoElement`、`blitQuaLixFrameToCanvas` |
| `@quajs/qualix/quack` | Node.js 构建管线 | `transcodeVideoBufferToQlx`、`packVideoAssetsWithQuaLix`、`QuaLixPlugin`、`resolveQuaLixCliBinary` |
| `@quajs/qualix/cocos` | Cocos Creator Web | `createQuaLixSpriteTexture` |

### Rust 与 C ABI

| 层级 | 包名 / 头文件 | 核心类型与符号 |
| --- | --- | --- |
| Core Codec | `qualix` | `Decoder`、`Frame`、`MemoryUsage`、`ClipInfo`、`Color`、`RateMode`、`Encoder`、`FORMAT_VERSION`、`DEFAULT_BUDGET` |
| C ABI / FFI | `include/qualix.h` (`qualix_decoder`) | `qlx_probe`、`qlx_open`、`qlx_open_into`、`qlx_open_stream`、`qlx_decode`、`qlx_close`、`QlxInfo`、`QlxFrame` |
