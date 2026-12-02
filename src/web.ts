import type { QuaLixClipHandle, QuaLixDecodedFrame, QuaLixHeaderInfo } from './index.js'
import { openQuaLix } from './index.js'

export interface QuaLixCanvasPlayerOptions {
  /** Initial loop setting (`true` by default). */
  loop?: boolean
  /** Playback speed multiplier (`1` by default). */
  playbackRate?: number
  /** Start playing automatically after mounting (`true` by default). */
  autoplay?: boolean
  /** Initial seek position in seconds (`0` by default). */
  initialTimeSeconds?: number
  /** Working-set decoder budget in bytes. */
  budget?: number
  /** Pause animation ticks automatically while element reports offscreen/hidden (`true` by default). */
  pauseWhenHidden?: boolean
  /** Element observed by `IntersectionObserver` for visibility throttling (defaults to `canvas`). */
  observeTarget?: Element | null
  onFrame?: (frame: QuaLixDecodedFrame, info: QuaLixHeaderInfo) => void
  onEnded?: () => void
  onError?: (error: Error) => void
}

/**
 * Upload decoded `QuaLixDecodedFrame` pixels into a 2D canvas context, updating only dirty rows after the first frame.
 */
export function blitQuaLixFrameToCanvas(
  ctx: CanvasRenderingContext2D,
  frame: QuaLixDecodedFrame,
  imageDataScratch: ImageData,
  fullBlit = false,
): ImageData {
  const { width, height, firstRow, endRow } = frame
  if (imageDataScratch.width !== width || imageDataScratch.height !== height) {
    imageDataScratch = ctx.createImageData(width, height)
  }
  if (!fullBlit && firstRow >= endRow) {
    return imageDataScratch
  }
  const rgba = frame.toRgba8(imageDataScratch.data)
  if (rgba !== imageDataScratch.data) {
    imageDataScratch.data.set(rgba)
  }
  if (fullBlit || (firstRow === 0 && endRow >= height)) {
    ctx.putImageData(imageDataScratch, 0, 0)
  }
  else {
    ctx.putImageData(imageDataScratch, 0, 0, 0, firstRow, width, endRow - firstRow)
  }
  return imageDataScratch
}

/**
 * Self-contained browser `<canvas>` playback controller backed by the `@quajs/qualix` WASM runtime.
 */
export class QuaLixCanvasPlayer {
  readonly info: QuaLixHeaderInfo
  private readonly ctx: CanvasRenderingContext2D
  private clip: QuaLixClipHandle | undefined
  private scratch: ImageData
  private rafId: number | undefined
  private playing = false
  private ended = false
  private lastTickMs = 0
  private elapsedSeconds = 0
  private lastFrameIndex = -1
  private initializedCanvas = false
  private occluded = false
  private visibilityObserver?: { disconnect: () => void }
  private hiddenListener?: () => void
  private readonly observeTarget?: Element | null
  loop: boolean
  playbackRate: number
  onFrame?: (frame: QuaLixDecodedFrame, info: QuaLixHeaderInfo) => void
  onEnded?: () => void
  onError?: (error: Error) => void

  private constructor(
    private readonly canvas: HTMLCanvasElement,
    clip: QuaLixClipHandle,
    options: QuaLixCanvasPlayerOptions,
  ) {
    const ctx = canvas.getContext('2d')
    if (!ctx) {
      clip.close()
      throw new Error('Unable to obtain 2D canvas context for QuaLixCanvasPlayer')
    }
    this.ctx = ctx
    this.clip = clip
    this.info = clip.info
    this.observeTarget = options.observeTarget
    this.loop = options.loop !== false
    this.playbackRate = Number.isFinite(options.playbackRate) && (options.playbackRate ?? 1) > 0
      ? options.playbackRate!
      : 1
    this.onFrame = options.onFrame
    this.onEnded = options.onEnded
    this.onError = options.onError

    canvas.width = clip.info.width
    canvas.height = clip.info.height
    this.scratch = ctx.createImageData(clip.info.width, clip.info.height)

    const initialAt = Math.max(0, options.initialTimeSeconds ?? 0)
    this.seekSeconds(initialAt)
    if (options.pauseWhenHidden !== false) {
      this.setupVisibilityObservers()
    }
    if (options.autoplay !== false) {
      this.play()
    }
  }

