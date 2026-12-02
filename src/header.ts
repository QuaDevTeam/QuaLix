export const QLX_SIGNATURE_ASCII = 'QLX'
export const QLX_FORMAT_VERSION = 7
export const QLX_HEADER_SIZE = 32
export const QLX_MAX_FRAMES = 1 << 24
export const QLX_MAX_DIMENSION = 16384
export const QLX_MAX_PIXELS = 64 * 1024 * 1024
export const QLX_DEFAULT_BUDGET = 160 * 1024 * 1024
export const QLX_ADAPTIVE_QUANTIZATION = 255
export const QLX_MIME_TYPE = 'video/x-qualix'
export const QLX_MAGIC = new Uint8Array([0x51, 0x4C, 0x58, QLX_FORMAT_VERSION])

export type QuaLixColorProfile = 'srgb8' | 'pq10' | 'hlg10'
export type QuaLixQuantizationMode = 'lossless' | 'near-lossless' | 'adaptive'

export interface QuaLixHeaderInfo {
  format: 'QLX'
  version: typeof QLX_FORMAT_VERSION
  headerSize: typeof QLX_HEADER_SIZE
  width: number
  height: number
  fpsNum: number
  fpsDen: number
  fps: number
  frames: number
  durationSeconds: number
  durationMs: number
  keyInterval: number
  color: QuaLixColorProfile
  colorCode: 1 | 2 | 3
  dropBits: number
  quantization: QuaLixQuantizationMode
  isHdr: boolean
  hasAlpha: true
  encodedBytes: number
}

function toUint8View(input: ArrayBufferView | ArrayBuffer): Uint8Array {
  if (input instanceof Uint8Array) {
    return input
  }
  if (ArrayBuffer.isView(input)) {
    return new Uint8Array(input.buffer, input.byteOffset, input.byteLength)
  }
  return new Uint8Array(input)
}

/**
 * Convert raw color profile byte (`1` = sRGB8, `2` = PQ10, `3` = HLG10) to canonical name.
 */
export function colorCodeToProfile(code: number): QuaLixColorProfile {
  switch (code) {
    case 1:
      return 'srgb8'
    case 2:
      return 'pq10'
    case 3:
      return 'hlg10'
    default:
      throw new Error(`Unknown QuaLix color profile code: ${code}`)
  }
}

/**
 * Convert color profile name to wire byte (`1 | 2 | 3`).
 */
export function colorProfileToCode(color: QuaLixColorProfile): 1 | 2 | 3 {
  switch (color) {
    case 'srgb8':
      return 1
    case 'pq10':
      return 2
    case 'hlg10':
      return 3
  }
}

/**
 * Fast signature check for QLX v7 streams (`51 4C 58 07`).
 * Zero WASM or DOM dependencies; safe in bare JS/QuickJS realms.
 */
export function isQuaLix(input: ArrayBufferView | ArrayBuffer): boolean {
  const bytes = toUint8View(input)
  return bytes.byteLength >= 4
    && bytes[0] === 0x51
    && bytes[1] === 0x4C
    && bytes[2] === 0x58
    && bytes[3] === QLX_FORMAT_VERSION
}

/**
 * Pure-JS 32-byte header inspection for QLX v7 payloads without instantiating WASM.
 * Rejects any non-v7 bitstream version explicitly per the single-version specification.
 */
export function inspectQuaLix(input: ArrayBufferView | ArrayBuffer): QuaLixHeaderInfo {
  const bytes = toUint8View(input)
  if (bytes.byteLength < QLX_HEADER_SIZE) {
    throw new Error(`Truncated QuaLix (.qlx) buffer: expected >= ${QLX_HEADER_SIZE} bytes, got ${bytes.byteLength}`)
  }
  if (bytes[0] !== 0x51 || bytes[1] !== 0x4C || bytes[2] !== 0x58) {
    throw new Error('Invalid QuaLix (.qlx) signature')
  }
  const version = bytes[3]!
  if (version !== QLX_FORMAT_VERSION) {
    throw new Error(`Unsupported QuaLix bitstream version ${version}; expected version ${QLX_FORMAT_VERSION}`)
  }
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength)
  const headerSize = view.getUint16(4, true)
  if (headerSize !== QLX_HEADER_SIZE) {
    throw new Error(`Unsupported QuaLix header size ${headerSize}; expected ${QLX_HEADER_SIZE}`)
  }
  const colorCode = view.getUint8(6) as 1 | 2 | 3
  const color = colorCodeToProfile(colorCode)
  const dropBits = view.getUint8(7)
  if (dropBits > 4 && dropBits !== QLX_ADAPTIVE_QUANTIZATION) {
    throw new Error(`Invalid QuaLix quantization field: ${dropBits}`)
  }

  const width = view.getUint32(8, true)
  const height = view.getUint32(12, true)
  const fpsNum = view.getUint32(16, true)
  const fpsDen = view.getUint32(20, true)
  const frames = view.getUint32(24, true)
  const keyInterval = view.getUint32(28, true)

  if (
    width === 0 || height === 0
    || width > QLX_MAX_DIMENSION || height > QLX_MAX_DIMENSION
    || width * height > QLX_MAX_PIXELS
  ) {
    throw new Error(`QuaLix dimensions outside limits: ${width}x${height}`)
  }
  if (fpsNum === 0 || fpsDen === 0 || frames === 0 || frames > QLX_MAX_FRAMES || keyInterval === 0 || keyInterval > 240) {
    throw new Error('Invalid QuaLix frame rate, frame count, or key interval')
  }

  const fps = fpsNum / fpsDen
  const durationSeconds = (frames * fpsDen) / fpsNum
  const quantization: QuaLixQuantizationMode = dropBits === 0
    ? 'lossless'
    : dropBits === QLX_ADAPTIVE_QUANTIZATION
      ? 'adaptive'
      : 'near-lossless'

  return {
    format: 'QLX',
    version: QLX_FORMAT_VERSION,
    headerSize: QLX_HEADER_SIZE,
    width,
    height,
    fpsNum,
    fpsDen,
    fps,
    frames,
    durationSeconds,
    durationMs: durationSeconds * 1000,
    keyInterval,
    color,
    colorCode,
    dropBits,
    quantization,
    isHdr: color !== 'srgb8',
    hasAlpha: true,
    encodedBytes: bytes.byteLength,
  }
}
