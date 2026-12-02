import type { QuaLixColorProfile, QuaLixHeaderInfo } from './header.js'
import type { QuaLixWasmExports } from './wasm-loader.js'
import {
  colorCodeToProfile,
  colorProfileToCode,
  inspectQuaLix,
  isQuaLix,
  QLX_ADAPTIVE_QUANTIZATION,
  QLX_DEFAULT_BUDGET,
  QLX_FORMAT_VERSION,
  QLX_HEADER_SIZE,
  QLX_MAGIC,
  QLX_MAX_DIMENSION,
  QLX_MAX_FRAMES,
  QLX_MAX_PIXELS,
  QLX_MIME_TYPE,
  QLX_SIGNATURE_ASCII,
} from './header.js'
import { getQuaLixWasmBytes, getQuaLixWasmSync, initQuaLixWasm } from './wasm-loader.js'

export {
  colorCodeToProfile,
  colorProfileToCode,
  getQuaLixWasmBytes,
  getQuaLixWasmSync,
  initQuaLixWasm,
  inspectQuaLix,
  isQuaLix,
  QLX_ADAPTIVE_QUANTIZATION,
  QLX_DEFAULT_BUDGET,
  QLX_FORMAT_VERSION,
  QLX_HEADER_SIZE,
  QLX_MAGIC,
  QLX_MAX_DIMENSION,
  QLX_MAX_FRAMES,
  QLX_MAX_PIXELS,
  QLX_MIME_TYPE,
  QLX_SIGNATURE_ASCII,
}
export type {
  QuaLixColorProfile,
  QuaLixHeaderInfo,
  QuaLixQuantizationMode,
} from './header.js'

export interface QuaLixDecodedFrame {
  index: number
  width: number
  height: number
  color: QuaLixColorProfile
  colorCode: 1 | 2 | 3
  /**
   * Direct view into WebAssembly linear memory (`width * height * 4` bytes).
   * Valid only until the next `decode()`, `close()`, or linear-memory allocation on this runtime.
   */
  pixels: Uint8Array
  firstRow: number
  endRow: number
  /**
   * Return an owned RGBA8 buffer suitable for 8-bit SDR canvas upload (unpacking 10-bit PQ/HLG when HDR).
   */
  toRgba8: (target?: Uint8ClampedArray) => Uint8ClampedArray
}

export interface QuaLixClipHandle {
  readonly info: QuaLixHeaderInfo
  decode: (index: number) => QuaLixDecodedFrame
  close: () => void
}

export type QuaLixRangeReadFn = (offset: number, target: Uint8Array) => number

export interface QuaLixRuntime {
  open: (bytes: Uint8Array, budget?: number) => QuaLixClipHandle
  openReader: (size: number, readAt: QuaLixRangeReadFn, budget?: number) => QuaLixClipHandle
}

const runtimeCache = new WeakMap<QuaLixWasmExports, QuaLixRuntime>()
let readerAdapterModule: WebAssembly.Module | undefined

function registerReaderCallback(
  table: WebAssembly.Table,
  readFn: (context: number, offset: bigint, dest: number, count: number) => number,
): number {
  readerAdapterModule ??= new WebAssembly.Module(Uint8Array.of(
    0, 97, 115, 109, 1, 0, 0, 0,
    1, 9, 1, 0x60, 4, 0x7F, 0x7E, 0x7F, 0x7F, 1, 0x7F,
    2, 7, 1, 1, 104, 1, 114, 0, 0,
    7, 5, 1, 1, 114, 0, 0,
  ))
  const instance = new WebAssembly.Instance(readerAdapterModule, { h: { r: readFn } })
  const exported = instance.exports.r
  return table.grow(1, exported)
}

/**
 * Unpack little-endian `R10G10B10A2` pixels into 8-bit `RGBA8` (`Uint8ClampedArray`) for previewing HDR clips on SDR 2D surfaces.
 */
