// Compare the production SDK's in-memory and file-backed paths in a dedicated Worker.
// Usage: node browser-frames.mjs WASM CLIP EXPECTED_PACKED_RAW PLAYWRIGHT_ENTRY
import assert from 'node:assert/strict'
import { createHash } from 'node:crypto'
import { createReadStream } from 'node:fs'
import { open } from 'node:fs/promises'
import { createServer } from 'node:http'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const [wasm, clipPath, rawPath, playwright] = process.argv.slice(2)
const { chromium } = await import(pathToFileURL(resolve(playwright)))
const src = await open(rawPath)
const input = await open(clipPath)
const header = Buffer.alloc(32)
assert.equal((await input.read(header)).bytesRead, header.length)
await input.close()
const frame = Buffer.alloc(header.readUInt32LE(8) * header.readUInt32LE(12) * 4)
const frames = header.readUInt32LE(24)
const hashes = []
assert.equal((await src.stat()).size, frames * frame.length)
for (let i = 0; i < frames; i++) {
  let filled = 0
  while (filled < frame.length) {
    const { bytesRead } = await src.read(frame, filled, frame.length - filled)
    assert(bytesRead > 0)
    filled += bytesRead
  }
  hashes.push(createHash('sha256').update(frame).digest('hex'))
}
await src.close()

async function measure({ data: { mode, expected } }) {
  let access, clip
  try {
    const { loadQuaLix } = await import('/sdk.mjs')
    const runtime = await loadQuaLix(await (await fetch('/decoder.wasm')).arrayBuffer())
    const response = await fetch('/clip')
    let reads = 0, largest = 0
    if (mode === 'file') {
      const dir = await navigator.storage.getDirectory()
      const file = await dir.getFileHandle('clip', { create: true })
      await response.body.pipeTo(await file.createWritable())
      access = await file.createSyncAccessHandle()
      clip = runtime.openReader(access.getSize(), (at, dest) => {
        reads++
        largest = Math.max(largest, dest.length)
        return access.read(dest, { at })
      })
    } else {
      clip = runtime.open(new Uint8Array(await response.arrayBuffer()))
    }
    const { frames } = clip.info
    const intervals = []
    let heap
    // One-frame clips need a fresh decoder to measure a second reconstruction.
    for (let pass = 0; pass < (frames === 1 ? 1 : 3); pass++) {
      for (let i = 0; i < frames; i++) {
        const start = performance.now()
        const { pixels } = clip.decode(i)
        intervals.push((performance.now() - start) * 1e6)
        heap = pixels.buffer.byteLength
      }
    }
    intervals.sort((a, b) => a - b)
    for (const i of [...Array(frames).keys(), frames - 1, 0, Math.min(1, frames - 1)]) {
      const digest = await crypto.subtle.digest('SHA-256', clip.decode(i).pixels)
      const hex = Array.from(new Uint8Array(digest), x => x.toString(16).padStart(2, '0')).join('')
      if (hex !== expected[i]) throw Error('Unexpected decoded frame ' + i)
    }
    self.postMessage({ frames, samples: intervals.length, linear_memory_bytes: heap,
      p99_ns: Math.round(intervals[Math.ceil(intervals.length * .99) - 1]),
      decode_sum_ns: Math.round(intervals.reduce((a, b) => a + b, 0)),
      read_calls: reads, max_requested_bytes: largest, all_frame_hashes_verified: true, seek_checks: 3 })
  } catch (error) {
    self.postMessage({ error: String(error) })
  } finally {
    clip?.close()
    access?.close()
  }
}

const files = new Map([['/clip', clipPath], ['/decoder.wasm', wasm],
  ['/sdk.mjs', new URL('../../bindings/web/qualix.mjs', import.meta.url)]])
const server = createServer((req, res) => {
  if (req.url === '/') return res.end('<!doctype html><title>QuaLix test</title>')
  if (req.url === '/worker.js') {
    return res.writeHead(200, { 'Content-Type': 'text/javascript' }).end('self.onmessage = ' + measure.toString())
  }
  if (!files.has(req.url)) return res.writeHead(404).end()
  res.setHeader('Content-Type', req.url === '/sdk.mjs' ? 'text/javascript' : 'application/octet-stream')
  createReadStream(files.get(req.url)).on('error', () => res.destroy()).pipe(res)
})
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
let browser
try {
  browser = await chromium.launch({ headless: true, executablePath: process.env.CHROME_BIN })
  const page = await browser.newPage()
  await page.goto('http://127.0.0.1:' + server.address().port)
  const results = { browser: browser.version() }
  for (const mode of ['memory', 'file']) {
    results[mode] = await page.evaluate(({ mode, expected }) => new Promise((resolve, reject) => {
      const worker = new Worker('/worker.js', { type: 'module' })
      worker.onerror = e => { worker.terminate(); reject(new Error(e.message)) }
      worker.onmessage = ({ data }) => {
        worker.terminate()
        if (data.error) reject(new Error(data.error))
        else resolve(data)
      }
      worker.postMessage({ mode, expected })
    }), { mode, expected: hashes })
  }
  console.log(JSON.stringify(results))
} finally {
  await browser?.close()
  server.close()
}
