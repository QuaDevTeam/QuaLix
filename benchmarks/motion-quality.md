# 连续运动与回放画质

2026-11-30，在 Apple M5 Max、macOS 27.2.1 上，对同一份原始像素使用初版快速搜索和新的紧凑搜索编码。三段连续运动的无损文件缩小 **20.36% 至 22.33%**。两种编码的每个 q 档均核对了解码 SHA-256。用初版 CLI 解码新文件也得到相同结果。完整 JSON 保存每次编码耗时、核心解码分位、逐档文件大小、原片与码流散列。[原始数据](m5-max-motion-quality.json) · [画质方法](../docs/playback-quality.md)

## 压缩与解码成本

调优只使用 QuaEngine 的 72 帧 QA 视频。两段复测片在改动前选定，正式片头使用完整 96 帧，Sintel 使用预告片第 432 至 503 帧，缩放到 640×360。三者均为 24 fps，关键帧间隔 24 帧。压缩倍数用 RGBA8 原始大小除以整个编码文件大小。无损编码耗时取三次交替运行的中位数，核心 P99 来自连续五遍解码。

| 无损素材 | 初版 → 新版压缩倍数 | 文件缩小 | 编码秒数，初版 → 新版 | 核心 P99，初版 → 新版 | x264rgb 无损 |
| --- | ---: | ---: | ---: | ---: | ---: |
| QuaEngine 运动 QA，640×360 | 10.03× → 12.63× | 20.59% | 0.114 → 0.368 | 0.298 → 0.178 ms | 23.62× |
| QuaEngine 正式片头，960×540 | 1.94× → 2.43× | 20.36% | 1.246 → 5.443 | 1.814 → 0.952 ms | 5.46× |
| Sintel 动画片段，640×360 | 2.23× → 2.87× | 22.33% | 0.365 → 1.636 | 0.518 → 0.323 ms | 6.30× |

初版 QA 码流里有 67,127 个跳过区段，所有区段头合计占帧数据的 10.18%。新编码器在活动区域同时尝试分段与合并，比较实际字节数，并在已选的紧凑数据表示上搜索更短的 LZ4 编码。解码器、工作集和 ABI 沿用实验构建 1。三段素材的离线编码耗时约为初版的 3.2–4.5 倍。`fast` 可复现原搜索，旧 SDK 的 WASM 解码器逐字节还原了 QA 全片，五类 Quack 目标均通过新码流的 QPK 校验。

透明 UI 从 43.69× 提高到 45.42×，绘制背景平移从 28.49× 提高到 31.08×。不可预测粒子的文件只缩小 0.23%。4K PQ 局部 UI 和 8K HLG 平移另外进行了全片哈希和顺播复测。紧凑关键帧分别达到 61.86× 和 25.35×，核心 P99 为 11.09 和 44.32 ms。快速关键帧分别为 29.46× 和 11.91×，P99 为 1.40 和 7.87 ms，各自 600 和 180 个观测均在该素材的帧预算内。两张画布仍为 31.64 和 126.56 MiB。这部分计时止于产生可读像素。[UHD 复测](m5-max-motion-uhd.json)

## 码率与空间、时间画质

下表为同一渲染参考下的实测。SSIM 在源分辨率计算。VMAF 使用 1080p / 3H 条件的 NEG 模型，libvmaf 3.2.0。P05 指片段内逐帧分数的第 5 百分位。3 秒或 4 秒短片用于定位具体失败画面，不据此估计所有游戏过场的观看评分。

| 素材 | q | 压缩倍数 | RGB PSNR | SSIM P05 | VMAF 均值 | VMAF P05 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| QuaEngine 运动 QA | 2 | 15.39× | 49.36 dB | 0.99961 | 99.13 | 98.84 |
| QuaEngine 运动 QA | 4 | 23.86× | 44.05 dB | 0.99758 | 94.65 | 94.18 |
| QuaEngine 正式片头 | 2 | 3.16× | 46.46 dB | 0.99373 | 97.88 | 95.12 |
| QuaEngine 正式片头 | 4 | 6.17× | 34.88 dB | 0.94488 | 85.77 | 83.23 |
| Sintel 淡入与运动 | 2 | 3.74× | 47.85 dB | 0.98629 | 92.94 | 80.84 |
| Sintel 淡入与运动 | 4 | 7.03× | 36.27 dB | 0.76664 | 73.01 | 36.23 |

Sintel 的 q4 最差 VMAF 出现在第 3 帧，只有 22.97。原片该帧 RGB 最大码值为 11，98.5% 的通道样本低于 8，16 码值的量化步长使暗场淡入失去层次。相同 q4 在 QA 片上的 VMAF P05 为 94.18。实际选档需要按素材检查低分段。举例来说，如果产品要求这套 SDR 条件下 VMAF P05 至少为 90、SSIM P05 至少为 0.98，那么已测 QuaLix 档里最省空间的分别是 QA 的 q4、片头的 q2、Sintel 的 q1。这两个门槛仅用于演示如何用报告选档。