  static async create(
    canvas: HTMLCanvasElement,
    bytes: Uint8Array,
    options: QuaLixCanvasPlayerOptions = {},
  ): Promise<QuaLixCanvasPlayer> {
    const clip = await openQuaLix(bytes, options.budget)
    return new QuaLixCanvasPlayer(canvas, clip, options)
  }

  get currentTime(): number {
    return this.elapsedSeconds
  }

  get duration(): number {
    return this.info.durationSeconds
  }

  get currentFrame(): number {
    return this.lastFrameIndex < 0 ? 0 : this.lastFrameIndex
  }

  get paused(): boolean {
    return !this.playing
  }

  play(): void {
    if (!this.clip) {
      return
    }
    if (this.ended) {
      this.ended = false
      this.seekSeconds(0)
    }
    if (this.playing) {
      return
    }
    this.playing = true
    this.lastTickMs = typeof performance !== 'undefined' ? performance.now() : Date.now()
    this.scheduleNextTick()
  }

  pause(): void {
    this.playing = false
    if (this.rafId !== undefined && typeof cancelAnimationFrame === 'function') {
      cancelAnimationFrame(this.rafId)
      this.rafId = undefined
    }
  }

  seekSeconds(seconds: number): void {
    if (!this.clip) {
      return
    }
    const dur = this.info.durationSeconds
    const clamped = this.loop && dur > 0
      ? ((seconds % dur) + dur) % dur
      : Math.max(0, Math.min(seconds, Math.max(0, dur - 1e-6)))
    this.elapsedSeconds = clamped
    this.ended = !this.loop && dur > 0 && seconds >= dur
    const targetFrame = this.frameIndexForTime(clamped)
    this.renderFrame(targetFrame, !this.initializedCanvas)
  }

  step(deltaSeconds: number): void {
    if (!this.clip || !this.playing || this.occluded) {
      return
    }
    const next = this.elapsedSeconds + deltaSeconds * this.playbackRate
    const dur = this.info.durationSeconds
    if (dur <= 0) {
      return
    }
    if (!this.loop && next >= dur) {
      this.elapsedSeconds = dur
      this.renderFrame(Math.max(0, this.info.frames - 1), !this.initializedCanvas)
      this.ended = true
      this.pause()
      this.onEnded?.()
      return
    }
    const wrapped = this.loop ? ((next % dur) + dur) % dur : next
    this.elapsedSeconds = wrapped
    const targetFrame = this.frameIndexForTime(wrapped)
    if (targetFrame !== this.lastFrameIndex) {
      const fullBlit = !this.initializedCanvas || targetFrame < this.lastFrameIndex
      this.renderFrame(targetFrame, fullBlit)
    }
  }

  dispose(): void {
    this.pause()
    this.visibilityObserver?.disconnect()
    this.visibilityObserver = undefined
    if (this.hiddenListener && this.canvas.ownerDocument) {
      this.canvas.ownerDocument.removeEventListener('visibilitychange', this.hiddenListener)
      this.hiddenListener = undefined
    }
    if (this.clip) {
      this.clip.close()
      this.clip = undefined
    }
  }

  private frameIndexForTime(seconds: number): number {
    const idx = Math.floor((seconds * this.info.fpsNum) / this.info.fpsDen)
    return Math.max(0, Math.min(this.info.frames - 1, idx))
  }

