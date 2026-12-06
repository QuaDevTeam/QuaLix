import { openQuaLix, type QuaLixClipHandle } from '@quajs/qualix';

type ProfileKey = 'vbr-mid' | 'vbr-high' | 'cbr-mid' | 'vbr-low' | 'lossless';
type ViewMode = 'split' | 'side-by-side' | 'diff';

const streamCache = new Map<string, Uint8Array>();
const inflightStreams = new Map<
  string,
  { promise: Promise<Uint8Array>; listeners: Set<(pct: number) => void>; lastPct: number }
>();

// 256-entry perceptual error heatmap LUT (max RGB delta -> RGBA)
// 0 = pure obsidian black; 1..3 = deep cobalt; 4..10 = azure/cyan; 11..22 = gold/amber; 23+ = coral/white
const DIFF_LUT = (() => {
  const stops: Array<[number, number, number, number]> = [
    [0, 6, 10, 20],
    [1, 18, 36, 92],
    [3, 30, 74, 178],
    [7, 44, 148, 245],
    [12, 56, 214, 238],
    [20, 248, 200, 58],
    [34, 255, 112, 56],
    [56, 255, 64, 118],
    [96, 255, 244, 248],
    [255, 255, 255, 255],
  ];
  const lut = new Uint8Array(256 * 4);
  for (let d = 0; d < 256; d++) {
    let seg = 0;
    while (seg < stops.length - 2 && d > stops[seg + 1]![0]) seg++;
    const [d0, r0, g0, b0] = stops[seg]!;
    const [d1, r1, g1, b1] = stops[seg + 1]!;
    const t = d1 === d0 ? 0 : Math.max(0, Math.min(1, (d - d0) / (d1 - d0)));
    const off = d * 4;
    lut[off] = Math.round(r0 + (r1 - r0) * t);
    lut[off + 1] = Math.round(g0 + (g1 - g0) * t);
    lut[off + 2] = Math.round(b0 + (b1 - b0) * t);
    lut[off + 3] = 255;
  }
  return lut;
})();

async function fetchStream(
  url: string,
  onProgress?: (pct: number) => void,
  priority: 'high' | 'low' = 'high',
): Promise<Uint8Array> {
  const cached = streamCache.get(url);
  if (cached) {
    onProgress?.(100);
    return cached;
  }

  let entry = inflightStreams.get(url);
  if (!entry) {
    const listeners = new Set<(pct: number) => void>();
    const current = {
      listeners,
      lastPct: 0,
      promise: Promise.resolve(new Uint8Array(0)),
    };
    current.promise = (async () => {
      const res = await fetch(url, { priority } as RequestInit);
      if (!res.ok) throw new Error(`HTTP ${res.status} loading ${url}`);
      const total = Number(res.headers.get('content-length') || 0);
      if (!res.body || !total) {
        const buf = new Uint8Array(await res.arrayBuffer());
        streamCache.set(url, buf);
        current.lastPct = 100;
        for (const fn of listeners) fn(100);
        return buf;
      }
      const reader = res.body.getReader();
      const chunks: Uint8Array[] = [];
      let received = 0;
      while (true) {
        const { done, value } = await reader.read();
        if (done) break;
        if (value) {
          chunks.push(value);
          received += value.byteLength;
          const pct = Math.min(99, Math.round((received / total) * 100));
          if (pct !== current.lastPct) {
            current.lastPct = pct;
            for (const fn of listeners) fn(pct);
          }
        }
      }
      const merged = new Uint8Array(received);
      let offset = 0;
      for (const chunk of chunks) {
        merged.set(chunk, offset);
        offset += chunk.byteLength;
      }
      streamCache.set(url, merged);
      current.lastPct = 100;
      for (const fn of listeners) fn(100);
      return merged;
    })().finally(() => {
      inflightStreams.delete(url);
    });
    entry = current;
    inflightStreams.set(url, entry);
  }

  if (onProgress) {
    entry.listeners.add(onProgress);
    if (entry.lastPct > 0) onProgress(entry.lastPct);
  }
  try {
    return await entry.promise;
  } finally {
    if (onProgress) entry.listeners.delete(onProgress);
  }
}

class QuaLixExample extends HTMLElement {
  private teardown?: () => void;
  private activations = 0;
  private playing = false;
  private rafId = 0;
  private occluded = false;
  private activeProfile: ProfileKey = 'vbr-mid';
  private viewMode: ViewMode = 'split';
  private zoom: 1 | 2 = 1;
  private splitPct = 50;

