import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { existsSync } from 'node:fs'
import { mkdtemp, readFile, rm } from 'node:fs/promises'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import {
  decodeQuaLixFrame,
  getQuaLixRuntimeSync,
  inspectQuaLix,
  isQuaLix,
  openQuaLix,
  QLX_FORMAT_VERSION,
  QLX_MIME_TYPE,
  unpackRgb10A2ToRgba8,
} from '../src/index.js'
import { packVideoAssetsWithQuaLix, resolveQuaLixCliBinary } from '../src/quack.js'
import { attachQuaLixToVideoElement, QuaLixCanvasPlayer } from '../src/web.js'

const ROOT_DIR = resolve(fileURLToPath(new URL('..', import.meta.url)))

function makeRawClip(width: number, height: number, frames: number, hdr = false): Uint8Array {
  const out = new Uint8Array(width * height * frames * 4)
  for (let f = 0; f < frames; f++) {
    for (let y = 0; y < height; y++) {
      for (let x = 0; x < width; x++) {
        const off = ((f * height + y) * width + x) * 4
        if (!hdr) {
          out[off] = (x * 5 + f * 17) & 0xFF
          out[off + 1] = (y * 7 + f * 9) & 0xFF
          out[off + 2] = ((x ^ y) * 3 + f * 13) & 0xFF
          out[off + 3] = x < 8 && y < 8 ? 192 : 255
        }
        else {
          const r = ((x * 23 + f * 31) % 1024) & 0x3FF
          const g = ((y * 29 + f * 17) % 1024) & 0x3FF
          const b = (((x + y) * 19 + f * 11) % 1024) & 0x3FF
          const a = (x < 8 && y < 8 ? 2 : 3) & 0x03
          const word = (r | (g << 10) | (b << 20) | (a << 30)) >>> 0
          out[off] = word & 0xFF
          out[off + 1] = (word >>> 8) & 0xFF
          out[off + 2] = (word >>> 16) & 0xFF
          out[off + 3] = (word >>> 24) & 0xFF
        }
      }
    }
  }
  return out
}