  private renderFrame(index: number, fullBlit: boolean): void {
    if (!this.clip) {
      return
    }
    try {
      const frame = this.clip.decode(index)
      this.scratch = blitQuaLixFrameToCanvas(this.ctx, frame, this.scratch, fullBlit)
      this.initializedCanvas = true
      this.lastFrameIndex = index
      this.onFrame?.(frame, this.info)
    }
    catch (err) {
      this.pause()
      this.onError?.(err instanceof Error ? err : new Error(String(err)))
    }
  }

  private scheduleNextTick(): void {
    if (!this.playing || this.occluded || this.rafId !== undefined) {
      return
    }
    const raf = typeof requestAnimationFrame === 'function'
      ? requestAnimationFrame
      : (cb: (ts: number) => void) => setTimeout(() => cb(Date.now()), 16) as unknown as number
    this.rafId = raf((now) => {
      this.rafId = undefined
      if (!this.playing || !this.clip) {
        return
      }
      const dt = Math.max(0, Math.min(0.25, (now - this.lastTickMs) / 1000))
      this.lastTickMs = now
      this.step(dt)
      this.scheduleNextTick()
    })
  }

  private setupVisibilityObservers(): void {
    const doc = this.canvas.ownerDocument
    const win = doc?.defaultView
    if (doc && typeof doc.addEventListener === 'function') {
      this.hiddenListener = () => {
        this.occluded = doc.hidden === true
        if (!this.occluded && this.playing) {
          this.lastTickMs = typeof performance !== 'undefined' ? performance.now() : Date.now()
          this.scheduleNextTick()
        }
      }
      doc.addEventListener('visibilitychange', this.hiddenListener)
    }
    const target = this.observeTarget === undefined ? this.canvas : this.observeTarget
    if (target && win && typeof (win as { IntersectionObserver?: typeof IntersectionObserver }).IntersectionObserver === 'function') {
      const obs = new (win as { IntersectionObserver: typeof IntersectionObserver }).IntersectionObserver((entries) => {
        const entry = entries[entries.length - 1]
        if (!entry) {
          return
        }
        this.occluded = (target.isConnected && !entry.isIntersecting) || Boolean(doc?.hidden)
        if (!this.occluded && this.playing) {
          this.lastTickMs = typeof performance !== 'undefined' ? performance.now() : Date.now()
          this.scheduleNextTick()
        }
      })
      obs.observe(target)
      this.visibilityObserver = obs
    }
  }
}

export interface QuaLixVideoElementAttachment {
  readonly info: QuaLixHeaderInfo
  readonly canvas: HTMLCanvasElement
  readonly player: QuaLixCanvasPlayer
  detach: () => void
}

/**
 * Bind decoded `.qlx` v7 video playback seamlessly onto an existing `<video>` element so DOM renderers,
 * Vue/React/Svelte wrappers, masks, shader canvas snapshots (`__quaQualixCanvas`), `loop`, `playbackRate`,
 * `currentTime` seeking, and `ended`/`error` DOM events work identically to native `<video>` sources.
 */
