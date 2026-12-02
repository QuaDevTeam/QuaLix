---
title: "C ABI API 参考"
description: "include/qualix.h（qualix_decoder 静态/动态库）全部 C 结构体、所有权约定、流式回调与解码函数说明。"
image: "/brand/qualix.png"
order: 13
---

头文件位于仓库 `include/qualix.h`，所有返回值函数遵循 `0` 成功、`-1` 参数错误、`-2` 数据损坏或工作集预算不足的统一约定。单个 `QlxDecoder *` 实例仅限单线程顺序调用。

## 类型与常量

```c
typedef struct QlxDecoder QlxDecoder;
typedef enum { QLX_SRGB8 = 1, QLX_PQ10 = 2, QLX_HLG10 = 3 } QlxColor;
typedef struct {
    uint32_t width, height, fps_num, fps_den, frames, key_interval, color, drop_bits;
} QlxInfo;
typedef struct {
    const uint8_t *pixels;
    size_t length;
    uint32_t first_row, end_row;
} QlxFrame;

#define QLX_ADAPTIVE_QUANTIZATION 255u
#define QLX_DEFAULT_BUDGET ((size_t)160 * 1024 * 1024)
```

## 函数说明与生命周期规则

| 函数 | 参数与所有权 | 说明 |
| --- | --- | --- |
| `qlx_probe` | `const uint8_t *bytes, size_t length, QlxInfo *out` | 仅读取 32 字节文件头获取分辨率与色彩配置，可用于提前分配贴图 |
| `qlx_open` | `const uint8_t *bytes, size_t length, size_t budget, QlxDecoder **out, QlxInfo *info` | 借用外部只读码流切片直至 `qlx_close`（允许指向大包内非对齐偏移） |
| `qlx_open_into` | `..., uint8_t *pixels, size_t size, ...` | 由宿主提供已初始化的独占可写画布直至关闭；必须在下一次解码前完成 GPU 读取 |
| `qlx_open_stream` | `QlxReadAt read_at, void *context, uint64_t member_length, size_t budget, uint8_t *pixels, size_t size, QlxDecoder **out, QlxInfo *info` | 通过同步 `read_at(context, offset, dest, size)` 回调流式读盘（64 KiB 缓冲计入 `budget`） |
| `qlx_decode` | `QlxDecoder *decoder, uint32_t number, QlxFrame *out` | 返回紧致只读 `pixels` 指针与变化行区间 `[first_row, end_row)`，在下一次调用前有效 |
| `qlx_close` | `QlxDecoder *decoder` | 释放句柄（接受 `NULL`），在此之前须保证共享画布 GPU 读取已同步完成 |