  connectedCallback() {
    const stage = this.querySelector<HTMLElement>('.compare-stage');
    const canvas = this.querySelector<HTMLCanvasElement>('.preview-canvas');
    const origCanvas = this.querySelector<HTMLCanvasElement>('.preview-canvas-orig');
    const posterImg = this.querySelector<HTMLImageElement>('.preview-poster');
    const button = this.querySelector<HTMLButtonElement>('.decode-button');
    const buttonLabel = button?.querySelector<HTMLElement>('.button-label');
    const stepPrevBtn = this.querySelector<HTMLButtonElement>('.step-prev');
    const stepNextBtn = this.querySelector<HTMLButtonElement>('.step-next');
    const zoomBtn = this.querySelector<HTMLButtonElement>('.zoom-toggle');
    const splitRange = this.querySelector<HTMLInputElement>('.split-range');
    const timelineRange = this.querySelector<HTMLInputElement>('.timeline-range');
    const output = this.querySelector<HTMLOutputElement>('output');
    const hint = output?.querySelector<HTMLElement>('.preview-hint') ?? null;
    const result = output?.querySelector<HTMLElement>('.preview-result') ?? null;
    const origBadge = this.querySelector<HTMLElement>('.stage-badge-left');
    const procBadge = this.querySelector<HTMLElement>('.stage-badge-right');
    const liveDecodeEl = this.querySelector<HTMLElement>('.live-decode-ms');
    const liveDeltaEl = this.querySelector<HTMLElement>('.live-delta-readout');
    const liveFrameEl = this.querySelector<HTMLElement>('.live-frame-readout');

    if (!stage || !canvas || !button || !output) return;
    const ctx = canvas.getContext('2d');
    const origCtx = origCanvas?.getContext('2d') ?? null;
    if (!ctx) return;

    const width = Number(this.dataset.width || canvas.width || 640);
    const height = Number(this.dataset.height || canvas.height || 360);
    const totalFrames = Number(this.dataset.frames || 48);
    const fps = Number(this.dataset.fps || 24);
    const posterQlxUrl = this.dataset.posterQlx || '';
    const originalQlxUrl = this.dataset.originalQlx || '';

    // Offscreen 640x360 buffers for crisp zero-allocation compositing
    const origBufferCanvas = document.createElement('canvas');
    origBufferCanvas.width = width;
    origBufferCanvas.height = height;
    const origBufferCtx = origBufferCanvas.getContext('2d')!;
    const origImageData = origBufferCtx.createImageData(width, height);

    const procBufferCanvas = document.createElement('canvas');
    procBufferCanvas.width = width;
    procBufferCanvas.height = height;
    const procBufferCtx = procBufferCanvas.getContext('2d')!;
    const procImageData = procBufferCtx.createImageData(width, height);

    const diffBufferCanvas = document.createElement('canvas');
    diffBufferCanvas.width = width;
    diffBufferCanvas.height = height;
    const diffBufferCtx = diffBufferCanvas.getContext('2d')!;
    const diffImageData = diffBufferCtx.createImageData(width, height);

    // Calibrated 2x crop centered on Bunny's eyes/fur, tree bark, and Frank the squirrel
    const ZOOM_CROP = { x: 176, y: 74, w: Math.round(width / 2), h: Math.round(height / 2) };

    const profileRadios = Array.from(this.querySelectorAll<HTMLInputElement>('.profile-switch input'));
    const viewRadios = Array.from(this.querySelectorAll<HTMLInputElement>('.view-switch input'));

    let procClip: QuaLixClipHandle | undefined;
    let origClip: QuaLixClipHandle | undefined;
    let origLoadingPromise: Promise<QuaLixClipHandle | undefined> | undefined;
    let hasPosterOrig = false;
    let hasDecodedFrame = false;
    let origFrameIndex = -1;
    let procFrameIndex = -1;
    let currentFrame = 0;
    let lastDecodeMs = 0;
    let lastPeakDelta = 0;
    let lastMeanDelta = 0;
    let lastStamp = 0;
    let accumSeconds = 0;
    let loadToken = 0;
    let destroyed = false;

    const getProfileRadio = (key?: ProfileKey): HTMLInputElement | undefined => {
      if (key) return profileRadios.find(r => r.value === key);
      return profileRadios.find(r => r.checked) ?? profileRadios[0];
    };

    const getSelectedProfile = (): ProfileKey => {
      const val = getProfileRadio()?.value;
      if (val === 'vbr-high' || val === 'cbr-mid' || val === 'vbr-low' || val === 'lossless') return val;
      return 'vbr-mid';
    };

    const getSelectedView = (): ViewMode => {
      const val = viewRadios.find(r => r.checked)?.value;
      if (val === 'side-by-side' || val === 'diff') return val;
      return 'split';
    };

    const getProfileMeta = (profile: ProfileKey) => {
      const radio = getProfileRadio(profile);
      return {
        src: radio?.dataset.src || '',
        label: radio?.dataset.label || profile,
        badge: radio?.dataset.badge || profile,
      };
    };

    const syncTimelineCssVars = () => {
      if (!timelineRange) return;
      timelineRange.value = String(currentFrame);
      timelineRange.style.setProperty('--attr-min', timelineRange.min || '0');
      timelineRange.style.setProperty('--attr-max', timelineRange.max || String(totalFrames - 1));
      timelineRange.style.setProperty('--control-value', String(currentFrame));
      const sec = (currentFrame / fps).toFixed(2);
      const frameText = (this.dataset.frameText || 'Frame {frame} / {total} ({sec}s)')
        .replace('{frame}', String(currentFrame + 1))
        .replace('{total}', String(totalFrames))
        .replace('{sec}', sec);
      timelineRange.setAttribute('aria-valuetext', frameText);
      if (liveFrameEl) {
        liveFrameEl.textContent = `${String(currentFrame + 1).padStart(2, '0')} / ${totalFrames} · ${sec}s`;
      }
    };

    const syncSplitUi = () => {
      stage.style.setProperty('--split-pct', `${this.splitPct}%`);
      if (splitRange) {
        splitRange.value = String(this.splitPct);
        const { label } = getProfileMeta(this.activeProfile);
        const text = (this.dataset.splitText || '{pct}% — Original left, {profile} right')
          .replace('{pct}', String(this.splitPct))
          .replace('{profile}', label);
        splitRange.setAttribute('aria-valuetext', text);
      }
    };

    const syncBadges = (origProgressPct?: number) => {
      const { badge } = getProfileMeta(this.activeProfile);
      if (origBadge) {
        if (origProgressPct !== undefined && origProgressPct < 100 && !origClip) {
          origBadge.textContent = (this.dataset.origLoading || 'Loading reference {pct}%').replace(
            '{pct}',
            String(origProgressPct),
          );
        } else {
          origBadge.textContent = this.dataset.origLabel || 'Original · Lossless q0';
        }
      }
      if (procBadge) {
        procBadge.textContent = this.viewMode === 'diff'
          ? (this.dataset.diffLabel || '8× Diff Map')
          : badge;
      }
    };

    const updateLiveTelemetry = () => {
      if (liveDecodeEl && lastDecodeMs > 0) {
        liveDecodeEl.textContent = `${lastDecodeMs.toFixed(1)} ms`;
      }
      if (liveDeltaEl) {
        if (this.activeProfile === 'lossless') {
          liveDeltaEl.textContent = 'Δ 0 · Bit-Exact';
        } else if (origFrameIndex === currentFrame) {
          liveDeltaEl.textContent = `Peak Δ ${lastPeakDelta} · Mean ${lastMeanDelta.toFixed(2)}`;
        } else {
          liveDeltaEl.textContent = '…';
        }
      }
    };

    const announceStatus = (recordActivation: boolean) => {
      if (recordActivation) {
        this.activations += 1;
        this.dataset.decoded = String(this.activations);
      }
      if (hint) hint.hidden = this.activations > 0;
      if (result && (recordActivation || this.activations > 0)) {
        const { label } = getProfileMeta(this.activeProfile);
        const msStr = Math.max(0.1, lastDecodeMs).toFixed(1);
        result.textContent = (output.dataset.decoded || '{format} · {frames} frames · {ms} ms/frame · #{count}')
          .replace('{format}', label)
          .replace('{frames}', String(totalFrames))
          .replace('{ms}', msStr)
          .replace('{count}', String(Math.max(1, this.activations)));
      }
    };

    const computeDiffBuffer = () => {
      const orig = origImageData.data;
      const proc = procImageData.data;
      const dst = diffImageData.data;
      let peak = 0;
      let sum = 0;
      const totalPx = width * height;
      const exactSame = this.activeProfile === 'lossless';

      if (exactSame) {
        for (let i = 0; i < totalPx * 4; i += 4) {
          dst[i] = DIFF_LUT[0]!;
          dst[i + 1] = DIFF_LUT[1]!;
          dst[i + 2] = DIFF_LUT[2]!;
          dst[i + 3] = 255;
        }
        lastPeakDelta = 0;
        lastMeanDelta = 0;
      } else {
        for (let i = 0; i < totalPx * 4; i += 4) {
          const dr = Math.abs(orig[i]! - proc[i]!);
          const dg = Math.abs(orig[i + 1]! - proc[i + 1]!);
          const db = Math.abs(orig[i + 2]! - proc[i + 2]!);
          const d = dr >= dg ? (dr >= db ? dr : db) : (dg >= db ? dg : db);
          if (d > peak) peak = d;
          sum += (dr + dg + db) / 3;
          const lutOff = d * 4;
          dst[i] = DIFF_LUT[lutOff]!;
          dst[i + 1] = DIFF_LUT[lutOff + 1]!;
          dst[i + 2] = DIFF_LUT[lutOff + 2]!;
          dst[i + 3] = 255;
        }
        lastPeakDelta = peak;
        lastMeanDelta = sum / totalPx;
      }
      diffBufferCtx.putImageData(diffImageData, 0, 0);
    };

    const paintComposite = () => {
      if (!hasDecodedFrame || destroyed) return;
      const sx = this.zoom === 2 ? ZOOM_CROP.x : 0;
      const sy = this.zoom === 2 ? ZOOM_CROP.y : 0;
      const sw = this.zoom === 2 ? ZOOM_CROP.w : width;
      const sh = this.zoom === 2 ? ZOOM_CROP.h : height;
      const smooth = this.zoom === 1;

      const leftSource = origFrameIndex === currentFrame ? origBufferCanvas : procBufferCanvas;

      if (this.viewMode === 'side-by-side') {
        if (origCtx && origCanvas) {
          origCtx.imageSmoothingEnabled = smooth;
          origCtx.clearRect(0, 0, origCanvas.width, origCanvas.height);
          origCtx.drawImage(leftSource, sx, sy, sw, sh, 0, 0, origCanvas.width, origCanvas.height);
        }
        ctx.imageSmoothingEnabled = smooth;
        ctx.clearRect(0, 0, canvas.width, canvas.height);
        ctx.drawImage(procBufferCanvas, sx, sy, sw, sh, 0, 0, canvas.width, canvas.height);
        return;
      }

      if (this.viewMode === 'diff') {
        ctx.imageSmoothingEnabled = smooth;
        ctx.clearRect(0, 0, canvas.width, canvas.height);
        const src = origFrameIndex === currentFrame ? diffBufferCanvas : procBufferCanvas;
        ctx.drawImage(src, sx, sy, sw, sh, 0, 0, canvas.width, canvas.height);
        return;
      }

      // Split wipe comparison
      const splitX = Math.round((canvas.width * this.splitPct) / 100);
      ctx.imageSmoothingEnabled = smooth;
      ctx.clearRect(0, 0, canvas.width, canvas.height);
      if (splitX > 0) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(0, 0, splitX, canvas.height);
        ctx.clip();
        ctx.drawImage(leftSource, sx, sy, sw, sh, 0, 0, canvas.width, canvas.height);
        ctx.restore();
      }
      if (splitX < canvas.width) {
        ctx.save();
        ctx.beginPath();
        ctx.rect(splitX, 0, canvas.width - splitX, canvas.height);
        ctx.clip();
        ctx.drawImage(procBufferCanvas, sx, sy, sw, sh, 0, 0, canvas.width, canvas.height);
        ctx.restore();
      }
    };