export function unpackRgb10A2ToRgba8(src: Uint8Array, pixelCount: number, dst?: Uint8ClampedArray): Uint8ClampedArray {
  const needed = pixelCount * 4
  const out = dst && dst.length === needed ? dst : new Uint8ClampedArray(needed)
  const words = new Uint32Array(src.buffer, src.byteOffset, Math.floor(src.byteLength / 4))
  for (let i = 0; i < pixelCount; i++) {
    const word = words[i]!
    const off = i * 4
    out[off] = (word >>> 2) & 0xFF
    out[off + 1] = (word >>> 12) & 0xFF
    out[off + 2] = (word >>> 22) & 0xFF
    const a2 = (word >>> 30) & 0x03
    out[off + 3] = a2 * 85
  }
  return out
}

function buildRuntimeFromExports(api: QuaLixWasmExports): QuaLixRuntime {
  const existing = runtimeCache.get(api)
  if (existing) {
    return existing
  }

  const readers = new Map<number, QuaLixRangeReadFn>()
  let callbackIndex: number | undefined
  let reading = false

  function assertNotReentering() {
    if (reading) {
      throw new Error('Cannot re-enter QuaLix decoder runtime inside a range read callback')
    }
  }

  function rangeBridge(context: number, offset: bigint, dest: number, count: number): number {
    reading = true
    try {
      const target = new Uint8Array(api.memory.buffer, dest >>> 0, count)
      const fn = readers.get(context >>> 0)
      if (!fn) {
        return -1
      }
      const n = fn(Number(offset), target)
      return Number.isInteger(n) && n >= 0 && n <= count ? n : -1
    }
    catch {
      return -1
    }
    finally {
      reading = false
    }
  }

  function openClip(
    size: number,
    bytes: Uint8Array | null,
    readAt: QuaLixRangeReadFn | null,
    budget: number,
  ): QuaLixClipHandle {
    assertNotReentering()
    if (!Number.isSafeInteger(budget) || budget <= 0 || budget > 0x7FFFFFFF) {
      throw new RangeError('Invalid QuaLix working-set budget')
    }
    let sourceSlice = bytes
    if (sourceSlice && sourceSlice.buffer === api.memory.buffer) {
      sourceSlice = sourceSlice.slice()
    }
    // 1 u32 decoder pointer + 8 u32 info fields + 4 u32 frame fields = 52 bytes
    const slots = api.qlx_alloc(52) >>> 0
    if (!slots) {
      throw new Error('Unable to allocate QuaLix ABI slots in WASM')
    }
    let dataPtr = 0
    let handle = 0
    const dispose = () => {
      if (handle) {
        api.qlx_close(handle)
        handle = 0
      }
      if (dataPtr) {
        api.qlx_free(dataPtr, size)
        dataPtr = 0
      }
      readers.delete(slots)
      api.qlx_free(slots, 52)
    }

    try {
      let status: number
      if (readAt) {
        callbackIndex ??= registerReaderCallback(api.__indirect_function_table, rangeBridge)
        readers.set(slots, readAt)
        status = api.qlx_open_stream(callbackIndex, slots, BigInt(size), budget, 0, 0, slots, slots + 4)
      }
      else {
        dataPtr = api.qlx_alloc(size) >>> 0
        if (!dataPtr) {
          throw new Error('Unable to allocate QuaLix clip input buffer in WASM')
        }
        new Uint8Array(api.memory.buffer, dataPtr, size).set(sourceSlice!)
        status = api.qlx_open(dataPtr, size, budget, slots, slots + 4)
      }

      if (status !== 0) {
        throw new Error('Invalid QLX v7 bitstream, read failure, or insufficient working-set budget')
      }

      const words = new Uint32Array(api.memory.buffer, slots, 9)
      handle = words[0]!
      const width = words[1]!
      const height = words[2]!
      const fpsNum = words[3]!
      const fpsDen = words[4]!
      const frames = words[5]!
      const keyInterval = words[6]!
      const colorCode = words[7]! as 1 | 2 | 3
      const dropBits = words[8]!
      const color = colorCodeToProfile(colorCode)
      const fps = fpsNum / fpsDen
      const durationSeconds = (frames * fpsDen) / fpsNum

      const info: QuaLixHeaderInfo = Object.freeze({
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
        quantization: dropBits === 0
          ? 'lossless'
          : dropBits === QLX_ADAPTIVE_QUANTIZATION
            ? 'adaptive'
            : 'near-lossless',
        isHdr: color !== 'srgb8',
        hasAlpha: true,
        encodedBytes: size,
      })

      return {
        info,
        decode(index: number): QuaLixDecodedFrame {
          assertNotReentering()
          if (!handle) {
            throw new Error('QuaLix decoder handle is closed')
          }
          if (!Number.isInteger(index) || index < 0 || index >= frames) {
            throw new RangeError(`Frame index ${index} out of bounds [0, ${frames})`)
          }
          if (api.qlx_decode(handle, index, slots + 36) !== 0) {
            throw new Error(`Failed to decode QLX frame ${index}`)
          }
          const frameWords = new Uint32Array(api.memory.buffer, slots + 36, 4)
          const ptr = frameWords[0]!
          const len = frameWords[1]!
          const firstRow = frameWords[2]!
          const endRow = frameWords[3]!
          const pixels = new Uint8Array(api.memory.buffer, ptr, len)
          return {
            index,
            width,
            height,
            color,
            colorCode,
            pixels,
            firstRow,
            endRow,
            toRgba8(target?: Uint8ClampedArray): Uint8ClampedArray {
              if (colorCode === 1) {
                if (target && target.length === len) {
                  target.set(pixels)
                  return target
                }
                return new Uint8ClampedArray(pixels)
              }
              return unpackRgb10A2ToRgba8(pixels, width * height, target)
            },
          }
        },
        close() {
          assertNotReentering()
          if (handle) {
            dispose()
          }
        },
      }
    }
    catch (err) {
      dispose()
      throw err
    }
  }

  const runtime: QuaLixRuntime = {
    open(bytes: Uint8Array, budget = QLX_DEFAULT_BUDGET): QuaLixClipHandle {
      if (!(bytes instanceof Uint8Array) || bytes.byteLength === 0 || bytes.byteLength > 0x7FFFFFFF) {
        throw new RangeError('Expected nonempty QLX Uint8Array within wasm32 limits')
      }
      inspectQuaLix(bytes)
      return openClip(bytes.byteLength, bytes, null, budget)
    },
    openReader(size: number, readAt: QuaLixRangeReadFn, budget = QLX_DEFAULT_BUDGET): QuaLixClipHandle {
      if (!Number.isSafeInteger(size) || size < QLX_HEADER_SIZE || typeof readAt !== 'function') {
        throw new TypeError('Expected valid QLX stream size and synchronous range reader function')
      }
      return openClip(size, null, readAt, budget)
    },
  }

  runtimeCache.set(api, runtime)
  return runtime
}

