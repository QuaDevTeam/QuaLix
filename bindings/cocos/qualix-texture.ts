import { Texture2D } from 'cc'

interface DecodedClip {
  info: { width: number, height: number, color: number }
  decode(index: number): { pixels: Uint8Array, firstRow: number, endRow: number }
}

// Use with loadQuaLix().open() in a Creator Web build. The host owns the
// playback clock, texture, and clip and releases them when the scene unloads.
export function createQuaLixSpriteTexture(clip: DecodedClip) {
  const { width, height, color } = clip.info
  if (color !== 1) throw new Error('An HDR material is required for PQ/HLG clips')
  const texture = new Texture2D()
  texture.reset({ width, height, format: Texture2D.PixelFormat.RGBA8888 })
  let initialized = false
  return {
    texture,
    update(index: number) {
      const frame = clip.decode(index)
      if (!initialized || frame.firstRow < frame.endRow) texture.uploadData(frame.pixels)
      initialized = true
    },
  }
}
