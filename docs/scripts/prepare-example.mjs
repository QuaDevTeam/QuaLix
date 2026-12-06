// Prepare the live real-video comparison studio assets from the official Blender Foundation
// Big Buck Bunny uncompressed 640x360 PNG master (CC-BY 3.0), encode 5 QLX presets + Frame-0
// lossless poster, verify bit-exact Rust CLI <-> @quajs/qualix WASM parity on every frame,
// compute real objective quality metrics (PSNR, SSIM, peak error), highlight SDK snippets with
// Shiki, and bundle the self-contained WASM comparison runtime.
import { execFile } from 'node:child_process';
import { deepStrictEqual, strictEqual } from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { access, copyFile, mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';
import zlib from 'node:zlib';
import { inspectQuaLix, isQuaLix, openQuaLix } from '@quajs/qualix';
import { resolveQuaLixCliBinary } from '@quajs/qualix/quack';
import ts from 'typescript';
import { codeToHtml } from 'shiki';
import { build } from 'vite';

const execFileAsync = promisify(execFile);

const docs = new URL('../', import.meta.url);
const root = new URL('../../', import.meta.url);
const output = new URL('.generated/', docs);
const demoDir = new URL('demo/', output);
const cacheDir = new URL('cache/bbb-360-png/', output);
const localBbbDir = new URL('.local/corpus-v4/media/big-buck-bunny/', root);

await mkdir(demoDir, { recursive: true });
await mkdir(cacheDir, { recursive: true });
await rm(new URL('example-payloads.json', output), { force: true });

// 1. Validate TypeScript example snippet via tsc transpile & highlight snippets
const tsSource = await readFile(new URL('examples/decode-canvas.ts', root), 'utf8');
const rustSource = await readFile(new URL('examples/decode-stream.rs', root), 'utf8');
const transpiled = ts.transpileModule(tsSource, {
  compilerOptions: {
    target: ts.ScriptTarget.ES2022,
    module: ts.ModuleKind.ESNext,
  },
  fileName: 'decode-canvas.ts',
  reportDiagnostics: true,
});
if (transpiled.diagnostics?.length) {
  throw new Error(`TypeScript example diagnostics: ${transpiled.diagnostics.map(d => d.messageText).join('; ')}`);
}

// 2. Real video clip specification: Big Buck Bunny (Blender Foundation, CC-BY 3.0)
// Frames 3165..3212 (48 frames = 2.00 s @ 24 fps, native 640x360 uncompressed PNG master, exact 2x24 GOPs)
const CLIP = {
  id: 'big-buck-bunny',
  title: 'Big Buck Bunny',
  credit: 'Big Buck Bunny © 2008 Blender Foundation (CC-BY 3.0)',
  xiphUrlTemplate: 'https://xiph-media.s3.amazonaws.com/media.xiph.org/BBB/BBB-360-png/big_buck_bunny_%05d.png',
  startFrame: 3165,
  frames: 48,
  fps: 24,
  width: 640,
  height: 360,
  keyInterval: 24,
  expectedRawSha256: 'b1241944d18f8f408a132612dcbe7ccde462e0da41627d981f5e61e61b7ee782',
};

const PRESETS = [
  {
    id: 'vbr-mid',
    file: 'bbb-vbr-mid.qlx',
    mode: 'vbr',
    targetBitrate: '1.2M',
    cliArgs: ['--vbr', '1.2M', '--key-interval', '24', '--profile', 'fast'],
    cliFlags: '--vbr 1.2M --key-interval 24',
  },
  {
    id: 'vbr-high',
    file: 'bbb-vbr-high.qlx',
    mode: 'vbr',
    targetBitrate: '2.4M',
    cliArgs: ['--vbr', '2.4M', '--key-interval', '24', '--profile', 'fast'],
    cliFlags: '--vbr 2.4M --key-interval 24',
  },
  {
    id: 'cbr-mid',
    file: 'bbb-cbr-mid.qlx',
    mode: 'cbr',
    targetBitrate: '1.2M',
    cliArgs: ['--cbr', '1.2M', '--key-interval', '24', '--profile', 'fast'],
    cliFlags: '--cbr 1.2M --key-interval 24',
  },
  {
    id: 'vbr-low',
    file: 'bbb-vbr-low.qlx',
    mode: 'vbr',
    targetBitrate: '450k',
    cliArgs: ['--vbr', '450k', '--key-interval', '24', '--profile', 'fast'],
    cliFlags: '--vbr 450k --key-interval 24',
  },
  {
    id: 'lossless',
    file: 'bbb-lossless.qlx',
    mode: 'lossless',
    targetBitrate: null,
    cliArgs: ['24', '0', 'dense'],
    cliFlags: '--quality 0 --profile dense',
  },
];

async function fileExists(url) {
  try {
    await access(url);
    return true;
  } catch {
    return false;
  }
}

function sha256Hex(data) {
  return createHash('sha256').update(data).digest('hex');
}

// Pure-Node 8-bit non-interlaced RGB/RGBA PNG decoder (zero ffmpeg dependency)
function decodePngToRgba(buf) {
  if (buf.readUInt32BE(0) !== 0x89504e47 || buf.readUInt32BE(4) !== 0x0d0a1a0a) {
    throw new Error('Invalid PNG signature');
  }
  let pos = 8;
  let width = 0;
  let height = 0;
  let bitDepth = 0;
  let colorType = 0;
  const idats = [];
  while (pos < buf.length) {
    const len = buf.readUInt32BE(pos);
    const type = buf.toString('ascii', pos + 4, pos + 8);
    const data = buf.subarray(pos + 8, pos + 8 + len);
    pos += 12 + len;
    if (type === 'IHDR') {
      width = data.readUInt32BE(0);
      height = data.readUInt32BE(4);
      bitDepth = data[8];
      colorType = data[9];
      const interlace = data[12];
      if (bitDepth !== 8 || (colorType !== 2 && colorType !== 6) || interlace !== 0) {
        throw new Error(`Unsupported PNG format: depth=${bitDepth} colorType=${colorType} interlace=${interlace}`);
      }
    } else if (type === 'IDAT') {
      idats.push(data);
    } else if (type === 'IEND') {
      break;
    }
  }
  const inflated = zlib.inflateSync(Buffer.concat(idats));
  const bpp = colorType === 6 ? 4 : 3;
  const stride = width * bpp;
  const recon = new Uint8Array(height * stride);
  for (let y = 0; y < height; y++) {
    const filter = inflated[y * (stride + 1)];
    const srcOff = y * (stride + 1) + 1;
    const dstOff = y * stride;
    for (let x = 0; x < stride; x++) {
      const byte = inflated[srcOff + x];
      const a = x >= bpp ? recon[dstOff + x - bpp] : 0;
      const b = y > 0 ? recon[dstOff - stride + x] : 0;
      const c = x >= bpp && y > 0 ? recon[dstOff - stride + x - bpp] : 0;
      let val = byte;
      if (filter === 1) val = (byte + a) & 0xff;
      else if (filter === 2) val = (byte + b) & 0xff;
      else if (filter === 3) val = (byte + ((a + b) >> 1)) & 0xff;
      else if (filter === 4) {
        const p = a + b - c;
        const pa = Math.abs(p - a);
        const pb = Math.abs(p - b);
        const pc = Math.abs(p - c);
        const pred = pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
        val = (byte + pred) & 0xff;
      } else if (filter !== 0) {
        throw new Error(`Unsupported PNG filter ${filter}`);
      }
      recon[dstOff + x] = val;
    }
  }
  if (bpp === 4) return { width, height, rgba: recon };
  const rgba = new Uint8Array(width * height * 4);
  for (let i = 0, j = 0; i < recon.length; i += 3, j += 4) {
    rgba[j] = recon[i];
    rgba[j + 1] = recon[i + 1];
    rgba[j + 2] = recon[i + 2];
    rgba[j + 3] = 255;
  }
  return { width, height, rgba };
}

async function downloadWithRetry(url, attempts = 4) {
  for (let i = 0; i < attempts; i++) {
    try {
      const res = await fetch(url);
      if (!res.ok) throw new Error(`HTTP ${res.status} for ${url}`);
      return new Uint8Array(await res.arrayBuffer());
    } catch (err) {
      if (i === attempts - 1) throw err;
      await new Promise(r => setTimeout(r, 500 * (i + 1)));
    }
  }
  throw new Error(`Unreachable download failure for ${url}`);
}

async function resolveFramePng(frameNumber) {
  const filename = `${String(frameNumber).padStart(5, '0')}.png`;
  const cached = new URL(filename, cacheDir);
  if (await fileExists(cached)) return cached;
  const local = new URL(filename, localBbbDir);
  if (await fileExists(local)) return local;
  const remoteUrl = CLIP.xiphUrlTemplate.replace('%05d', String(frameNumber).padStart(5, '0'));
  const bytes = await downloadWithRetry(remoteUrl);
  await writeFile(cached, bytes);
  return cached;
}

function computeFrameBlockSsim(orig, dec, off, width, height) {
  let sum = 0;
  const bh = Math.floor(height / 8);
  const bw = Math.floor(width / 8);
  const c1 = (0.01 * 255) ** 2;
  const c2 = (0.03 * 255) ** 2;
  for (let by = 0; by < bh; by++) {
    for (let bx = 0; bx < bw; bx++) {
      let sA = 0;
      let sB = 0;
      let sAA = 0;
      let sBB = 0;
      let sAB = 0;
      for (let dy = 0; dy < 8; dy++) {
        const row = off + ((by * 8 + dy) * width + bx * 8) * 4;
        for (let dx = 0; dx < 8; dx++) {
          const i = row + dx * 4;
          const ya = 0.2126 * orig[i] + 0.7152 * orig[i + 1] + 0.0722 * orig[i + 2];
          const yb = 0.2126 * dec[i] + 0.7152 * dec[i + 1] + 0.0722 * dec[i + 2];
          sA += ya;
          sB += yb;
          sAA += ya * ya;
          sBB += yb * yb;
          sAB += ya * yb;
        }
      }
      const muA = sA / 64;
      const muB = sB / 64;
      const vA = Math.max(0, sAA / 64 - muA * muA);
      const vB = Math.max(0, sBB / 64 - muB * muB);
      const cov = sAB / 64 - muA * muB;
      sum += ((2 * muA * muB + c1) * (2 * cov + c2)) / ((muA * muA + muB * muB + c1) * (vA + vB + c2));
    }
  }
  return sum / (bh * bw);
}

const cli = await resolveQuaLixCliBinary();
const cliSha256 = sha256Hex(await readFile(cli));
const cacheSignature = sha256Hex(JSON.stringify({
  version: 2,
  clip: CLIP,
  presets: PRESETS,
  cliSha256,
}));

const manifestUrl = new URL('manifest.json', demoDir);
const posterPngUrl = new URL('poster-original.png', demoDir);
const posterQlxUrl = new URL('poster-original.qlx', demoDir);

let cachedStats = null;
if (await fileExists(manifestUrl)) {
  try {
    const existing = JSON.parse(await readFile(manifestUrl, 'utf8'));
    if (existing.signature === cacheSignature && existing.stats) {
      const requiredFiles = [
        posterPngUrl,
        posterQlxUrl,
        ...PRESETS.map(p => new URL(p.file, demoDir)),
      ];
      const allPresent = (await Promise.all(requiredFiles.map(fileExists))).every(Boolean);
      if (allPresent) {
        cachedStats = existing.stats;
      }
    }
  } catch {
    cachedStats = null;
  }
}

let stats = cachedStats;
if (!stats) {
  const frameNums = Array.from({ length: CLIP.frames }, (_, i) => CLIP.startFrame + i);
  const framePaths = [];
  for (let i = 0; i < frameNums.length; i += 8) {
    const batch = await Promise.all(frameNums.slice(i, i + 8).map(resolveFramePng));
    framePaths.push(...batch);
  }

  // Copy Frame 0 exact PNG for static SSR poster
  await copyFile(framePaths[0], posterPngUrl);

  const frameBytes = CLIP.width * CLIP.height * 4;
  const rawPixels = new Uint8Array(frameBytes * CLIP.frames);
  for (let i = 0; i < CLIP.frames; i++) {
    const pngBuf = await readFile(framePaths[i]);
    const decoded = decodePngToRgba(pngBuf);
    strictEqual(decoded.width, CLIP.width, `Frame ${i} width mismatch`);
    strictEqual(decoded.height, CLIP.height, `Frame ${i} height mismatch`);
    rawPixels.set(decoded.rgba, i * frameBytes);
  }

  const rawSha256 = sha256Hex(rawPixels);
  strictEqual(rawSha256, CLIP.expectedRawSha256, 'Big Buck Bunny RGBA master SHA-256 mismatch');

  const rawFile = new URL('clip-master.raw', output);
  const frame0RawFile = new URL('frame0-master.raw', output);
  await writeFile(rawFile, rawPixels);
  await writeFile(frame0RawFile, rawPixels.subarray(0, frameBytes));

  try {
    // Encode Frame-0 lossless QLX poster + all 5 full-clip presets concurrently
    await rm(posterQlxUrl, { force: true });
    for (const preset of PRESETS) {
      await rm(new URL(preset.file, demoDir), { force: true });
    }

    await Promise.all([
      execFileAsync(cli, [
        'encode-raw', fileURLToPath(frame0RawFile), fileURLToPath(posterQlxUrl),
        String(CLIP.width), String(CLIP.height), String(CLIP.fps), 'srgb8', '1', '0', 'dense',
      ]),
      ...PRESETS.map(preset => execFileAsync(cli, [
        'encode-raw', fileURLToPath(rawFile), fileURLToPath(new URL(preset.file, demoDir)),
        String(CLIP.width), String(CLIP.height), String(CLIP.fps), 'srgb8', ...preset.cliArgs,
      ])),
    ]);

    // Verify Frame-0 poster lossless QLX bit-exact parity via WASM
    const posterQlxBytes = new Uint8Array(await readFile(posterQlxUrl));
    strictEqual(isQuaLix(posterQlxBytes), true);
    strictEqual(inspectQuaLix(posterQlxBytes).quantization, 'lossless');
    const posterClip = await openQuaLix(posterQlxBytes);
    try {
      strictEqual(posterClip.info.frames, 1);
      const posterFrame = posterClip.decode(0);
      deepStrictEqual(
        Buffer.from(posterFrame.pixels),
        Buffer.from(rawPixels.subarray(0, frameBytes)),
        'Frame-0 lossless poster QLX must match uncompressed PNG master bit-for-bit',
      );
    } finally {
      posterClip.close();
    }

    const durationSeconds = CLIP.frames / CLIP.fps;
    const rawBytes = rawPixels.byteLength;
    const presetStats = {};

    for (const preset of PRESETS) {
      const qlxUrl = new URL(preset.file, demoDir);
      const decUrl = new URL(`verify-${preset.id}.raw`, output);
      const qlxBytes = new Uint8Array(await readFile(qlxUrl));
      strictEqual(isQuaLix(qlxBytes), true, `${preset.id} is not valid QLX`);
      const header = inspectQuaLix(qlxBytes);
      strictEqual(header.width, CLIP.width);
      strictEqual(header.height, CLIP.height);
      strictEqual(header.frames, CLIP.frames);

      await rm(decUrl, { force: true });
      await execFileAsync(cli, ['decode', fileURLToPath(qlxUrl), fileURLToPath(decUrl)]);
      const cliDecoded = await readFile(decUrl);
      const { stdout: qualityStdout } = await execFileAsync(cli, [
        'quality', fileURLToPath(rawFile), fileURLToPath(decUrl), 'srgb8',
      ]);
      const quality = JSON.parse(qualityStdout.trim());
      await rm(decUrl, { force: true });

      // Verify bit-exact Rust CLI <-> @quajs/qualix WASM parity on every single frame
      const clip = await openQuaLix(qlxBytes);
      let ssimSum = 0;
      try {
        strictEqual(clip.info.frames, CLIP.frames);
        for (let f = 0; f < CLIP.frames; f++) {
          const wasmFrame = clip.decode(f);
          const cliSlice = cliDecoded.subarray(f * frameBytes, (f + 1) * frameBytes);
          strictEqual(
            sha256Hex(wasmFrame.pixels),
            sha256Hex(cliSlice),
            `${preset.id} frame ${f} WASM vs Rust CLI parity mismatch`,
          );
          if (preset.id === 'lossless') {
            deepStrictEqual(
              Buffer.from(wasmFrame.pixels),
              Buffer.from(rawPixels.subarray(f * frameBytes, (f + 1) * frameBytes)),
              `Lossless frame ${f} must match input RGBA bytes exactly`,
            );
            ssimSum += 1;
          } else {
            ssimSum += computeFrameBlockSsim(rawPixels, cliDecoded, f * frameBytes, CLIP.width, CLIP.height);
          }
        }
      } finally {
        clip.close();
      }

      const encodedBytes = qlxBytes.byteLength;
      const bitrateKbps = Number(((encodedBytes * 8) / durationSeconds / 1000).toFixed(1));
      const ratioNum = rawBytes / encodedBytes;
      const meanSsim = Number((ssimSum / CLIP.frames).toFixed(4));

      presetStats[preset.id] = {
        id: preset.id,
        mode: preset.mode,
        file: preset.file,
        encodedBytes,
        bitrateKbps,
        ratio: `${ratioNum.toFixed(1)}×`,
        ratioNum: Number(ratioNum.toFixed(1)),
        psnrDb: quality.rgb_psnr_db === null ? null : Number(quality.rgb_psnr_db.toFixed(2)),
        ssim: meanSsim,
        peakRgbError: quality.rgb_peak_error,
        peakAlphaError: quality.alpha_peak_error,
        bitExact: Boolean(quality.bit_exact),
        cliFlags: preset.cliFlags,
      };
    }

    // Compute relative log-scale bar percentages (100% = lossless, scaled cleanly down to vbr-low)
    const maxBytes = presetStats.lossless.encodedBytes;
    const minBytes = presetStats['vbr-low'].encodedBytes;
    const logMax = Math.log10(maxBytes);
    const logMin = Math.log10(minBytes);
    for (const preset of PRESETS) {
      const p = presetStats[preset.id];
      const norm = (Math.log10(p.encodedBytes) - logMin) / Math.max(0.001, logMax - logMin);
      p.barPct = Math.round(14 + norm * 86);
    }

    stats = {
      clipId: CLIP.id,
      title: CLIP.title,
      credit: CLIP.credit,
      width: CLIP.width,
      height: CLIP.height,
      frames: CLIP.frames,
      fps: CLIP.fps,
      durationSeconds,
      keyInterval: CLIP.keyInterval,
      rawBytes,
      posterOriginalBytes: posterQlxBytes.byteLength,
      presets: presetStats,
    };

    await writeFile(manifestUrl, JSON.stringify({ signature: cacheSignature, stats }, null, 2));
  } finally {
    await rm(rawFile, { force: true });
    await rm(frame0RawFile, { force: true });
  }
}

const sources = {
  ts: await codeToHtml(tsSource.trim(), {
    lang: 'ts',
    themes: { light: 'github-light', dark: 'github-dark' },
    defaultColor: false,
  }),
  rust: await codeToHtml(rustSource.trim(), {
    lang: 'rust',
    themes: { light: 'github-light', dark: 'github-dark' },
    defaultColor: false,
  }),
};

await writeFile(new URL('examples.json', output), JSON.stringify({ sources, stats }));

await build({
  configFile: false,
  publicDir: false,
  logLevel: 'warn',
  build: {
    outDir: fileURLToPath(output),
    emptyOutDir: false,
    lib: {
      entry: fileURLToPath(new URL('src/lib/example-preview.ts', docs)),
      formats: ['es'],
      fileName: () => 'preview.js',
    },
  },
});

const p = stats.presets;
console.log(
  `Prepared QuaLix real-video studio (${stats.title} ${stats.width}×${stats.height}@${stats.fps}fps ${stats.frames}f${cachedStats ? ' [cached]' : ''}: ` +
  `Lossless ${(p.lossless.encodedBytes / 1024).toFixed(0)} KiB, ` +
  `VBR 2.4M ${(p['vbr-high'].encodedBytes / 1024).toFixed(0)} KiB / ${p['vbr-high'].psnrDb} dB, ` +
  `VBR 1.2M ${(p['vbr-mid'].encodedBytes / 1024).toFixed(0)} KiB / ${p['vbr-mid'].psnrDb} dB, ` +
  `CBR 1.2M ${(p['cbr-mid'].encodedBytes / 1024).toFixed(0)} KiB / ${p['cbr-mid'].psnrDb} dB, ` +
  `VBR 450k ${(p['vbr-low'].encodedBytes / 1024).toFixed(0)} KiB / ${p['vbr-low'].psnrDb} dB)`,
);