export async function attachQuaLixToVideoElement(
  video: HTMLVideoElement,
  bytes: Uint8Array,
  options: Omit<QuaLixCanvasPlayerOptions, 'loop' | 'playbackRate' | 'autoplay'> & { autoplay?: boolean } = {},
): Promise<QuaLixVideoElementAttachment> {
  const doc = video.ownerDocument
  const canvas = doc.createElement('canvas')
  let captureTrack: { requestFrame?: () => void, stop?: () => void } | undefined
  let disposed = false

  const player = await QuaLixCanvasPlayer.create(canvas, bytes, {
    ...options,
    observeTarget: video,
    loop: video.loop,
    playbackRate: video.playbackRate > 0 ? video.playbackRate : 1,
    autoplay: false,
    onFrame(frame, info) {
      captureTrack?.requestFrame?.()
      options.onFrame?.(frame, info)
    },
    onEnded() {
      video.dispatchEvent(new Event('ended'))
      options.onEnded?.()
    },
    onError(err) {
      video.dispatchEvent(new Event('error'))
      options.onError?.(err)
    },
  })

  if (disposed) {
    player.dispose()
    throw new Error('QuaLix video attachment detached before initialization')
  }

  let internalReadyState = 4 // HAVE_ENOUGH_DATA
  let internalSeeking = false
  const win = doc.defaultView
  const StreamCtor = (win as { MediaStream?: typeof MediaStream } | null)?.MediaStream
  if (typeof (canvas as { captureStream?: (fps?: number) => MediaStream }).captureStream === 'function') {
    try {
      const stream = (canvas as { captureStream: (fps?: number) => MediaStream }).captureStream(0)
      captureTrack = stream.getVideoTracks?.()[0] as { requestFrame?: () => void, stop?: () => void } | undefined
      if (!StreamCtor || stream instanceof StreamCtor || typeof stream === 'object') {
        video.srcObject = stream
      }
      captureTrack?.requestFrame?.()
    }
    catch {
      // Fallback: 2D snapshots use __quaQualixCanvas even when captureStream is unavailable.
    }
  }

  const savedDescriptors = new Map<string, PropertyDescriptor | undefined>()
  const defineProp = (name: string, desc: PropertyDescriptor) => {
    savedDescriptors.set(name, Object.getOwnPropertyDescriptor(video, name))
    Object.defineProperty(video, name, { configurable: true, ...desc })
  }

  ;(video as unknown as { __quaQualixCanvas?: HTMLCanvasElement }).__quaQualixCanvas = canvas
  ;(video as unknown as { __quaQualixDetach?: () => void }).__quaQualixDetach = () => detach()

  defineProp('videoWidth', { get: () => player.info.width })
  defineProp('videoHeight', { get: () => player.info.height })
  defineProp('duration', { get: () => player.duration })
  defineProp('readyState', { get: () => internalReadyState })
  defineProp('seeking', { get: () => internalSeeking })
  defineProp('paused', { get: () => player.paused })
  defineProp('currentTime', {
    get: () => player.currentTime,
    set: (value: number) => {
      if (Number.isFinite(value)) {
        internalSeeking = true
        player.seekSeconds(value)
        internalSeeking = false
        video.dispatchEvent(new Event('seeked'))
      }
    },
  })
  defineProp('loop', {
    get: () => player.loop,
    set: (value: boolean) => {
      player.loop = Boolean(value)
    },
  })
  defineProp('playbackRate', {
    get: () => player.playbackRate,
    set: (value: number) => {
      if (Number.isFinite(value) && value > 0) {
        player.playbackRate = value
      }
    },
  })
  defineProp('play', {
    value: async () => {
      player.loop = Boolean(video.loop)
      player.play()
    },
  })
  defineProp('pause', {
    value: () => {
      player.pause()
    },
  })
  defineProp('load', {
    value: () => {},
  })

  video.dispatchEvent(new Event('loadedmetadata'))
  video.dispatchEvent(new Event('loadeddata'))
  video.dispatchEvent(new Event('canplay'))

  if (options.autoplay !== false && (video.autoplay || video.hasAttribute('autoplay'))) {
    player.play()
  }

  function detach() {
    if (disposed) {
      return
    }
    disposed = true
    internalReadyState = 0
    player.dispose()
    try {
      captureTrack?.stop?.()
    }
    catch {
      // Ignore stream cleanup failures on teardown.
    }
    if ('srcObject' in video && video.srcObject) {
      video.srcObject = null
    }
    delete (video as unknown as { __quaQualixCanvas?: HTMLCanvasElement }).__quaQualixCanvas
    delete (video as unknown as { __quaQualixDetach?: () => void }).__quaQualixDetach
    for (const [prop, desc] of savedDescriptors) {
      if (desc) {
        Object.defineProperty(video, prop, desc)
      }
      else {
        delete (video as unknown as Record<string, unknown>)[prop]
      }
    }
    savedDescriptors.clear()
  }

  return {
    info: player.info,
    canvas,
    player,
    detach,
  }
}
