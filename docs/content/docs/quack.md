---
title: "Quack 与 QPK 打包集成"
description: "在 @quajs/quack 构建管线中使用 @quajs/qualix/quack 自动将视频素材编码为 QLX v7，保留逻辑路径并支持 QPK 与 C 固实内嵌。"
image: "/brand/qualix.png"
order: 3
---

`@quajs/qualix/quack` 提供与目标核心完全解耦的 Quack 资产打包插件和批处理接口。在 QuaEngine 打包静态或运行时 QPK 资源包时，默认启用的视频优化管线会把无混流音轨的源视频自动转为 `.qlx` v7 码流。

## 在 Quack 中自动或显式配置

在大多数 QuaEngine 项目中，打包 QPK 时默认就会调用 QuaLix 对 `video/` 资产执行压缩，同时保持原始逻辑路径（如 `opening/title-motion.mp4`），剧本和资源引用无需修改文件名：

```ts
import { defineConfig } from '@quajs/quack'
import { QuaLixPlugin } from '@quajs/qualix/quack'

export default defineConfig({
  source: './assets',
  output: './dist/game.qpk',
  format: 'qpk',
  // 可选：显式微调默认编码策略、码率或关闭隐式转码
  qualixVideo: {
    mode: 'vbr',
    bitrate: '1.5M',
    keyInterval: 24,
  },
  // 或作为普通 Quack 插件按路径过滤使用：
  plugins: [
    new QuaLixPlugin({ mode: 'lossless', paths: ['ui-fx'] }),
  ],
})
```

### 混流音轨与安全回退约定

- **混流音视频自动直通**：`QLX` 是纯单轨视频码流；在默认打包（`stripAudio` 未开启且 `allowPassthroughWithAudio !== false`）检测到输入视频带有独立音频轨时，会原样保留原始容器以避免静默丢音。
- **逻辑扩展名保留**：`rewriteExtension` 默认为 `false`，仅更新 `mimeType: 'video/x-qualix'` 与 `mediaMetadata`（`width`、`height`、`fps`、`duration`、`codec: 'qlx'`），从而让 `@PlayVideo('opening/title-motion.mp4')` 等调用跨平台无缝工作。

## QPK 切片零拷贝与 C 代码固实内嵌

在打包产物端，每个 `.qlx` 成员都以成员自身偏移 `0` 作为码流起点：

- **QPK 直接切片**：QPK v1 单个成员上限 4 GiB；原生/C 宿主可直接把包的非对齐只读指针传给 `qlx_open`，Dedicated Worker 可按 `memberOffset` 流式读取。
- **`qualix solidify` 固实化**：对于需要完全脱离松散包文件内嵌进可执行体的片头或过场，可导出为只读 C 常量数组：

```sh
target/release/qualix solidify intro.qlx asset.c intro
cc -O2 -Iinclude examples/baked.c asset.c target/release/libqualix_decoder.a -o baked
./baked
```

使用内置辅助脚本 `node tools/check-qpk.mjs intro.qlx target/wasm32-unknown-unknown/release/qualix_decoder.wasm ../QuaEngine` 可跨五大目标一键打包校验 QPK 成员并运行 WASM 逐帧核对。