    const decodeCurrentFrame = (frameIndex: number) => {
      if (destroyed) return;
      const safeIndex = ((frameIndex % totalFrames) + totalFrames) % totalFrames;
      currentFrame = safeIndex;

      if (this.activeProfile === 'lossless') {
        if (origClip) {
          if (origFrameIndex !== safeIndex) {
            const t0 = performance.now();
            const f = origClip.decode(safeIndex);
            f.toRgba8(origImageData.data);
            lastDecodeMs = Math.max(0.05, performance.now() - t0);
            origBufferCtx.putImageData(origImageData, 0, 0);
            origFrameIndex = safeIndex;
          }
          procImageData.data.set(origImageData.data);
          procBufferCtx.putImageData(procImageData, 0, 0);
          procFrameIndex = safeIndex;
          hasDecodedFrame = true;
        } else if (safeIndex === 0 && hasPosterOrig) {
          procImageData.data.set(origImageData.data);
          procBufferCtx.putImageData(procImageData, 0, 0);
          origFrameIndex = 0;
          procFrameIndex = 0;
          hasDecodedFrame = true;
        }
      } else {
        if (procClip && procFrameIndex !== safeIndex) {
          const t0 = performance.now();
          const pf = procClip.decode(safeIndex);
          pf.toRgba8(procImageData.data);
          lastDecodeMs = Math.max(0.05, performance.now() - t0);
          procBufferCtx.putImageData(procImageData, 0, 0);
          procFrameIndex = safeIndex;
          hasDecodedFrame = true;
        }
        if (origClip) {
          if (origFrameIndex !== safeIndex) {
            const of = origClip.decode(safeIndex);
            of.toRgba8(origImageData.data);
            origBufferCtx.putImageData(origImageData, 0, 0);
            origFrameIndex = safeIndex;
          }
        } else if (safeIndex === 0 && hasPosterOrig) {
          origFrameIndex = 0;
        } else {
          origFrameIndex = -1;
        }
      }

      if (hasDecodedFrame) {
        if (origFrameIndex === safeIndex) {
          computeDiffBuffer();
        }
        canvas.dataset.ready = '1';
        if (posterImg) posterImg.hidden = true;
        paintComposite();
        syncTimelineCssVars();
        updateLiveTelemetry();
      }
    };

