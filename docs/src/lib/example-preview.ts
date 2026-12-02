import { openQuaLix } from '@quajs/qualix';
import { blitQuaLixFrameToCanvas } from '@quajs/qualix/web';
import payloads from '../../.generated/example-payloads.json';

type ProfileKey = 'lossless' | 'vbr' | 'cbr';

function decodeBase64(b64: string): Uint8Array {
  const bin = atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) {
    out[i] = bin.charCodeAt(i);
  }
  return out;
}

const PROFILE_LABELS: Record<ProfileKey, string> = {
  lossless: 'QLX v7 Lossless',
  vbr: 'QLX v7 Perceptual VBR',
  cbr: 'QLX v7 Strict CBR',
};

class QuaLixExample extends HTMLElement {
  private teardown?: () => void;
  private activations = 0;
  private playing = false;
  private rafId = 0;
  private occluded = false;
  private decodedPayloads?: Record<ProfileKey, Uint8Array>;
  private activeProfile: ProfileKey = 'lossless';

  private getBytes(profile: ProfileKey): Uint8Array {
    if (!this.decodedPayloads) {
      this.decodedPayloads = {
        lossless: decodeBase64(payloads.lossless),
        vbr: decodeBase64(payloads.vbr),
        cbr: decodeBase64(payloads.cbr),
      };
    }
    return this.decodedPayloads[profile];
  }

