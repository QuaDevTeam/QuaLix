import type { QuaLixClipHandle } from './index.js'

export interface CocosTexture2DLike {
  reset: (info: { width: number, height: number, format: number }) => void
  uploadData: (data: Uint8Array) => void
}

/**
 * Wrap a `QuaLixClipHandle` for Cocos Creator Web (`Texture2D.PixelFormat.RGBA8888`).
 * Caller owns the playback clock, node/Sprite lifecycle, and calls `clip.close()` on unload.
 */
export function createQuaLixSpriteTexture(
  clip: QuaLixClipHandle,
  createTexture: () => CocosTexture2DLike,
  rgba8888FormatCode: number,
) {
  const { width, height, isHdr } = clip.info
  if (isHdr) {
    throw new Error('An HDR material is required for PQ/HLG clips; convert or use RGBA8')
  }
  const texture = createTexture()
  texture.reset({ width, height, format: rgba8888FormatCode })
  let initialized = false
  return {
    texture,
    update(index: number) {
      const frame = clip.decode(index)
      if (!initialized || frame.firstRow < frame.endRow) {
        texture.uploadData(frame.pixels)
      }
      initialized = true
      return frame
    },
  }
}