    const ensureOriginalClip = (priority: 'high' | 'low' = 'low'): Promise<QuaLixClipHandle | undefined> => {
      if (origClip) return Promise.resolve(origClip);
      if (origLoadingPromise) return origLoadingPromise;
      if (!originalQlxUrl) return Promise.resolve(undefined);
      origLoadingPromise = (async () => {
        try {
          syncBadges(0);
          const bytes = await fetchStream(
            originalQlxUrl,
            (pct) => {
              if (!destroyed) syncBadges(pct);
            },
            priority,
          );
          if (destroyed) return undefined;
          const handle = await openQuaLix(bytes);
          if (destroyed) {
            handle.close();
            return undefined;
          }
          origClip = handle;
          syncBadges(100);
          // Immediately sync current frame with the full bit-exact lossless original
          decodeCurrentFrame(currentFrame);
          return origClip;
        } catch {
          return undefined;
        } finally {
          origLoadingPromise = undefined;
        }
      })();
      return origLoadingPromise;
    };

    const closeProcClip = () => {
      if (procClip) {
        procClip.close();
        procClip = undefined;
      }
      procFrameIndex = -1;
    };

    const loadProfileClip = async (profile: ProfileKey, frameIndex: number, recordActivation: boolean) => {
      const token = ++loadToken;
      this.activeProfile = profile;
      this.dataset.profile = profile;
      syncBadges();
      syncSplitUi();

      if (profile === 'lossless') {
        closeProcClip();
        // If Frame 0 poster is ready, render instantaneously while full lossless streams in
        if (frameIndex === 0 && hasPosterOrig && !origClip) {
          decodeCurrentFrame(0);
          announceStatus(recordActivation);
        }
        const handle = await ensureOriginalClip('high');
        if (destroyed || token !== loadToken || !handle) return;
        decodeCurrentFrame(this.playing ? currentFrame : frameIndex);
        announceStatus(recordActivation);
        return;
      }

      const { src } = getProfileMeta(profile);
      if (!src) return;
      const bytes = await fetchStream(src, undefined, 'high');
      if (destroyed || token !== loadToken) return;
      const nextClip = await openQuaLix(bytes);
      if (destroyed || token !== loadToken) {
        nextClip.close();
        return;
      }
      closeProcClip();
      procClip = nextClip;
      decodeCurrentFrame(this.playing ? currentFrame : frameIndex);
      announceStatus(recordActivation);
    };

