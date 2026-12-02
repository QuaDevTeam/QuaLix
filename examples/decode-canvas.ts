import { inspectQuaLix, openQuaLix, QLX_MIME_TYPE } from '@quajs/qualix'
import { QuaLixCanvasPlayer } from '@quajs/qualix/web'

export async function mountClip(canvas: HTMLCanvasElement, url: string) {
  const bytes = new Uint8Array(await (await fetch(url)).arrayBuffer())
  const header = inspectQuaLix(bytes)
  console.log(`${QLX_MIME_TYPE} ${header.width}x${header.height} @ ${header.fps.toFixed(2)} fps`)

  const clip = await openQuaLix(bytes)
  const first = clip.decode(0)
  console.log(`frame 0 rows [${first.firstRow}, ${first.endRow}) (${first.pixels.byteLength} bytes)`)
  clip.close()

  return await QuaLixCanvasPlayer.create(canvas, bytes, {
    loop: true,
    pauseWhenHidden: true,
  })
}