![三个运动片段的包体与 VMAF 均值、逐帧 P05 曲线](motion-rate-quality.png)

横轴为每个源像素的实际文件位数，越靠左文件越小。连线连接实际编码的档位。QuaLix 各测 q0 至 q4，x264rgb 为无损以及 CRF 6、12、18，编码器均限制 GOP、对照禁用 B 帧。三段不透明连续运动上，x264rgb 的码率与质量曲线仍有优势。逐档分数和原片对原片的模型响应均已保留。[逐档数据](m5-max-motion-quality.json) · [VMAF 模型定义](https://github.com/Netflix/vmaf/blob/master/resource/doc/models_v0.md)

## HDR 与实际播放

十位移动渐变含暗部、移动高光和两位透明边缘。分别按 PQ 和 HLG 解释同一组打包样本，HLG 采用 1000 cd/m² 参考显示。下列 ΔEITP 取黑底上每帧像素 P95 的最差值，全部 24 帧均参与。

| q | 压缩倍数 | 文件字节 | PQ ΔEITP | HLG ΔEITP |
| --- | ---: | ---: | ---: | ---: |
| 0 | 33.52× | 105,577 | 0 | 0 |
| 2 | 19.98× | 177,102 | 2.06 | 1.50 |
| 4 | 16.74× | 211,416 | 8.36 | 6.01 |

在这条规则渐变上，无损档同时有最小包体和最小误差。q2、q4 的量化改变了原有的重复差分，包体与视觉损失一起增加。报告按逐资产的包体和质量约束识别受支配的档位。[HDR 色差定义](https://www.itu.int/rec/R-REC-BT.2124/en)

在实际 Metal 片元着色器上回读全部像素，QA 无损文件的 72 帧黑底 SSIM 均值为 **0.9999963**，显示线性 RGB 误差 RMS 为参考白的 0.000167。PQ 和 HLG 的无损渐变经过 RGBA16Float 后，平均 ΔEITP 分别为 **0.030 和 0.034**。编码像素的位一致与着色器数值精度分别计分。正式片头的 q2 和两种 HDR 的 q2 / q4 也完成全片回读。测试时 macOS 桌面锁定，播放器提交 72 帧而实际呈现回调为 0，因此本轮物理屏幕时序与可见 HDR 亮度缺测。

另在 Linux ARM64 隔离虚拟机内，用 Weston 10.0.1 的 Pixman 无头合成器接收实际 `wp_presentation` 回调。640×360 虚拟输出报告约 60 Hz。原速 24 fps 的 72 帧全部呈现，时隙中点均命中对应帧，SSIM 为 1，时间误差为 0。同样的无损像素以 120 fps 压力播放，串行提交并等待合成器反馈的测试客户端收到 19 次呈现。72 个时隙中有 54 个保持上一帧，68 个时隙和理想帧序号不同，SSIM 均值降到 0.91354。该压力结果覆盖同步客户端和软件合成器。另一个确定性对照只人为省略 5 帧，工具准确定位了 5 个保持时隙、最差 SSIM 为 0.91839。[虚拟显示逐帧证据](linux-wayland-motion.json) · [Weston 无头后端](https://wayland.pages.freedesktop.org/weston/toc/running-weston.html)

## 复现

```sh
cargo build --release --locked -p qualix-cli
curl -fL https://media.w3.org/2010/05/sintel/trailer.mp4 -o sintel-trailer.mp4
uv run tools/motion_study.py --sintel sintel-trailer.mp4 --vmaf-1080p --report motion.json
uv run tools/plot_motion.py motion.json curve.png
python3 tools/measure-uhd.py --report uhd.json
```

在 macOS 上按宿主文档构建 `qualix-player`，给运动研究追加 `--player ./qualix-player` 即可复测 GPU。Linux 的虚拟显示测试使用 `sh tools/smoke/wayland-presentation.sh libqualix_decoder.a opaque.qlx > feedback.json`，所需系统组件为 Weston 10、Wayland 客户端开发包、wayland-scanner、wayland-protocols 和 C 编译器，将反馈文件传给画质工具的 `--trace`。[宿主构建](../docs/hosts.md) · [评估与盲评操作](../docs/playback-quality.md)

Linux 分数由合成器报告的呈现时间与已校验的解码像素重建。以 `--trace` 和 `--clip` 同时传入反馈与码流时，命令行会核对完整文件的 SHA-256。新编码器、测量工具和协议文件可用 `shasum -a 256 -c benchmarks/motion-source-sha256.txt` 核对版本。[本轮源码指纹](motion-source-sha256.txt)

Sintel © Blender Foundation，Durian Open Movie Project，CC BY 3.0。本次使用 W3C 镜像的预告片并裁取时间段、缩放和转为 RGBA 作为复测输入。报告收录指标与散列。QuaEngine 素材来自相邻 checkout，原片散列不匹配时复现脚本会报错。[原作者与许可](https://durian.blender.org/sharing/) · [预告片来源](https://media.w3.org/2010/05/sintel/trailer.mp4)