    const stopLoop = () => {
      this.playing = false;
      this.dataset.playing = '0';
      if (this.rafId) {
        cancelAnimationFrame(this.rafId);
        this.rafId = 0;
      }
      if (buttonLabel && button.dataset.play) {
        buttonLabel.textContent = button.dataset.play;
      }
      button.setAttribute('aria-pressed', 'false');
    };

    const isPausedByVisibility = () => this.occluded || document.hidden;

    const scheduleTick = () => {
      if (!this.playing || isPausedByVisibility() || this.rafId) return;
      this.rafId = requestAnimationFrame((now) => {
        this.rafId = 0;
        if (!this.playing || isPausedByVisibility()) return;
        const dt = Math.min(0.15, Math.max(0, (now - lastStamp) / 1000));
        lastStamp = now;
        accumSeconds += dt;
        const stepDur = 1 / fps;
        if (accumSeconds >= stepDur) {
          accumSeconds %= stepDur;
          const nextFrame = (currentFrame + 1) % totalFrames;
          decodeCurrentFrame(nextFrame);
        }
        scheduleTick();
      });
    };

    const startLoop = async () => {
      // Ensure full 48-frame lossless original streams in parallel for live split comparison
      void ensureOriginalClip();
      if (this.activeProfile === 'lossless' && !origClip) {
        await ensureOriginalClip();
        if (destroyed || !origClip) return;
      } else if (this.activeProfile !== 'lossless' && !procClip) {
        await loadProfileClip(this.activeProfile, currentFrame, false);
        if (destroyed || !procClip) return;
      }
      announceStatus(true);
      this.playing = true;
      this.dataset.playing = '1';
      lastStamp = performance.now();
      accumSeconds = 0;
      if (buttonLabel && button.dataset.pause) {
        buttonLabel.textContent = button.dataset.pause;
      }
      button.setAttribute('aria-pressed', 'true');
      scheduleTick();
    };

