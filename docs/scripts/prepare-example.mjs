// Synthesize an animated 16:9 RGBA8 specimen, encode 3 QLX v7 modes, verify Rust CLI <-> WASM parity,
// highlight snippets with Shiki, and bundle the self-contained WASM browser canvas preview.
import { execFileSync } from 'node:child_process';
import { deepStrictEqual, strictEqual } from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdir, readFile, rm, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { inspectQuaLix, isQuaLix, openQuaLix } from '@quajs/qualix';
import { resolveQuaLixCliBinary } from '@quajs/qualix/quack';
import ts from 'typescript';
import { codeToHtml } from 'shiki';
import { build } from 'vite';

const docs = new URL('../', import.meta.url);
const root = new URL('../../', import.meta.url);
const output = new URL('.generated/', docs);
await mkdir(output, { recursive: true });

// 1. Validate TypeScript example snippet via tsc transpile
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

// 2. Synthesize 24 frames of 160x90 RGBA8 (animated twilight scene + straight-alpha four-point star prism HUD)
const width = 160;
const height = 90;
const frames = 24;
const fps = 24;
const frameBytes = width * height * 4;
const rawPixels = new Uint8Array(frameBytes * frames);

for (let f = 0; f < frames; f++) {
  const phase = (f / frames) * Math.PI * 2;
  const orbX = 80 + Math.cos(phase) * 34;
  const orbY = 44 + Math.sin(phase) * 14;
  const barX = Math.round(((f * 6) % (width - 36)));

  for (let y = 0; y < height; y++) {
    for (let x = 0; x < width; x++) {
      const off = (f * height * width + y * width + x) * 4;

      // Soft rounded transparent outer margin demonstrating straight alpha compositing
      const marginX = Math.min(x, width - 1 - x);
      const marginY = Math.min(y, height - 1 - y);
      let alpha = 255;
      if (marginX < 4 && marginY < 4) {
        const distCorner = Math.hypot(4 - marginX, 4 - marginY);
        if (distCorner > 4.2) alpha = 0;
        else if (distCorner > 3.0) alpha = 128;
      }

      // Sky gradient + ocean shimmer + drifting jade/amber crystal star
      const t = y / (height - 1);
      let r = Math.round(24 + t * 52);
      let g = Math.round(78 + (1 - t) * 76 + (x / width) * 18);
      let b = Math.round(86 + (1 - t) * 58);

      // Horizontal wave bands below y >= 60
      if (y >= 60) {
        const wave = Math.sin(x * 0.14 + phase + y * 0.25) * 0.5 + 0.5;
        r = Math.round(16 + wave * 34);
        g = Math.round(92 + wave * 56);
        b = Math.round(88 + wave * 42);
      }

      // Crisp animated prism diamond / 4-point star
      const dx = Math.abs(x - orbX);
      const dy = Math.abs(y - orbY);
      const starDist = Math.pow(dx, 0.72) + Math.pow(dy, 0.72);
      if (starDist < 8.4) {
        r = 248;
        g = 198;
        b = 84;
      } else if (dx + dy < 20 && dx + dy > 16) {
        r = 104;
        g = 224;
        b = 202;
      }

      // Sliding UI ticker bar
      if (y >= 72 && y <= 78 && x >= barX && x < barX + 36) {
        r = 246;
        g = 252;
        b = 250;
      }

      rawPixels[off] = r;
      rawPixels[off + 1] = g;
      rawPixels[off + 2] = b;
      rawPixels[off + 3] = alpha;
    }
  }
}

const rawFile = new URL('specimen.raw', output);
const losslessFile = new URL('specimen-lossless.qlx', output);
const vbrFile = new URL('specimen-vbr.qlx', output);
const cbrFile = new URL('specimen-cbr.qlx', output);
const decodeCheckFile = new URL('specimen-decode.raw', output);

await writeFile(rawFile, rawPixels);
const cli = await resolveQuaLixCliBinary();

