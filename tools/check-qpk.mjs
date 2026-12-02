// Exercise the sibling checkout's public Quack bundler and reader on all five
// asset targets. The packaged bytes are also decoded through the WASM ABI.
import assert from 'node:assert/strict'
import { cp, mkdir, mkdtemp, readdir, readFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { pathToFileURL } from 'node:url'
import { loadQuaLix } from '../bindings/web/qualix.mjs'

const [clip, wasm, engine = '../QuaEngine'] = process.argv.slice(2)
if (!clip || !wasm) throw new Error('usage: node tools/check-qpk.mjs CLIP WASM [QuaEngine]')
const quack = resolve(engine, 'packages/build/quack/dist')
const { QuackBundler } = await import(pathToFileURL(join(quack, 'index.js')))
const { readQpkBundle } = await import(pathToFileURL(join(quack, 'qpk-reader.js')))
const original = await readFile(clip)
const runtime = await loadQuaLix(await readFile(wasm))
const folder = await mkdtemp(join(tmpdir(), 'qualix-qpk-'))
try {
  const source = join(folder, 'source')
  await mkdir(join(source, 'video'), { recursive: true })
  await cp(clip, join(source, 'video', 'movie.qlx'))
  for (const platform of ['web', 'native', 'cocos', 'godot', 'unity']) {
    const output = join(folder, platform + '.qpk')
    const config = {
      source, output, format: 'qpk', compression: { algorithm: 'none' },
      assetTarget: { name: platform, platform },
    }
    await new QuackBundler(config).bundle('qualix-media')
    const files = (await readdir(folder)).filter(name => name.startsWith(platform + '.') && name.endsWith('.qpk'))
    assert.equal(files.length, 1)
    const pack = await readQpkBundle(join(folder, files[0]))
    const bytes = pack.assets.get('assets/video/movie.qlx')
    assert.deepEqual(bytes, original)
    assert.equal(pack.manifest.assetTarget.platform, platform)
    const stream = runtime.open(bytes)
    try {
      assert.equal(stream.decode(stream.info.frames - 1).pixels.length, stream.info.width * stream.info.height * 4)
    } finally {
      stream.close()
    }
    console.log('Verified QLX member for ' + platform)
  }
} finally {
  await rm(folder, { recursive: true, force: true })
}