    // Enable controls immediately on upgrade (progressive enhancement)
    button.disabled = false;
    if (stepPrevBtn) stepPrevBtn.disabled = false;
    if (stepNextBtn) stepNextBtn.disabled = false;
    if (zoomBtn) zoomBtn.disabled = false;
    if (splitRange) splitRange.disabled = false;
    if (timelineRange) timelineRange.disabled = false;

    this.activeProfile = getSelectedProfile();
    this.viewMode = getSelectedView();
    this.dataset.view = this.viewMode;
    this.dataset.profile = this.activeProfile;
    this.dataset.zoom = String(this.zoom);
    syncSplitUi();
    syncTimelineCssVars();
    syncBadges();

    // Instant Frame-0 boot: fetch 1-frame lossless poster (~275 KiB) + active profile (~293 KiB) in parallel
    void (async () => {
      const posterTask = posterQlxUrl
        ? fetchStream(posterQlxUrl)
            .then(async (bytes) => {
              if (destroyed) return;
              const pClip = await openQuaLix(bytes);
              try {
                const t0 = performance.now();
                pClip.decode(0).toRgba8(origImageData.data);
                if (lastDecodeMs === 0) lastDecodeMs = Math.max(0.05, performance.now() - t0);
                origBufferCtx.putImageData(origImageData, 0, 0);
                hasPosterOrig = true;
                if (currentFrame === 0 && !origClip) {
                  origFrameIndex = 0;
                }
              } finally {
                pClip.close();
              }
            })
            .catch(() => {})
        : Promise.resolve();

      await Promise.all([posterTask, loadProfileClip(this.activeProfile, 0, false)]);
      if (!destroyed && currentFrame === 0 && hasPosterOrig) {
        decodeCurrentFrame(0);
      }
    })();

    // Event handlers
    const onPlayClick = async () => {
      button.disabled = true;
      try {
        if (this.playing) {
          stopLoop();
        } else {
          await startLoop();
        }
      } finally {
        button.disabled = false;
      }
    };

    const onProfileChange = async () => {
      const nextProfile = getSelectedProfile();
      await loadProfileClip(nextProfile, currentFrame, this.activations > 0 || this.playing);
      if (nextProfile === 'lossless' || currentFrame > 0) {
        void ensureOriginalClip();
      }
    };

    const onViewChange = () => {
      this.viewMode = getSelectedView();
      this.dataset.view = this.viewMode;
      syncBadges();
      paintComposite();
      if (this.viewMode === 'diff' && currentFrame > 0 && !origClip) {
        void ensureOriginalClip();
      }
    };

