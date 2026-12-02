// A C function pointer is a typed Wasm table entry. This tiny module gives
// the host callback its QlxReadAt signature without adding imports to the decoder:
// (module (import "h" "r" (func (param i32 i64 i32 i32) (result i32))) (export "r" (func 0)))
let readerType
function registerReader(table, read) {
  readerType ??= new WebAssembly.Module(Uint8Array.of(
    0, 97, 115, 109, 1, 0, 0, 0,
    1, 9, 1, 0x60, 4, 0x7f, 0x7e, 0x7f, 0x7f, 1, 0x7f, // function type
    2, 7, 1, 1, 104, 1, 114, 0, 0,                      // import h.r
    7, 5, 1, 1, 114, 0, 0,                               // export r
  ))
  const { r } = new WebAssembly.Instance(readerType, { h: { r: read } }).exports
  return table.grow(1, r)
}

// One runtime can own several independent clips. Keep the returned frame view
// only until the next decode, close, or linear-memory growth on this runtime.
export async function loadQuaLix(wasm) {
  const result = await WebAssembly.instantiate(wasm, {})
  const api = (result.instance ?? result).exports
  const readers = new Map()
  let callback
  let reading = false
  function checkAccess() {
    if (reading) throw new Error('Cannot re-enter this decoder runtime from a range read')
  }
  function read(context, offset, dest, count) {
    reading = true
    try {
      const target = new Uint8Array(api.memory.buffer, dest >>> 0, count)
      const n = readers.get(context >>> 0)(Number(offset), target)
      return Number.isInteger(n) && n >= 0 && n <= count ? n : -1
    } catch {
      return -1
    } finally {
      reading = false
    }
  }
  function open(size, bytes, readAt, budget) {
    checkAccess()
    if (!Number.isSafeInteger(budget) || budget <= 0 || budget > 0x7fffffff)
      throw new RangeError('Invalid working-set budget')
    if (bytes?.buffer === api.memory.buffer) bytes = bytes.slice()
    // u32 decoder pointer, 8 u32 metadata fields, 4 u32 frame fields.
    const slots = api.qlx_alloc(52) >>> 0
    if (!slots) throw new Error('Unable to allocate ABI slots')
    let data = 0
    let handle = 0
    const dispose = () => {
      if (handle) api.qlx_close(handle)
      if (data) api.qlx_free(data, size)
      readers.delete(slots)
      api.qlx_free(slots, 52)
      handle = 0
    }
    try {
      let status
      if (readAt) {
        callback ??= registerReader(api.__indirect_function_table, read)
        readers.set(slots, readAt)
        status = api.qlx_open_stream(callback, slots, BigInt(size), budget, 0, 0, slots, slots + 4)
      } else {
        data = api.qlx_alloc(size) >>> 0
        if (!data) throw new Error('Unable to allocate clip input')
        new Uint8Array(api.memory.buffer, data, size).set(bytes)
        status = api.qlx_open(data, size, budget, slots, slots + 4)
      }
      if (status) throw new Error('Invalid clip, read failure or insufficient decoder budget')
      const words = new Uint32Array(api.memory.buffer, slots, 9)
      handle = words[0]
      const [width, height, fpsNum, fpsDen, frames, keyInterval, color, dropBits] = words.subarray(1)
      return {
        info: Object.freeze({ width, height, fpsNum, fpsDen, frames, keyInterval, color, dropBits }),
        decode(index) {
          checkAccess()
          if (!handle) throw new Error('Decoder is closed')
          if (!Number.isInteger(index) || index < 0 || index >= frames) throw new RangeError('Frame outside clip')
          if (api.qlx_decode(handle, index, slots + 36)) throw new Error('Invalid frame packet or read failure')
          const [ptr, len, firstRow, endRow] = new Uint32Array(api.memory.buffer, slots + 36, 4)
          return { pixels: new Uint8Array(api.memory.buffer, ptr, len), firstRow, endRow }
        },
        close() {
          checkAccess()
          if (handle) dispose()
        },
      }
    } catch (error) {
      dispose()
      throw error
    }
  }
  return {
    open(bytes, budget = 160 * 1024 * 1024) {
      if (!(bytes instanceof Uint8Array) || !bytes.length || bytes.length > 0x7fffffff)
        throw new RangeError('Expected nonempty QLX bytes within wasm32 limits')
      return open(bytes.length, bytes, null, budget)
    },
    // readAt(offset, target) synchronously fills target and returns a byte count.
    openReader(size, readAt, budget = 160 * 1024 * 1024) {
      if (!Number.isSafeInteger(size) || size < 1 || typeof readAt !== 'function')
        throw new TypeError('Expected a positive member length and a synchronous range reader')
      return open(size, null, readAt, budget)
    },
  }
}
