---
title: "API reference"
navTitle: "API Reference"
description: "Complete QuaLix API reference across TypeScript/WASM (@quajs/qualix), pure Rust crate (qualix), and C ABI (include/qualix.h)."
image: "/brand/qualix.png"
order: 10
---

Select an API reference by language:

- [TypeScript / WASM API](/docs/en/api/typescript)
- [Rust Crate API](/docs/en/api/rust)
- [C ABI (`include/qualix.h`) API](/docs/en/api/c-abi)

## Entry point overview

### TypeScript (`@quajs/qualix`)

| Subpath | Runtime | Primary Exports |
| --- | --- | --- |
| `@quajs/qualix` | Browser / Worker / Node | `openQuaLix`, `decodeQuaLixFrame`, `loadQuaLixRuntime`, `getQuaLixRuntimeSync`, `unpackRgb10A2ToRgba8`, `inspectQuaLix`, `isQuaLix` |
| `@quajs/qualix/header` | Pure JS / QuickJS (Zero WASM) | `isQuaLix`, `inspectQuaLix`, `colorCodeToProfile`, `colorProfileToCode`, `QLX_MAGIC`, `QLX_MIME_TYPE` |
| `@quajs/qualix/web` | Browser DOM / Canvas | `QuaLixCanvasPlayer`, `attachQuaLixToVideoElement`, `blitQuaLixFrameToCanvas` |
| `@quajs/qualix/quack` | Node.js Build Pipeline | `transcodeVideoBufferToQlx`, `packVideoAssetsWithQuaLix`, `QuaLixPlugin`, `resolveQuaLixCliBinary` |
| `@quajs/qualix/cocos` | Cocos Creator Web | `createQuaLixSpriteTexture` |

### Rust & C ABI

| Layer | Crate / Header | Primary Symbols |
| --- | --- | --- |
| Core Codec | `qualix` | `Decoder`, `Frame`, `MemoryUsage`, `ClipInfo`, `Color`, `RateMode`, `Encoder`, `FORMAT_VERSION`, `DEFAULT_BUDGET` |
| C ABI / FFI | `include/qualix.h` (`qualix_decoder`) | `qlx_probe`, `qlx_open`, `qlx_open_into`, `qlx_open_stream`, `qlx_decode`, `qlx_close`, `QlxInfo`, `QlxFrame` |
