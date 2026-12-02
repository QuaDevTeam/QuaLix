---
title: "TypeScript 与 WebAssembly 接入"
description: "在浏览器 Canvas、<video> 元素、Web Worker OPFS 与 Node.js 中使用 @quajs/qualix 解码 QLX v7 视频。"
image: "/brand/qualix.png"
order: 1
---

`@quajs/qualix` 内置了由 cleanroom `qualix-ffi` 编译并内联打包的 WebAssembly 模块，无需额外托管 `.wasm` 静态文件，即可在浏览器主线程、Web Worker、Vite 与 Node.js 中开箱运行。

## 纯 JS 头部探测（零 WASM）

在资源预检、QPK 清单构建或 QuickJS 等轻量环境，可以使用 `@quajs/qualix/header` 读取 32 字节 QLX v7 头，不触发任何 WebAssembly 编译与内存分配：

```ts
import { inspectQuaLix, isQuaLix, QLX_MIME_TYPE } from '@quajs/qualix/header'

if (isQuaLix(bytes)) {
  const info = inspectQuaLix(bytes)
  console.log(`${QLX_MIME_TYPE}: ${info.width}x${info.height}, ${info.frames}f @ ${info.fps} fps, ${info.color}`)
}
```

## 浏览器 Canvas 与 `<video>` 元素播放

`@quajs/qualix/web` 提供两种即插即用的前端播放方式：

1. **`QuaLixCanvasPlayer`**：直接把 `.qlx` 绑定到 `<canvas>`，首帧初始化全画幅后，后续帧仅增量上传 `clip.decode(i)` 返回的脏行区间 `[firstRow, endRow)`，并在离屏/隐藏时自动暂停 `requestAnimationFrame`。
2. **`attachQuaLixToVideoElement`**：将 `.qlx` 播放状态无缝挂载到现有 `<video>` DOM 节点（提供 `videoWidth`、`videoHeight`、`duration`、`currentTime`、循环、`playbackRate`、`ended`/`error` 事件与 `captureStream()`/`__quaQualixCanvas` 快照），便于与现有滤镜、遮罩及框架组件共享节点。

```ts
import { QuaLixCanvasPlayer, attachQuaLixToVideoElement } from '@quajs/qualix/web'

const player = await QuaLixCanvasPlayer.create(canvas, qlxBytes, {
  loop: true,
  pauseWhenHidden: true,
})

// 或者驱动现有 <video> 元素：
const handle = await attachQuaLixToVideoElement(videoElement, qlxBytes)
```

## 专用 Worker 内基于偏移按需读取

大型过场动画无需整片拷入 WASM 堆：在 Dedicated Worker 中，可用 `loadQuaLixRuntime()` 配合 `openReader(size, readAt, budget)` 直接按成员偏移读取（例如 OPFS `FileSystemSyncAccessHandle`）：

```ts
import { loadQuaLixRuntime, QLX_DEFAULT_BUDGET } from '@quajs/qualix'

const runtime = await loadQuaLixRuntime()
const access = await fileHandle.createSyncAccessHandle()
try {
  const clip = runtime.openReader(memberLength, (offset, target) =>
    access.read(target, { at: memberOffset + offset }), QLX_DEFAULT_BUDGET)
  try {
    const frame = clip.decode(frameNumber)
    // 注意：frame.pixels 视图仅在下一次 decode() 或 close() 前有效
    uploadRgbaTexture(frame.pixels, clip.info.width, clip.info.height, frame.firstRow, frame.endRow)
  } finally {
    clip.close()
  }
} finally {
  access.close()
}
```

> [!NOTE]
> `openReader` 回调同步执行的 64 KiB 读取缓冲已计入 `budget`；在回调返回前不要重入同一个 `runtime`。如需在 SDR 2D 画布预览 10-bit PQ/HLG 素材，调用 `frame.toRgba8()` 即可自动解包 `R10G10B10A2`。