  connectedCallback() {
    const button = this.querySelector<HTMLButtonElement>('.decode-button');
    const buttonLabel = button?.querySelector<HTMLElement>('.button-label');
    const output = this.querySelector<HTMLOutputElement>('output');
    const canvas = this.querySelector<HTMLCanvasElement>('.preview-canvas');
    if (!button || !output || !canvas) return;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    const hint = output.querySelector<HTMLElement>('.preview-hint');
    const result = output.querySelector<HTMLElement>('.preview-result');
    button.disabled = false;

    let clip: Awaited<ReturnType<typeof openQuaLix>> | undefined;
    let scratch = ctx.createImageData(canvas.width || 1, canvas.height || 1);
    let hasPoster = false;
    let currentFrame = 0;
    let lastStamp = 0;
    let accumSeconds = 0;
    let destroyed = false;

    const reblitPoster = () => {
      if (hasPoster && !destroyed && canvas.width === scratch.width && canvas.height === scratch.height) {
        ctx.putImageData(scratch, 0, 0);
      }
    };

    const canvasObserver = new MutationObserver(() => {
      reblitPoster();
    });
    canvasObserver.observe(canvas, { attributes: true, attributeFilter: ['width', 'height'] });

    const rootObserver = new MutationObserver(() => {
      reblitPoster();
    });
    rootObserver.observe(document.documentElement, { attributes: true, attributeFilter: ['data-svedocs-route'] });

    const closeClip = () => {
      if (clip) {
        clip.close();
        clip = undefined;
      }
    };

    const stopLoop = () => {
      this.playing = false;
      if (this.rafId) {
        cancelAnimationFrame(this.rafId);
        this.rafId = 0;
      }
      if (buttonLabel && button.dataset.play) {
        buttonLabel.textContent = button.dataset.play;
      }
    };

    const renderSingleFrame = async (profile: ProfileKey, frameIndex: number, recordActivation: boolean) => {
      closeClip();
      const t0 = performance.now();
      clip = await openQuaLix(this.getBytes(profile));
      if (destroyed) {
        closeClip();
        return;
      }
      const safeIndex = Math.max(0, Math.min(clip.info.frames - 1, frameIndex));
      const frame = clip.decode(safeIndex);
      scratch = blitQuaLixFrameToCanvas(ctx, frame, scratch, true);
      hasPoster = true;
      canvas.dataset.ready = '1';
      const elapsed = Math.max(0.1, performance.now() - t0).toFixed(1);
      currentFrame = safeIndex;
      this.activeProfile = profile;
      if (recordActivation) {
        this.activations += 1;
        this.dataset.decoded = String(this.activations);
      }
      if (hint) hint.hidden = this.activations > 0;
      if (result && (recordActivation || this.activations > 0)) {
        result.textContent = output.dataset.decoded!
          .replace('{format}', PROFILE_LABELS[profile])
          .replace('{frames}', String(clip.info.frames))
          .replace('{ms}', elapsed)
          .replace('{count}', String(Math.max(1, this.activations)));
      }
    };

    const scheduleTick = () => {
      if (!this.playing || this.occluded || this.rafId || !clip) return;
      this.rafId = requestAnimationFrame((now) => {
        this.rafId = 0;
        if (!this.playing || this.occluded || !clip) return;
        const dt = Math.min(0.15, Math.max(0, (now - lastStamp) / 1000));
        lastStamp = now;
        accumSeconds += dt;
        const stepDur = clip.info.fpsDen / clip.info.fpsNum;
        if (accumSeconds >= stepDur) {
          accumSeconds %= stepDur;
          const next = (currentFrame + 1) % clip.info.frames;
          const t0 = performance.now();
          const frame = clip.decode(next);
          scratch = blitQuaLixFrameToCanvas(ctx, frame, scratch, next === 0);
          const ms = Math.max(0.1, performance.now() - t0).toFixed(1);
          currentFrame = next;
          if (result) {
            result.textContent = output.dataset.decoded!
              .replace('{format}', PROFILE_LABELS[this.activeProfile])
              .replace('{frames}', String(clip.info.frames))
              .replace('{ms}', ms)
              .replace('{count}', String(this.activations));
          }
        }
        scheduleTick();
      });
    };

    const getSelectedProfile = (): ProfileKey => {
      const val = this.querySelector<HTMLInputElement>('.profile-switch input:checked')?.value;
      return val === 'vbr' || val === 'cbr' ? val : 'lossless';
    };

    // Decode poster frame immediately on mount so the canvas is populated on load.
    void renderSingleFrame(getSelectedProfile(), 0, false).catch(() => {});

    const onProfileChange = async () => {
      stopLoop();
      const nextProfile = getSelectedProfile();
      await renderSingleFrame(nextProfile, 0, this.activations > 0);
    };

    const radios = Array.from(this.querySelectorAll<HTMLInputElement>('.profile-switch input'));
    for (const radio of radios) {
      radio.addEventListener('change', onProfileChange);
    }

    const onClick = async () => {
      button.disabled = true;
      try {
        if (this.playing) {
          stopLoop();
          return;
        }
        const profile = getSelectedProfile();
        await renderSingleFrame(profile, 0, true);
        if (destroyed || !clip) return;
        this.playing = true;
        lastStamp = performance.now();
        accumSeconds = 0;
        if (buttonLabel && button.dataset.pause) {
          buttonLabel.textContent = button.dataset.pause;
        }
        scheduleTick();
      } finally {
        button.disabled = false;
      }
    };

    button.addEventListener('click', onClick);

    const onVisibilityChange = () => {
      this.occluded = document.hidden;
      if (!this.occluded && this.playing) {
        lastStamp = performance.now();
        scheduleTick();
      }
    };
    document.addEventListener('visibilitychange', onVisibilityChange);

    let observer: IntersectionObserver | undefined;
    if (typeof IntersectionObserver === 'function') {
      observer = new IntersectionObserver((entries) => {
        const entry = entries[entries.length - 1];
        if (!entry) return;
        this.occluded = !entry.isIntersecting || document.hidden;
        if (!this.occluded && this.playing) {
          lastStamp = performance.now();
          scheduleTick();
        }
      });
      observer.observe(canvas);
    }

    this.teardown = () => {
      destroyed = true;
      stopLoop();
      closeClip();
      canvasObserver.disconnect();
      rootObserver.disconnect();
      button.removeEventListener('click', onClick);
      for (const radio of radios) {
        radio.removeEventListener('change', onProfileChange);
      }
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
