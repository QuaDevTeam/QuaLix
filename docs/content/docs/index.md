---
title: "QuaLix 开发手册"
description: "了解 QLX v7 Cleanroom 架构、速率模式选型，以及如何在 TypeScript、Rust 与 Quack 中集成游戏视频能力。"
image: "/brand/qualix.png"
order: 0
---

QuaLix（`@quajs/qualix` / `qualix`）是一套面向 QuaEngine 研发的 Cleanroom 单轨固定帧率（CFR）游戏视频编解码器与跨引擎播放运行时。核心解码器以零 `unsafe` 纯 Rust 实现，可编译为原生静态/动态库、独立 CLI 工具，以及直接内嵌进 npm 包的 WebAssembly 模块。

## 核心能力与单版本策略

- **现行唯一版本 `QLX v7`（`51 4C 58 07`）**：编码器仅输出第 7 版码流，解码器遇到非 7 版本立即报错返回，不保留任何历史兼容分支。
- **有界单画布解码**：全流程仅持有一张打包输出画布（兼作时间参考）及可预先校验的工作集内存；支持流式 `read_at` 与外部共享画布（`Decoder::open_into` / `qlx_open_into`）。
- **精确直通 Alpha 与广色域**：原生支持 8-bit `sRGB + Straight Alpha` 以及 10-bit BT.2020 `PQ10` / `HLG10`（`R10G10B10A2`）。
- **多种编码与码控模式**：涵盖 UI/像素风最优的无损 q0、自动离线选档 `perceptual`、镜头复杂度自适应 VBR，以及按包长齐步的严格 CBR。

## 模式与配置选型

| 适用场景 | 推荐模式 | CLI 参数 / 选项 | 典型特性 |
| --- | --- | --- | --- |
| 透明 UI 动效、像素艺术、文字标题 | 无损 q0（默认） | `--quality 0 --profile compact` | 逐字节精确还原 RGBA，支持跨组共享关键帧与行间局部跳过 |
| 严苛体积上限的暗场/渐变 UI | 自动感知选档 | `--quality perceptual --profile dense` | 全片统一 q，自动校验 CIE76 ΔE*ab、渐变台阶与局部防闪烁 |
| 游戏片头、过场动画与默认打包 | 自适应 VBR | `--vbr 1.5M --profile fast` | 2px 因果 OBMC、5 档 AQ、IBC/CCC/CfL、对称 5 抽头维纳滤波 |
| 固定带宽读取配额或严格包步长 | 严格 CBR | `--cbr 800k` | 将头与目录纳入总预算，物理包长相差不超过 1 字节 |
| 广色域 HDR 演出 | 10-bit PQ / HLG | `--color pq10` / `hlg10` | 1024 级 RGB 码值 + 2-bit straight alpha，原生接入 Metal EDR |

## 查阅路线

- **快速上手**：[TypeScript / WASM 接入](/docs/typescript) · [Rust / C ABI 接入](/docs/rust) · [Quack 与 QPK 打包](/docs/quack) · [五大宿主与移动端](/docs/hosts)
- **深入规格与工具**：[素材导入与色彩](/docs/import) · [CLI 命令参考](/docs/cli) · [QLX v7 码流规范](/docs/bitstream) · [自适应画面语法](/docs/adaptive-pictures) · [v7 性能实测](/docs/benchmarks)
- **接口文档**：[API 参考总览](/docs/api)
