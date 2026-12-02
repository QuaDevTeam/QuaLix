import type { QuaLixHeaderInfo } from './header.js'
import { spawn } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { dirname, extname, join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { inspectQuaLix, isQuaLix, QLX_MIME_TYPE } from './header.js'

export { QLX_MIME_TYPE }

export type QuaLixRateModeOption = 'lossless' | 'perceptual' | 'vbr' | 'cbr'
export type QuaLixEncoderProfileOption = 'compact' | 'dense' | 'fast' | 'playback' | 'raw-keys'

export interface QuackVideoMetadataLike {
  width?: number
  height?: number
  duration?: number
  fps?: number
  codec?: string
  hasAudio?: boolean
  hasAlpha?: boolean
  format?: string
}

export interface QuackAssetLike {
  name: string
  path: string
  relativePath: string
  size: number
  hash: string
  type: string
  locales: string[]
  mimeType?: string
  mtime?: number
  version?: number
  mediaMetadata?: QuackVideoMetadataLike | Record<string, any>
  content?: Uint8Array | Buffer
  pipeline?: Record<string, any>
}

export interface QuackAssetContextLike {
  asset: QuackAssetLike
  buffer: Buffer
  metadata: Record<string, any>
}

export interface QuaLixQuackOptions {
  /** Enable QuaLix video processing. Defaults to `true`. */
  enabled?: boolean
  /**
   * Rate-control mode (`'vbr'`, `'cbr'`, `'perceptual'`, or `'lossless'`).
   * Defaults to `'vbr'` when `bitrate` is provided (or auto-sized for `.mp4`/`.mov`/`.mkv`/`.webm`/`.ogv` sources),
   * or `'lossless'` when `quality === 0` or explicitly specified.
   */
  mode?: QuaLixRateModeOption
  /** Fixed RGB quantization (`0..4`) when `mode` is omitted or `'lossless'`. */
  quality?: number
  /** Encoder search profile (`'compact' | 'dense' | 'fast' | 'playback' | 'raw-keys'`). */
  profile?: QuaLixEncoderProfileOption
  /** Target average bitrate (`'1.5M'`, `'800k'`, or bits/sec number) for `'vbr'` / `'cbr'`. */
  bitrate?: string | number
  /** Keyframe group interval (`1..240`). Defaults to `24`. */
  keyInterval?: number
  /** Optional output frame rate override (`'24'`, `'60000/1001'`, etc.). */
  fps?: string
  /** Optional input stream index passed to `qualix encode --stream`. */
  stream?: number
  /** Optional input alpha interpretation (`'straight' | 'premultiplied'`). */
  inputAlpha?: 'straight' | 'premultiplied'
  /** Optional field order override (`'auto' | 'progressive' | 'tff' | 'bff'`). */
  fieldOrder?: 'auto' | 'progressive' | 'tff' | 'bff'
  /**
   * Rewrite logical asset extension to `.qlx`.
   * Defaults to `false` so existing `@Video('opening/title-motion.mp4')` references resolve seamlessly.
   */
  rewriteExtension?: boolean
  /** Strip embedded container audio streams instead of preserving muxed A/V containers. Defaults to `false`. */
  stripAudio?: boolean
  /** Pass through input containers untouched when an audio stream is detected and `stripAudio !== true`. Defaults to `true`. */
  allowPassthroughWithAudio?: boolean
  /** Pass through non-decodable/mock inputs untouched when `true` (used by implicit default QPK bundling). Defaults to `false`. */
  allowPassthroughOnEncodeError?: boolean
  /** Optional source-relative directory/file prefixes to include. */
  paths?: string[]
  /** Explicit path to the `qualix` CLI binary. */
  cliBinary?: string
  /** Explicit path to `ffmpeg` executable (used in `PATH` / importer discovery). */
  ffmpegBinary?: string
  /** Explicit path to `ffprobe` executable used for stream probing. */
  ffprobeBinary?: string
}

export interface QuaLixTranscodeResult {
  passthrough: boolean
  reason?: 'already-qlx' | 'has-audio' | 'encode-error'
  buffer: Buffer
  info?: QuaLixHeaderInfo
}

const VIDEO_EXTS = new Set(['.mp4', '.webm', '.mov', '.avi', '.mkv', '.ogv', '.flv', '.m4v', '.qlx'])
const PACKAGE_ROOT = resolve(dirname(fileURLToPath(import.meta.url)), '..')

function sha256Hex(bytes: Uint8Array): string {
  return createHash('sha256').update(bytes).digest('hex')
}

function replaceExt(p: string, nextExt: string): string {
  const cur = extname(p)
  return cur ? `${p.slice(0, -cur.length)}${nextExt}` : `${p}${nextExt}`
}

function formatBitrate(value: string | number): string {
  if (typeof value === 'number') {
    if (!Number.isFinite(value) || value <= 0) {
      throw new Error(`Invalid QuaLix bitrate: ${value}`)
    }
    return String(Math.round(value))
  }
  const trimmed = value.trim()
  if (!trimmed) {
    throw new Error('QuaLix bitrate must be non-empty')
  }
  return trimmed
}

function execBinary(
  bin: string,
  args: string[],
  env?: NodeJS.ProcessEnv,
): Promise<{ code: number, stdout: string, stderr: string }> {
  return new Promise((resolvePromise, reject) => {
    const child = spawn(bin, args, {
      stdio: ['ignore', 'pipe', 'pipe'],
      env: env ?? process.env,
    })
    const stdoutChunks: Buffer[] = []
    const stderrChunks: Buffer[] = []
    child.stdout.on('data', (chunk: Buffer) => stdoutChunks.push(chunk))
    child.stderr.on('data', (chunk: Buffer) => stderrChunks.push(chunk))
    child.once('error', reject)
    child.once('close', (code) => {
      resolvePromise({
        code: code ?? -1,
        stdout: Buffer.concat(stdoutChunks).toString('utf8'),
        stderr: Buffer.concat(stderrChunks).toString('utf8'),
      })
    })
  })
}

let cachedCliPromise: Promise<string> | undefined

/**
 * Resolve the compiled `qualix` CLI binary, building `qualix-cli` in release mode on first demand inside a source checkout.
 */
export async function resolveQuaLixCliBinary(explicitPath?: string): Promise<string> {
  if (explicitPath) {
    return explicitPath
  }
  const fromEnv = process.env.QUALIX_CLI || process.env.QUALIX_BIN
  if (fromEnv) {
    return fromEnv
  }
  const exe = process.platform === 'win32' ? 'qualix.exe' : 'qualix'
  const releaseBin = join(PACKAGE_ROOT, 'target', 'release', exe)
  if (existsSync(releaseBin)) {
    return releaseBin
  }
  const debugBin = join(PACKAGE_ROOT, 'target', 'debug', exe)
  if (existsSync(debugBin)) {
    return debugBin
  }
  const cargoManifest = join(PACKAGE_ROOT, 'Cargo.toml')
  if (existsSync(cargoManifest)) {
    cachedCliPromise ??= (async () => {
      const res = await execBinary('cargo', [
        'build',
        '--manifest-path',
        cargoManifest,
        '--locked',
        '--release',
        '-p',
        'qualix-cli',
      ])
      if (res.code !== 0 || !existsSync(releaseBin)) {
        throw new Error(`Failed to build qualix CLI: ${res.stderr.trim() || res.stdout.trim()}`)
      }
      return releaseBin
    })()
    return await cachedCliPromise
  }
  return exe
}

interface ProbeSummary {
  hasAudio: boolean
  width?: number
  height?: number
  fps?: number
  sourceBitrate?: number
}

async function probeVideoFile(
  filePath: string,
  ffprobeBinary?: string,
  ffmpegBinary?: string,
): Promise<ProbeSummary> {
  const probeBin = ffprobeBinary || process.env.FFPROBE || 'ffprobe'
  const pathExtra = [ffmpegBinary && dirname(ffmpegBinary), probeBin && dirname(probeBin)]
    .filter((d): d is string => Boolean(d && d !== '.'))
  const env = pathExtra.length
    ? { ...process.env, PATH: `${pathExtra.join(process.platform === 'win32' ? ';' : ':')}:${process.env.PATH ?? ''}` }
    : process.env

  try {
    const res = await execBinary(probeBin, [
      '-v',
      'error',
      '-show_entries',
      'stream=codec_type,width,height,r_frame_rate,bit_rate',
      '-of',
      'json',
      filePath,
    ], env)
    if (res.code !== 0 || !res.stdout.trim()) {
      return { hasAudio: false }
    }
    const parsed = JSON.parse(res.stdout) as {
      streams?: Array<{
        codec_type?: string
        width?: number
        height?: number
        r_frame_rate?: string
        bit_rate?: string
      }>
    }
    const streams = parsed.streams ?? []
    const hasAudio = streams.some(s => s.codec_type === 'audio')
    const videoStream = streams.find(s => s.codec_type === 'video')
    let fps: number | undefined
    if (videoStream?.r_frame_rate) {
      const [n, d] = videoStream.r_frame_rate.split('/').map(Number)
      if (n && d && Number.isFinite(n / d) && n / d > 0) {
        fps = n / d
      }
    }
    const sourceBitrate = videoStream?.bit_rate ? Number(videoStream.bit_rate) : undefined
    return {
      hasAudio,
      width: videoStream?.width,
      height: videoStream?.height,
      fps,
      sourceBitrate: Number.isFinite(sourceBitrate) && (sourceBitrate ?? 0) > 0 ? sourceBitrate : undefined,
    }
  }
  catch {
    return { hasAudio: false }
  }
}

function chooseDefaultVbrBitrate(probe: ProbeSummary): string {
  if (probe.sourceBitrate && probe.sourceBitrate > 0) {
    // Target ~0.85x-1.05x well-tuned VBR so game assets stay compact while outperforming legacy containers.
    const kbps = Math.max(400, Math.round((probe.sourceBitrate * 0.9) / 1000))
    return `${kbps}k`
  }
  const width = probe.width ?? 1280
  const height = probe.height ?? 720
  const fps = probe.fps ?? 24
  const kbps = Math.max(400, Math.round((width * height * fps * 0.085) / 1000))
  return `${kbps}k`
}

/**
 * Transcode an input video buffer (`MP4`, `WEBM`, `MOV`, `MKV`, `OGV`, or `QLX`) into a `.qlx` v7 buffer.
 */
export async function transcodeVideoBufferToQlx(
  input: Uint8Array,
  extensionHint = '.mp4',
  options: QuaLixQuackOptions = {},
): Promise<QuaLixTranscodeResult> {
  const inputBuf = Buffer.isBuffer(input)
    ? input
    : Buffer.from(input.buffer, input.byteOffset, input.byteLength)

  if (isQuaLix(inputBuf)) {
    const info = inspectQuaLix(inputBuf)
    return { passthrough: false, reason: 'already-qlx', buffer: inputBuf, info }
  }

  const workDir = await mkdtemp(join(tmpdir(), 'qualix-quack-'))
  try {
    const ext = extensionHint.startsWith('.') ? extensionHint : `.${extensionHint}`
    const inFile = join(workDir, `input${ext || '.mp4'}`)
    const outFile = join(workDir, 'output.qlx')
    await writeFile(inFile, inputBuf)

    const probe = await probeVideoFile(inFile, options.ffprobeBinary, options.ffmpegBinary)
    if (probe.hasAudio && options.allowPassthroughWithAudio !== false && !options.stripAudio) {
      return { passthrough: true, reason: 'has-audio', buffer: inputBuf }
    }

    const cliBin = await resolveQuaLixCliBinary(options.cliBinary)
    const args: string[] = ['encode', inFile, outFile]

    const keyInterval = options.keyInterval ?? 24
    args.push('--key-interval', String(keyInterval))

    const mode: QuaLixRateModeOption = options.mode
      ?? (options.quality !== undefined ? 'lossless' : 'vbr')

    if (mode === 'perceptual') {
      args.push('--quality', 'perceptual')
      if (options.profile) {
        args.push('--profile', options.profile)
      }
    }
    else if (mode === 'lossless') {
      const q = options.quality ?? 0
      args.push('--quality', String(q))
      args.push('--profile', options.profile ?? 'compact')
    }
    else if (mode === 'cbr') {
      const rate = options.bitrate !== undefined
        ? formatBitrate(options.bitrate)
        : chooseDefaultVbrBitrate(probe)
      args.push('--cbr', rate)
      args.push('--profile', options.profile ?? 'fast')
    }
    else {
      // 'vbr' default: use explicit bitrate or size-calibrated default VBR target.
      const rate = options.bitrate !== undefined
        ? formatBitrate(options.bitrate)
        : chooseDefaultVbrBitrate(probe)
      args.push('--vbr', rate)
      args.push('--profile', options.profile ?? 'fast')
    }

    if (options.fps) {
      args.push('--fps', options.fps)
    }
    if (options.stream !== undefined) {
      args.push('--stream', String(options.stream))
    }
    if (options.inputAlpha) {
      args.push('--input-alpha', options.inputAlpha)
    }
    if (options.fieldOrder) {
      args.push('--field-order', options.fieldOrder)
    }

    const extraPaths = [options.ffmpegBinary && dirname(options.ffmpegBinary), options.ffprobeBinary && dirname(options.ffprobeBinary)]
      .filter((d): d is string => Boolean(d && d !== '.'))
    const env = extraPaths.length
      ? { ...process.env, PATH: `${extraPaths.join(process.platform === 'win32' ? ';' : ':')}:${process.env.PATH ?? ''}` }
      : process.env

    const res = await execBinary(cliBin, args, env)
    if (res.code !== 0 || !existsSync(outFile)) {
      throw new Error(`qualix encode failed (exit ${res.code}): ${res.stderr.trim() || res.stdout.trim()}`)
    }

    const encodedBytes = await readFile(outFile)
    const info = inspectQuaLix(encodedBytes)
    return {
      passthrough: false,
      buffer: encodedBytes,
      info,
    }
  }
  catch (err) {
    if (options.allowPassthroughOnEncodeError) {
      return {
        passthrough: true,
        reason: 'encode-error',
        buffer: inputBuf,
      }
    }
    throw err
  }
  finally {
    await rm(workDir, { recursive: true, force: true })
  }
}

function updateAssetWithQlx<T extends QuackAssetLike>(
  asset: T,
  buffer: Buffer,
  info: QuaLixHeaderInfo,
  originalSize: number,
  rewriteExtension: boolean,
): void {
  asset.content = buffer
  asset.size = buffer.length
  asset.hash = sha256Hex(buffer)
  asset.mimeType = QLX_MIME_TYPE
  asset.mediaMetadata = {
    ...(asset.mediaMetadata || {}),
    width: info.width,
    height: info.height,
    duration: info.durationSeconds,
    fps: info.fps,
    codec: 'qlx',
    hasAlpha: info.hasAlpha,
    hasAudio: false,
    format: 'QLX',
  }

  if (rewriteExtension) {
    asset.relativePath = replaceExt(asset.relativePath, '.qlx')
    asset.path = replaceExt(asset.path, '.qlx')
    asset.name = replaceExt(asset.name, '.qlx')
  }

  asset.pipeline = {
    kind: 'video',
    targetFormat: 'qlx',
    targetMimeType: QLX_MIME_TYPE,
    tool: 'qualix',
    originalSize,
    outputSize: buffer.length,
    savedBytes: originalSize - buffer.length,
  }
}

/**
 * Batch-transcode matching `video` assets in a Quack bundle into QLX v7 streams.
 */
export async function packVideoAssetsWithQuaLix<T extends QuackAssetLike>(
  assets: readonly T[],
  options: QuaLixQuackOptions = {},
): Promise<T[]> {
  if (options.enabled === false) {
    return [...assets]
  }
  const filterPaths = options.paths
  const result = assets.map(a => ({ ...a }))

  for (const asset of result) {
    if (asset.type !== 'video') {
      continue
    }
    if (
      filterPaths?.length
      && !filterPaths.some(p => asset.relativePath === p || asset.relativePath.startsWith(`${p}/`))
    ) {
      continue
    }
    if (asset.mediaMetadata?.hasAudio === true && options.allowPassthroughWithAudio !== false && !options.stripAudio) {
      continue
    }

    const rawBytes = asset.content
      ? Buffer.isBuffer(asset.content)
        ? asset.content
        : Buffer.from(asset.content.buffer, asset.content.byteOffset, asset.content.byteLength)
      : await readFile(asset.path)

    const originalSize = rawBytes.length
    const ext = extname(asset.name).toLowerCase() || '.mp4'
    const transcoded = await transcodeVideoBufferToQlx(rawBytes, ext, options)
    if (transcoded.passthrough || !transcoded.info) {
      continue
    }
    updateAssetWithQlx(asset, transcoded.buffer, transcoded.info, originalSize, options.rewriteExtension === true)
  }

  return result
}

/**
 * Ordinary Quack asset-bundling plugin for `.qlx` v7 video encoding.
 * Safe for all targets without introducing target-core dependencies.
 */
export class QuaLixPlugin {
  name = 'qua-lix'
  version = '0.1.0'
  private readonly options: QuaLixQuackOptions

  constructor(options: QuaLixQuackOptions = {}) {
    this.options = options
  }

  async processAsset(context: QuackAssetContextLike): Promise<void> {
    if (this.options.enabled === false || context.asset.type !== 'video') {
      return
    }
    const ext = extname(context.asset.name).toLowerCase()
    if (!context.asset.mimeType?.startsWith('video/') && !VIDEO_EXTS.has(ext)) {
      return
    }
    if (
      context.asset.mediaMetadata?.hasAudio === true
      && this.options.allowPassthroughWithAudio !== false
      && !this.options.stripAudio
    ) {
      return
    }

    const originalSize = context.buffer.length
    const transcoded = await transcodeVideoBufferToQlx(context.buffer, ext || '.mp4', this.options)
    if (transcoded.passthrough || !transcoded.info) {
      return
    }

    context.buffer = transcoded.buffer
    updateAssetWithQlx(
      context.asset,
      transcoded.buffer,
      transcoded.info,
      originalSize,
      this.options.rewriteExtension === true,
    )
    context.metadata.quaLix = context.asset.pipeline
  }
}
