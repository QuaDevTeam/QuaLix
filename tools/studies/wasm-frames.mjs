// Node/V8 host for the production WebAssembly SDK, including its input copy.
import { createHash } from 'node:crypto'
import { readFile } from 'node:fs/promises'
import { closeSync, openSync, readSync, statSync } from 'node:fs'
import { loadQuaLix } from '../../bindings/web/qualix.mjs'

const [wasm, file, passes = '3', mode = 'memory'] = process.argv.slice(2)
const count = Number(passes)
if (!Number.isSafeInteger(count) || count < 1) throw new RangeError('Invalid pass count')
if (!['memory', 'file'].includes(mode)) throw new TypeError('Use memory or file')
const runtime = await loadQuaLix(await readFile(wasm))
const size = statSync(file).size
const fd = mode === 'file' ? openSync(file, 'r') : null
const bytes = fd === null ? await readFile(file) : null
const open = () => bytes ? runtime.open(bytes) : runtime.openReader(size,
  (offset, dest) => readSync(fd, dest, 0, dest.length, offset))
let clip
try {
  clip = open()
  const { frames } = clip.info
  const times = []
  let heap
  for (let pass = 0; pass < count; pass++) {
    if (pass && frames === 1) { clip.close(); clip = open() }
    for (let i = 0; i < frames; i++) {
      const start = performance.now()
      const { pixels } = clip.decode(i)
      times.push((performance.now() - start) * 1e6)
      heap = pixels.buffer.byteLength
    }
  }
  // Read every reconstructed byte in a separate pass, outside the timer.
  const hash = createHash('sha256')
  for (let i = 0; i < frames; i++) hash.update(clip.decode(i).pixels)
  times.sort((a, b) => a - b)
  const percentile = p => Math.round(times[Math.ceil(times.length * p) - 1])
  console.log(JSON.stringify({
    frames, samples: times.length, p50_ns: percentile(0.50), p95_ns: percentile(0.95),
    p99_ns: percentile(0.99), decode_sum_ns: Math.round(times.reduce((a, b) => a + b, 0)),
    linear_memory_bytes: heap, encoded_bytes: size, input: mode, decoded_sha256: hash.digest('hex'),
    node: process.version, v8: process.versions.v8,
  }))
} finally {
  clip?.close()
  if (fd !== null) closeSync(fd)
}