try {
  execFileSync(cli, [
    'encode-raw', fileURLToPath(rawFile), fileURLToPath(losslessFile),
    String(width), String(height), String(fps), 'srgb8', '12', '0', 'compact',
  ], { stdio: 'inherit' });
  execFileSync(cli, [
    'encode-raw', fileURLToPath(rawFile), fileURLToPath(vbrFile),
    String(width), String(height), String(fps), 'srgb8', '--vbr', '160k', '--key-interval', '12', '--profile', 'fast',
  ], { stdio: 'pipe' });
  execFileSync(cli, [
    'encode-raw', fileURLToPath(rawFile), fileURLToPath(cbrFile),
    String(width), String(height), String(fps), 'srgb8', '--cbr', '280k', '--key-interval', '12', '--profile', 'fast',
  ], { stdio: 'pipe' });

  const [losslessQlx, vbrQlx, cbrQlx] = await Promise.all([
    readFile(losslessFile).then(b => new Uint8Array(b)),
    readFile(vbrFile).then(b => new Uint8Array(b)),
    readFile(cbrFile).then(b => new Uint8Array(b)),
  ]);

  strictEqual(isQuaLix(losslessQlx), true);
  strictEqual(inspectQuaLix(losslessQlx).quantization, 'lossless');

  // Verify bit-exact Rust CLI <-> @quajs/qualix WASM parity across every mode & frame
  for (const [label, path, bytes] of [
    ['lossless', losslessFile, losslessQlx],
    ['vbr', vbrFile, vbrQlx],
    ['cbr', cbrFile, cbrQlx],
  ]) {
    await rm(decodeCheckFile, { force: true });
    execFileSync(cli, ['decode', fileURLToPath(path), fileURLToPath(decodeCheckFile)]);
    const cliDecoded = await readFile(decodeCheckFile);
    const clip = await openQuaLix(bytes);
    try {
      strictEqual(clip.info.frames, frames);
      for (let i = 0; i < frames; i++) {
        const wasmFrame = clip.decode(i);
        const wasmHash = createHash('sha256').update(wasmFrame.pixels).digest('hex');
        const cliHash = createHash('sha256').update(cliDecoded.subarray(i * frameBytes, (i + 1) * frameBytes)).digest('hex');
        strictEqual(wasmHash, cliHash, `${label} frame ${i} WASM vs Rust CLI parity mismatch`);
        if (label === 'lossless') {
          deepStrictEqual(
            Buffer.from(wasmFrame.pixels),
            Buffer.from(rawPixels.subarray(i * frameBytes, (i + 1) * frameBytes)),
            `Lossless frame ${i} must match input RGBA bytes exactly`,
          );
        }
      }
    } finally {
      clip.close();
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

  const rawBytes = rawPixels.byteLength;
  const stats = {
    width,
    height,
    frames,
    fps,
    rawBytes,
    lossless: {
      encodedBytes: losslessQlx.byteLength,
      ratio: (rawBytes / losslessQlx.byteLength).toFixed(1) + '×',
    },
    vbr: {
      encodedBytes: vbrQlx.byteLength,
      ratio: (rawBytes / vbrQlx.byteLength).toFixed(1) + '×',
    },
    cbr: {
      encodedBytes: cbrQlx.byteLength,
      ratio: (rawBytes / cbrQlx.byteLength).toFixed(1) + '×',
    },
  };

  await writeFile(new URL('examples.json', output), JSON.stringify({ sources, stats }));
  await writeFile(
    new URL('example-payloads.json', output),
    JSON.stringify({
      lossless: Buffer.from(losslessQlx).toString('base64'),
      vbr: Buffer.from(vbrQlx).toString('base64'),
      cbr: Buffer.from(cbrQlx).toString('base64'),
    }),
  );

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

  console.log(
    `Prepared QuaLix examples (Lossless ${stats.lossless.encodedBytes} B / ${stats.lossless.ratio}, VBR ${stats.vbr.encodedBytes} B / ${stats.vbr.ratio}, CBR ${stats.cbr.encodedBytes} B / ${stats.cbr.ratio})`,
  );
} finally {
  await rm(rawFile, { force: true });
  await rm(losslessFile, { force: true });
  await rm(vbrFile, { force: true });
  await rm(cbrFile, { force: true });
  await rm(decodeCheckFile, { force: true });
}
