// Check the SDK's packed bytes and colour metadata in a nonsequential read.
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { loadQuaLix } from '../../bindings/web/qualix.mjs'

const [wasm, file, raw, color] = process.argv.slice(2)
const runtime = await loadQuaLix(await readFile(wasm))
const bytes = await readFile(file)
const clip = runtime.open(bytes)
const ranged = runtime.openReader(bytes.length, (offset, dest) => {
  const part = bytes.subarray(offset, offset + Math.min(8191, dest.length))
  dest.set(part)
  return part.length
})
try {
  assert.equal(clip.info.color, Number(color))
  assert.deepEqual(clip.info, ranged.info)
  const { width, height, frames } = clip.info
  const source = await readFile(raw)
  const stride = width * height * 4
  assert.equal(source.length, frames * stride)
  for (const index of [...Array(frames).keys(), frames - 1, 0, Math.min(1, frames - 1)]) {
    const original = source.subarray(index * stride, (index + 1) * stride)
    assert(Buffer.from(clip.decode(index).pixels).equals(original))
    assert(Buffer.from(ranged.decode(index).pixels).equals(original))
  }
  for (const read of [() => -1, () => 0, (_, dest) => dest.length + 1, () => clip.close()])
    assert.throws(() => runtime.openReader(bytes.length, read))
  assert(Buffer.from(clip.decode(0).pixels).equals(source.subarray(0, stride)))
} finally {
  ranged.close()
  clip.close()
}