/**
 * Load and cache the cleanroom QuaLix WebAssembly decoder runtime asynchronously.
 */
export async function loadQuaLixRuntime(): Promise<QuaLixRuntime> {
  return buildRuntimeFromExports(await initQuaLixWasm())
}

/**
 * Synchronously obtain the QuaLix WASM decoder runtime where supported (Node.js / Worker).
 */
export function getQuaLixRuntimeSync(): QuaLixRuntime {
  return buildRuntimeFromExports(getQuaLixWasmSync())
}

/**
 * Open a `.qlx` v7 buffer in WASM with optional working-set budget.
 */
export async function openQuaLix(
  bytes: Uint8Array,
  budget = QLX_DEFAULT_BUDGET,
): Promise<QuaLixClipHandle> {
  const runtime = await loadQuaLixRuntime()
  return runtime.open(bytes, budget)
}

/**
 * Decode a single frame from an encoded `.qlx` v7 buffer and return an owned RGBA8 buffer + metadata.
 */
export async function decodeQuaLixFrame(
  bytes: Uint8Array,
  frameIndex = 0,
  budget = QLX_DEFAULT_BUDGET,
): Promise<{ info: QuaLixHeaderInfo, frameIndex: number, rgba8: Uint8ClampedArray }> {
  const clip = await openQuaLix(bytes, budget)
  try {
    const frame = clip.decode(frameIndex)
    return {
      info: clip.info,
      frameIndex,
      rgba8: frame.toRgba8(),
    }
  }
  finally {
    clip.close()
  }
}
