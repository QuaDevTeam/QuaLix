import { QUALIX_WASM_BASE64, QUALIX_WASM_BYTE_LENGTH } from './wasm-binary.generated.js'

export interface QuaLixWasmExports extends WebAssembly.Exports {
  memory: WebAssembly.Memory
  __indirect_function_table: WebAssembly.Table
  qlx_alloc: (len: number) => number
  qlx_free: (ptr: number, len: number) => void
  qlx_probe: (bytesPtr: number, len: number, outInfoPtr: number) => number
  qlx_open: (
    bytesPtr: number,
    len: number,
    budget: number,
    outDecoderPtr: number,
    outInfoPtr: number,
  ) => number
  qlx_open_into: (
    bytesPtr: number,
    len: number,
    budget: number,
    pixelsPtr: number,
    pixelsSize: number,
    outDecoderPtr: number,
    outInfoPtr: number,
  ) => number
  qlx_open_stream: (
    readAtCallback: number,
    contextPtr: number,
    length: bigint,
    budget: number,
    pixelsPtr: number,
    pixelsSize: number,
    outDecoderPtr: number,
    outInfoPtr: number,
  ) => number
  qlx_decode: (decoderPtr: number, frameNumber: number, outFramePtr: number) => number
  qlx_close: (decoderPtr: number) => void
}

let cachedWasmBytes: Uint8Array | undefined
let cachedInstance: QuaLixWasmExports | undefined
let pendingInstance: Promise<QuaLixWasmExports> | undefined

function decodeBase64Universal(b64: string, expectedLength: number): Uint8Array {
  const g = globalThis as { Buffer?: { from?: (s: string, enc: string) => Uint8Array } }
  if (g.Buffer && typeof g.Buffer.from === 'function') {
    const buf = g.Buffer.from(b64, 'base64')
    return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength)
  }
  const bin = atob(b64)
  const out = new Uint8Array(bin.length || expectedLength)
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i)
  }
  return out
}

/**
 * Return the decoded `qualix_decoder.wasm` binary embedded inline in `@quajs/qualix`.
 */
export function getQuaLixWasmBytes(): Uint8Array {
  if (!cachedWasmBytes) {
    cachedWasmBytes = decodeBase64Universal(QUALIX_WASM_BASE64, QUALIX_WASM_BYTE_LENGTH)
  }
  return cachedWasmBytes
}

/**
 * Instantiate the cleanroom QuaLix WebAssembly decoder asynchronously once and memoize it.
 */
export async function initQuaLixWasm(): Promise<QuaLixWasmExports> {
  if (cachedInstance) {
    return cachedInstance
  }
  if (!pendingInstance) {
    pendingInstance = (async () => {
      const bytes = getQuaLixWasmBytes()
      const copy = new Uint8Array(bytes.byteLength)
      copy.set(bytes)
      const instantiated = await WebAssembly.instantiate(copy.buffer, {})
      cachedInstance = instantiated.instance.exports as QuaLixWasmExports
      return cachedInstance
    })()
  }
  return pendingInstance
}

/**
 * Synchronously instantiate the cleanroom QuaLix WASM exports where supported (Node.js / Worker).
 */
export function getQuaLixWasmSync(): QuaLixWasmExports {
  if (cachedInstance) {
    return cachedInstance
  }
  const bytes = getQuaLixWasmBytes()
  const copy = new Uint8Array(bytes.byteLength)
  copy.set(bytes)
  const mod = new WebAssembly.Module(copy.buffer)
  const instance = new WebAssembly.Instance(mod, {})
  cachedInstance = instance.exports as QuaLixWasmExports
  return cachedInstance
}