describe('@quajs/qualix header, WASM decoder, web player, and Quack pipeline', () => {
  it('parses QLX headers and rejects unsupported signatures or malformed headers', async () => {
    const work = await mkdtemp(join(tmpdir(), 'qualix-test-hdr-'))
    try {
      const cli = await resolveQuaLixCliBinary()
      const rawPath = join(work, 'clip.raw')
      const qlxPath = join(work, 'clip.qlx')
      execFileSync(cli, ['synth', rawPath, '64', '48', '8', 'srgb8', 'ui'])
      execFileSync(cli, ['encode-raw', rawPath, qlxPath, '64', '48', '30', 'srgb8', '4', '0', 'compact'])
      const qlxBytes = new Uint8Array(await readFile(qlxPath))

      expect(isQuaLix(qlxBytes)).toBe(true)
      const info = inspectQuaLix(qlxBytes)
      expect(info.version).toBe(QLX_FORMAT_VERSION)
      expect(info.width).toBe(64)
      expect(info.height).toBe(48)
      expect(info.frames).toBe(8)
      expect(info.fps).toBe(30)
      expect(info.color).toBe('srgb8')
      expect(info.quantization).toBe('lossless')

      // Reject older/other bitstream version markers strictly (no backward compat)
      for (const oldVer of [1, 2, 3, 4, 5, 6, 7, 9]) {
        const fakeOld = qlxBytes.slice()
        fakeOld[3] = oldVer
        expect(isQuaLix(fakeOld)).toBe(false)
        expect(() => inspectQuaLix(fakeOld)).toThrow(/Unsupported QuaLix bitstream version/)
      }
      expect(() => inspectQuaLix(qlxBytes.subarray(0, 16))).toThrow(/Truncated/)
    }
    finally {
      await rm(work, { recursive: true, force: true })
    }
  })

  it('decodes lossless, VBR, CBR, and PQ10 HDR QLX bitstreams via WASM with bit-exact Rust CLI parity', async () => {
    const work = await mkdtemp(join(tmpdir(), 'qualix-test-wasm-'))
    try {
      const cli = await resolveQuaLixCliBinary()
      const rawPath = join(work, 'synth.raw')
      const losslessPath = join(work, 'lossless.qlx')
      const vbrPath = join(work, 'vbr.qlx')
      const cbrPath = join(work, 'cbr.qlx')
      const pqRawPath = join(work, 'pq.raw')
      const pqQlxPath = join(work, 'pq.qlx')

      execFileSync(cli, ['synth', rawPath, '96', '64', '12', 'srgb8', 'pan'])
      execFileSync(cli, ['encode-raw', rawPath, losslessPath, '96', '64', '24', 'srgb8', '6', '0', 'compact'])
      execFileSync(cli, ['encode-raw', rawPath, vbrPath, '96', '64', '24', 'srgb8', '--vbr', '120k', '--key-interval', '6'])
      execFileSync(cli, ['encode-raw', rawPath, cbrPath, '96', '64', '24', 'srgb8', '--cbr', '260k', '--key-interval', '6'])
      execFileSync(cli, ['synth', pqRawPath, '48', '32', '6', 'pq10', 'cuts'])
      execFileSync(cli, ['encode-raw', pqRawPath, pqQlxPath, '48', '32', '60000/1001', 'pq10', '6', '0', 'compact'])

      const originalRaw = await readFile(rawPath)
      const losslessBytes = new Uint8Array(await readFile(losslessPath))
      const frameBytes = 96 * 64 * 4

      // Verify synchronous runtime & full-buffer lossless decode
      const syncRt = getQuaLixRuntimeSync()
      const clipLossless = syncRt.open(losslessBytes)
      for (let i = 0; i < clipLossless.info.frames; i++) {
        const frame = clipLossless.decode(i)
        const expected = originalRaw.subarray(i * frameBytes, (i + 1) * frameBytes)
        expect(Buffer.compare(frame.pixels, expected)).toBe(0)
      }
      clipLossless.close()

      // Verify streaming openReader + VBR + CBR parity with CLI decode
      for (const path of [vbrPath, cbrPath]) {
        const refRawOut = `${path}.ref.raw`
        execFileSync(cli, ['decode', path, refRawOut])
        const refRaw = await readFile(refRawOut)
        const qlxBytes = new Uint8Array(await readFile(path))

        const streamed = syncRt.openReader(qlxBytes.byteLength, (offset, target) => {
          const end = Math.min(qlxBytes.byteLength, offset + target.byteLength)
          const slice = qlxBytes.subarray(offset, end)
          target.set(slice)
          return slice.byteLength
        })
        expect(streamed.info.quantization).toBe('adaptive')

        // Seek out-of-order and decode all frames
        for (const i of [11, 0, 7, 3, 11]) {
          const frame = streamed.decode(i)
          const gotHash = createHash('sha256').update(frame.pixels).digest('hex')
          const refHash = createHash('sha256').update(refRaw.subarray(i * frameBytes, (i + 1) * frameBytes)).digest('hex')
          expect(gotHash).toBe(refHash)
        }
        streamed.close()
      }

      // Verify PQ10 HDR exact bit decode & RGBA8 unpacking helper
      const pqRaw = await readFile(pqRawPath)
      const pqBytes = new Uint8Array(await readFile(pqQlxPath))
      const pqClip = await openQuaLix(pqBytes)
      expect(pqClip.info.color).toBe('pq10')
      expect(pqClip.info.isHdr).toBe(true)
      const f0 = pqClip.decode(0)
      expect(Buffer.compare(f0.pixels, pqRaw.subarray(0, 48 * 32 * 4))).toBe(0)
      const rgba8 = f0.toRgba8()
      const manual = unpackRgb10A2ToRgba8(f0.pixels, 48 * 32)
      expect(rgba8).toEqual(manual)
      pqClip.close()

      // Verify single-frame convenience API
      const single = await decodeQuaLixFrame(losslessBytes, 5)
      expect(Buffer.compare(Buffer.from(single.rgba8.buffer, single.rgba8.byteOffset, single.rgba8.byteLength), originalRaw.subarray(5 * frameBytes, 6 * frameBytes))).toBe(0)
    }
    finally {
      await rm(work, { recursive: true, force: true })
    }
  })

  it('drives QuaLixCanvasPlayer and attachQuaLixToVideoElement cleanly', async () => {
    const work = await mkdtemp(join(tmpdir(), 'qualix-test-web-'))
    try {
      const cli = await resolveQuaLixCliBinary()
      const rawPath = join(work, 'web.raw')
      const qlxPath = join(work, 'web.qlx')
      const raw = makeRawClip(32, 24, 6, false)
      await (await import('node:fs/promises')).writeFile(rawPath, raw)
      execFileSync(cli, ['encode-raw', rawPath, qlxPath, '32', '24', '24', 'srgb8', '6', '0', 'compact'])
      const qlxBytes = new Uint8Array(await readFile(qlxPath))

      const putCalls: Array<{ width: number, height: number, dirtyX?: number, dirtyY?: number, dirtyW?: number, dirtyH?: number }> = []
      const fakeCtx = {
        createImageData(w: number, h: number) {
          return { width: w, height: h, data: new Uint8ClampedArray(w * h * 4) }
        },
        putImageData(img: ImageData, _x: number, _y: number, dx?: number, dy?: number, dw?: number, dh?: number) {
          putCalls.push({ width: img.width, height: img.height, dirtyX: dx, dirtyY: dy, dirtyW: dw, dirtyH: dh })
        },
      }
      const fakeCanvas = {
        width: 0,
        height: 0,
        ownerDocument: {
          addEventListener() {},
          removeEventListener() {},
          defaultView: null,
        },
        getContext: (kind: string) => kind === '2d' ? fakeCtx as unknown as CanvasRenderingContext2D : null,
      } as unknown as HTMLCanvasElement

      let endedCount = 0
      const player = await QuaLixCanvasPlayer.create(fakeCanvas, qlxBytes, {
        autoplay: true,
        loop: false,
        pauseWhenHidden: false,
        onEnded: () => { endedCount += 1 },
      })
      expect(fakeCanvas.width).toBe(32)
      expect(fakeCanvas.height).toBe(24)
      expect(putCalls.length).toBeGreaterThanOrEqual(1)
      player.step(0.1)
      expect(player.currentFrame).toBeGreaterThan(0)
      player.step(1.0)
      expect(endedCount).toBe(1)
      player.dispose()

      // Attach onto a minimal video-like element without DOM
      const dispatched: string[] = []
      const fakeVideo = {
        loop: false,
        playbackRate: 1,
        autoplay: false,
        ownerDocument: {
          createElement: () => fakeCanvas,
          addEventListener() {},
          removeEventListener() {},
          defaultView: null,
        },
        hasAttribute: () => false,
        dispatchEvent: (ev: Event) => {
          dispatched.push(ev.type)
          return true
        },
      } as unknown as HTMLVideoElement

      const attachment = await attachQuaLixToVideoElement(fakeVideo, qlxBytes, { pauseWhenHidden: false })
      expect(fakeVideo.videoWidth).toBe(32)
      expect(fakeVideo.videoHeight).toBe(24)
      expect(fakeVideo.duration).toBeCloseTo(6 / 24, 5)
      expect(dispatched).toEqual(['loadedmetadata', 'loadeddata', 'canplay'])
      attachment.detach()
    }
    finally {
      await rm(work, { recursive: true, force: true })
    }
  })

  it('transcodes real video via packVideoAssetsWithQuaLix and preserves muxed-audio or mock passthrough', async () => {
    const work = await mkdtemp(join(tmpdir(), 'qualix-test-quack-'))
    try {
      const cli = await resolveQuaLixCliBinary()
      const rawPath = join(work, 'sample.raw')
      const qlxPath = join(work, 'sample.qlx')
      execFileSync(cli, ['synth', rawPath, '64', '36', '10', 'srgb8', 'ui'])
      execFileSync(cli, ['encode-raw', rawPath, qlxPath, '64', '36', '24', 'srgb8', '5', '0', 'compact'])
      const qlxBytes = await readFile(qlxPath)

      const mockVideo = Buffer.from('not-a-real-mp4-video')
      const result = await packVideoAssetsWithQuaLix([
        {
          name: 'intro/sample.qlx',
          path: qlxPath,
          relativePath: 'intro/sample.qlx',
          size: qlxBytes.length,
          hash: 'abc',
          type: 'video',
          locales: ['default'],
          content: qlxBytes,
        },
        {
          name: 'mock.mp4',
          path: join(work, 'mock.mp4'),
          relativePath: 'mock.mp4',
          size: mockVideo.length,
          hash: 'def',
          type: 'video',
          locales: ['default'],
          content: mockVideo,
        },
        {
          name: 'muxed.mp4',
          path: join(work, 'muxed.mp4'),
          relativePath: 'muxed.mp4',
          size: mockVideo.length,
          hash: 'ghi',
          type: 'video',
          locales: ['default'],
          mediaMetadata: { hasAudio: true },
          content: mockVideo,
        },
      ], { allowPassthroughOnEncodeError: true })

      expect(result[0]!.mimeType).toBe(QLX_MIME_TYPE)
      expect(result[0]!.mediaMetadata?.codec).toBe('qlx')
      expect(result[1]!.content).toEqual(mockVideo)
      expect(result[2]!.content).toEqual(mockVideo)

      // Also verify real MP4 transcode if demo asset exists locally
      const demoMp4 = '/Volumes/BRData/projects/QuaEngine/demo/assets/video/qa-media/motion.mp4'
      if (existsSync(demoMp4)) {
        const mp4Bytes = await readFile(demoMp4)
        const packed = await packVideoAssetsWithQuaLix([
          {
            name: 'qa-media/motion.mp4',
            path: demoMp4,
            relativePath: 'qa-media/motion.mp4',
            size: mp4Bytes.length,
            hash: 'orig',
            type: 'video',
            locales: ['default'],
            content: mp4Bytes,
          },
        ], { mode: 'vbr', bitrate: '650k', keyInterval: 24 })
        expect(packed[0]!.mimeType).toBe(QLX_MIME_TYPE)
        expect(isQuaLix(packed[0]!.content!)).toBe(true)
        expect(packed[0]!.name).toBe('qa-media/motion.mp4')
      }
    }
    finally {
      await rm(work, { recursive: true, force: true })
    }
  }, 60_000)
})
