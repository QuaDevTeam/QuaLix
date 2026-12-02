// Run on a built Creator Web export with the real 'cc' SystemJS module.
import assert from 'node:assert/strict'
import { createServer } from 'node:http'
import { readFile } from 'node:fs/promises'
import { extname, resolve, sep } from 'node:path'
import { pathToFileURL } from 'node:url'

const [root, clip, raw, wasm, adapter, playwright] = process.argv.slice(2)
if (!playwright) throw new Error('usage: node creator-web.mjs CREATOR_WEB QLX RAW WASM SYSTEMJS_ADAPTER PLAYWRIGHT_ENTRY')
const { chromium } = await import(pathToFileURL(resolve(playwright)))
const files = new Map([
  ['/clip.qlx', clip], ['/ref.raw', raw], ['/decoder.wasm', wasm], ['/creator-adapter.js', adapter],
  ['/qualix.mjs', new URL('../../bindings/web/qualix.mjs', import.meta.url)],
])
const types = { '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm',
  '.html': 'text/html', '.json': 'application/json', '.css': 'text/css' }
const server = createServer(async (req, res) => {
  try {
    const pathname = new URL(req.url, 'http://localhost').pathname
    const path = resolve(root, '.' + (pathname === '/' ? '/index.html' : pathname))
    if (!path.startsWith(resolve(root) + sep)) throw Error()
    const body = await readFile(files.get(pathname) ?? path)
    res.writeHead(200, { 'Content-Type': types[extname(pathname)] ?? (pathname === '/' ? 'text/html' : 'application/octet-stream') }).end(body)
  } catch { res.writeHead(404).end() }
})
await new Promise(resolve => server.listen(0, '127.0.0.1', resolve))
let browser
try {
  browser = await chromium.launch({ executablePath: process.env.CHROME_BIN, headless: true,
    args: ['--enable-webgl', '--use-angle=swiftshader', '--enable-unsafe-swiftshader'] })
  const page = await browser.newPage()
  await page.goto('http://127.0.0.1:' + server.address().port)
  await page.evaluate(async () => { window.qualixTestEngine = await System.import('cc') })
  await page.waitForFunction(() => !!window.qualixTestEngine.director.root?.device)
  const matches = await page.evaluate(async () => {
    const [cc, { createQuaLixSpriteTexture }, { loadQuaLix }] = await Promise.all([
      System.import('cc'), System.import('/creator-adapter.js'), import('/qualix.mjs'),
    ])
    const load = async path => new Uint8Array(await (await fetch(path)).arrayBuffer())
    const runtime = await loadQuaLix(await load('/decoder.wasm'))
    const clip = runtime.open(await load('/clip.qlx'))
    const raw = await load('/ref.raw')
    const sprite = createQuaLixSpriteTexture(clip)
    const { width, height, frames } = clip.info
    const region = new cc.gfx.BufferTextureCopy()
    Object.assign(region.texExtent, { width, height, depth: 1 })
    const dest = new Uint8Array(width * height * 4)
    try {
      for (const i of [frames - 1, 0, 1, frames - 1]) {
        sprite.update(i)
        await cc.director.root.device.copyTextureToBuffers(sprite.texture.getGFXTexture(), [dest], [region])
        if (!dest.every((v,j) => v === raw[i*dest.length+j])) return false
      }
      return true
    } finally { sprite.texture.destroy(); clip.close() }
  })
  assert(matches, 'Creator texture readback differs from source')
  console.log('Chromium WASM, Creator texture upload and readback matched RGBA reference')
} finally {
  await browser?.close()
  server.close()
}