    const onZoomClick = () => {
      this.zoom = this.zoom === 1 ? 2 : 1;
      this.dataset.zoom = String(this.zoom);
      if (zoomBtn) {
        zoomBtn.setAttribute('aria-pressed', String(this.zoom === 2));
        const labelSpan = zoomBtn.querySelector<HTMLElement>('.zoom-label');
        if (labelSpan) {
          labelSpan.textContent = this.zoom === 2
            ? (zoomBtn.dataset.zoomOn || '2× Detail')
            : (zoomBtn.dataset.zoomOff || '1× Full');
        }
      }
      paintComposite();
    };

    const onSplitInput = () => {
      if (!splitRange) return;
      this.splitPct = Math.max(0, Math.min(100, Number(splitRange.value)));
      syncSplitUi();
      paintComposite();
    };

    const onTimelineInput = () => {
      if (!timelineRange) return;
      stopLoop();
      const target = Number(timelineRange.value);
      if (target > 0) void ensureOriginalClip();
      decodeCurrentFrame(target);
      announceStatus(this.activations > 0);
    };

    const stepFrame = (delta: number) => {
      stopLoop();
      const target = (currentFrame + delta + totalFrames) % totalFrames;
      if (target > 0) void ensureOriginalClip();
      decodeCurrentFrame(target);
      announceStatus(this.activations > 0);
    };

    const onPrevClick = () => stepFrame(-1);
    const onNextClick = () => stepFrame(1);

    button.addEventListener('click', onPlayClick);
    stepPrevBtn?.addEventListener('click', onPrevClick);
    stepNextBtn?.addEventListener('click', onNextClick);
    zoomBtn?.addEventListener('click', onZoomClick);
    splitRange?.addEventListener('input', onSplitInput);
    timelineRange?.addEventListener('input', onTimelineInput);
    for (const r of profileRadios) r.addEventListener('change', onProfileChange);
    for (const r of viewRadios) r.addEventListener('change', onViewChange);

    // Hydration / route-transition canvas preservation
    const reblit = () => {
      if (hasDecodedFrame && !destroyed) paintComposite();
    };
    const canvasObserver = new MutationObserver(reblit);
    canvasObserver.observe(canvas, { attributes: true, attributeFilter: ['width', 'height'] });
    const rootObserver = new MutationObserver(reblit);
    rootObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-svedocs-route'] });

    // Background-tab & off-screen visibility throttling
    const resumeIfNeeded = () => {
      if (!isPausedByVisibility() && this.playing) {
        lastStamp = performance.now();
        scheduleTick();
      }
    };

    const onVisibilityChange = () => {
      this.occluded = document.hidden;
      resumeIfNeeded();
    };
    document.addEventListener('visibilitychange', onVisibilityChange);

    let observer: IntersectionObserver | undefined;
    if (typeof IntersectionObserver === 'function') {
      observer = new IntersectionObserver(
        (entries) => {
          const entry = entries[entries.length - 1];
          if (!entry) return;
          this.occluded = !entry.isIntersecting || document.hidden;
          resumeIfNeeded();
        },
        { rootMargin: '200px' },
      );
      observer.observe(stage);
    }

    this.teardown = () => {
      destroyed = true;
      loadToken++;
      stopLoop();
      closeProcClip();
      if (origClip) {
        origClip.close();
        origClip = undefined;
      }
      canvasObserver.disconnect();
      rootObserver.disconnect();
      button.removeEventListener('click', onPlayClick);
      stepPrevBtn?.removeEventListener('click', onPrevClick);
      stepNextBtn?.removeEventListener('click', onNextClick);
      zoomBtn?.removeEventListener('click', onZoomClick);
      splitRange?.removeEventListener('input', onSplitInput);
      timelineRange?.removeEventListener('input', onTimelineInput);
      for (const r of profileRadios) r.removeEventListener('change', onProfileChange);
      for (const r of viewRadios) r.removeEventListener('change', onViewChange);
      document.removeEventListener('visibilitychange', onVisibilityChange);
      observer?.disconnect();
    };
  }

  disconnectedCallback() {
    this.teardown?.();
  }
}

if (!customElements.get('qualix-example')) {
  customElements.define('qualix-example', QuaLixExample);
}
