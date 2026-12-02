---
title: "QuaLix handbook"
description: "Explore the QLX v7 cleanroom architecture, rate-control choices, and SDK integration across TypeScript, Rust, and Quack."
image: "/brand/qualix.png"
order: 0
---

QuaLix (`@quajs/qualix` / `qualix`) is a cleanroom single-track constant-frame-rate (CFR) game video codec and cross-engine runtime built for QuaEngine. Its core decoder is written in `#![forbid(unsafe_code)]` Rust and targets native crates, C ABI static/shared libraries, CLI tooling, and a self-contained WebAssembly runtime embedded directly in the npm package.

## Capabilities & single-version contract

- **Single supported bitstream `QLX v7` (`51 4C 58 07`)**: Encoders emit only version 7 streams; decoders reject any other version immediately with zero legacy fallback paths.
- **Bounded single-surface decoding**: Reconstructs every frame onto one tightly packed surface (doubling as temporal reference) under a caller-enforced working-set budget, with support for caller-lent GPU buffers (`Decoder::open_into` / `qlx_open_into`) and streaming `read_at`.
- **Exact straight alpha & wide gamut**: Native support for 8-bit `sRGB + Straight Alpha` and 10-bit BT.2020 `PQ10` / `HLG10` (`R10G10B10A2`).
- **Four mastering modes**: Bit-exact lossless q0, automated offline perceptual q selection, shot-adaptive VBR, and packet-padded strict CBR.

## Choosing an encoding mode

| Scenario | Recommended Mode | CLI Flags / Options | Key Properties |
| --- | --- | --- | --- |
| Transparent UI motion, pixel art, titles | Lossless q0 (default) | `--quality 0 --profile compact` | Bit-exact RGBA/RGB10A2, shared materialized keyframes, dirty-row skip |
| Tight-budget gradients & dark UI | Automated perceptual | `--quality perceptual --profile dense` | Single fixed q verified against CIE ΔE*ab, banding, and local flicker gates |
| Openings, cutscenes & Quack default | Adaptive VBR | `--vbr 1.5M --profile fast` | Causal 2-px OBMC, 5-level AQ, IBC/CCC/CfL, symmetric 5-tap Wiener loop filter |
| Fixed streaming read cadence | Strict CBR | `--cbr 800k` | Budgets header + seek table globally; physical packets vary by at most 1 byte |
| Wide-gamut HDR playback | 10-bit PQ / HLG | `--color pq10` / `hlg10` | Full 1024-level RGB codes + 2-bit alpha, Metal EDR ready |

## Where to go next

- **Integration guides**: [TypeScript / WASM](/docs/en/typescript) · [Rust / C ABI](/docs/en/rust) · [Quack & QPK bundling](/docs/en/quack) · [Engine hosts & HDR](/docs/en/hosts)
- **Specs & tooling**: [Media import & color](/docs/en/import) · [CLI reference](/docs/en/cli) · [QLX v7 bitstream](/docs/en/bitstream) · [Adaptive pictures](/docs/en/adaptive-pictures) · [v7 benchmarks](/docs/en/benchmarks)
- **Reference**: [API reference](/docs/en/api)
