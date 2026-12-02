# QuaLix Cleanroom & Intellectual Property Provenance

`QuaLix` (`@quajs/qualix` / `qualix`) is an original cleanroom game video codec and multi-engine playback runtime developed by `QuaDevTeam` for `QuaEngine`, licensed under the Apache License, Version 2.0.

## Architectural & Algorithmic Provenance

Every codec stage, bitstream syntax, decoder working-set model, and host binding in `QuaLix` was designed and implemented from first-principles engineering requirements, public standards, and black-box game asset metrics without consulting proprietary codec source code, internal specifications, or disassembly:

1. **Single-Track CFR Container & Borrowed-Slice Framing (`QLX v7`)**
   - 32-byte little-endian header (`QLX\x07`) with rational frame rate (`fps_num / fps_den`), exact packed straight-alpha pixel geometry (`R8G8B8A8` or BT.2020 10-bit `R10G10B10A2` PQ/HLG), and EOF keyframe-group seek table.
   - Designed so every asset starts at offset 0 of its own member (`Cursor<&[u8]>`, QPK slice, C array, or synchronous `read_at` stream) and reconstructs on a single reusable output canvas bounded by explicit decoder working-set budgets.

2. **Exact & Fixed-Quality Frame Coding (`q = 0..4`)**
   - Whole-frame overlapping rectangle translation (`dx, dy`), dirty-row bounding (`[first_row, end_row)`), shared materialized keyframes, solid fills, literal spans, and bounded 4,096-pixel blocks using the public [LZ4 block specification](https://github.com/lz4/lz4/blob/dev/doc/lz4_Block_format.md) implemented via safe Rust (`lz4_flex`).
   - Textbook canonical bounded prefix codes (max code length 9), 512-entry fast lookup decoding, causal left/above/temporal pixel predictors, green-channel coupling, and gradient activity bucketing trained over two-pass group histograms.

3. **Adaptive Rate-Controlled Coding (`VBR` / `CBR` / Piecewise Planar / Cosine)**
   - **Per-packet outer envelope (`drop_bits = 255`)**: Explicit meaningful byte count `U` + physical packet size `L` enabling strict constant-bitrate (`CBR`) pacing and exact variable-bitrate (`VBR`) GOP budget allocation.
   - **Exact lossless alpha**: Independent constant, LZ4-block, or sparse run-replacement exact alpha plane (`0..255` for SDR8, `0..3` for 10-bit HDR).
   - **Bilinear anchor grids (`Tag 5`) & piecewise planar regions (`Tag 9`)**: Sparse anchor quantization with causal/temporal prediction and bilinear interpolation for smooth skies/gradients and flat UI regions.
   - **Integer Cosine Picture (`Tag 8`)**: Fixed-point Q10 `4x4`, `8x8`, and `16x16` reversible-YCoCg-R cosine transforms, 7-mode causal spatial intra prediction, causal `8x8`/`16x16` Intra Block Copy (`IBC`), `8x8` Color-Cell Compression (`CCC`), linear Chroma-from-Luma (`CfL`) AC prediction, adaptive 1/8–1-pel cubic motion compensation with zero-extra-scratch causal 2-pixel OBMC (`[1/4, 1/8]`), 5-level per-macroblock adaptive quantization (`AQ`), interior boundary deblocking, and separable symmetric 5-tap edge-clamped Wiener loop filtering — all backed by deterministic 32-bit binary arithmetic coding (`512` 12-bit contexts).

4. **Strict Version Boundary**
   - `QuaLix` enforces a single-version policy: encoders write only `FORMAT_VERSION = 7` (`51 4C 58 07`), and decoders reject any other version immediately without legacy readers or compatibility fallback paths.

5. **Third-Party Dependency & External Benchmark Isolation**
   - Core runtime (`crates/qualix`, `crates/ffi`): only `lz4_flex` (`MIT`, block-only safe Rust). No FFmpeg, libvpx, dav1d, x264, or external video decoders are linked into the playback SDK or WebAssembly runtime.
   - Color primaries and transfer characteristics follow [ITU-R BT.2100](https://www.itu.int/rec/R-REC-BT.2100) and CIE D65 references checked against frozen offline vectors (`tools/tests/make_colour_vectors.py`).
   - Cross-codec comparisons (FFV1, x264, SVT-AV1, libaom, libvpx, VideoToolbox, Bink 1/2) are performed strictly as offline black-box CLI processes (`tools/compare.py`, `tools/scenario_study.py`) outputting decoded frames, byte sizes, RSS, and timing metrics; vendor binaries and proprietary test assets are excluded via `.gitignore`.
   - Optional standalone desktop importer zips (`tools/bundle-importer.py`) bundle unmodified upstream FFmpeg/dav1d/libvpx/zlib under LGPLv2.1+ with GPL/nonfree disabled; see `tools/importer/sources.json` and `THIRD_PARTY/`.

## Freedom-to-Operate Note

Independent cleanroom engineering ensures original authorship and copyright cleanliness. Commercial distributors targeting specific jurisdictions remain responsible for independent patent clearance (FTO) review with qualified legal counsel for their target markets and hardware implementations.
