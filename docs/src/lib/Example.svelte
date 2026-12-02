<script lang="ts">
  import { Film } from '@lucide/svelte';
  import type { SvedocsThemeContext } from 'svedocs/theme/types';
  import example from '../../.generated/examples.json';
  import previewScript from '../../.generated/preview.js?url&no-inline';

  let { context }: { context: SvedocsThemeContext } = $props();
  const baseId = $props.id();
  const langGroup = baseId + '-lang';
  const profileGroup = baseId + '-profile';
  const languages = ['ts', 'rust'] as const;
</script>

<svelte:head>
  <script type="module" src={previewScript}></script>
</svelte:head>

<qualix-example class="specimen">
  <fieldset class="source-pane">
    <legend class="sd-visually-hidden">{context.t('qlx.sourceLanguage')}</legend>
    <input type="radio" name={langGroup} id={langGroup + '-ts'} value="ts" checked />
    <label for={langGroup + '-ts'}>TypeScript</label>
    <input type="radio" name={langGroup} id={langGroup + '-rust'} value="rust" />
    <label for={langGroup + '-rust'}>Rust</label>
    {#each languages as lang}
      <div class="source-code" data-language={lang}>
        {@html example.sources[lang]}
      </div>
    {/each}
  </fieldset>
  <div class="preview-pane">
    <span class="preview-heading">{context.t('qlx.wasmPreview')}</span>
    <div class="preview-center">
      <fieldset class="profile-switch">
        <legend class="sd-visually-hidden">{context.t('qlx.profileLegend')}</legend>
        <input type="radio" name={profileGroup} id={profileGroup + '-lossless'} value="lossless" checked />
        <label for={profileGroup + '-lossless'}>{context.t('qlx.profileLossless')}</label>
        <input type="radio" name={profileGroup} id={profileGroup + '-vbr'} value="vbr" />
        <label for={profileGroup + '-vbr'}>{context.t('qlx.profileVbr')}</label>
        <input type="radio" name={profileGroup} id={profileGroup + '-cbr'} value="cbr" />
        <label for={profileGroup + '-cbr'}>{context.t('qlx.profileCbr')}</label>
      </fieldset>

      <div class="canvas-frame">
        <canvas
          class="preview-canvas"
          width={example.stats.width}
          height={example.stats.height}
          aria-label={context.t('qlx.canvasLabel')}
        ></canvas>
      </div>

      <div class="telemetry-row">
        <div class="telemetry-item" data-profile="lossless">
          <span>QLX v7 · {example.stats.rawBytes.toLocaleString()} B → <strong>{example.stats.lossless.encodedBytes.toLocaleString()} B</strong></span>
          <span class="ratio-pill">{example.stats.lossless.ratio} · Exact RGBA</span>
        </div>
        <div class="telemetry-item" data-profile="vbr">
          <span>QLX v7 · {example.stats.rawBytes.toLocaleString()} B → <strong>{example.stats.vbr.encodedBytes.toLocaleString()} B</strong></span>
          <span class="ratio-pill">{example.stats.vbr.ratio} · Adaptive VBR</span>
        </div>
        <div class="telemetry-item" data-profile="cbr">
          <span>QLX v7 · {example.stats.rawBytes.toLocaleString()} B → <strong>{example.stats.cbr.encodedBytes.toLocaleString()} B</strong></span>
          <span class="ratio-pill">{example.stats.cbr.ratio} · Fixed Packet CBR</span>
        </div>
      </div>

      <div class="preview-stage">
        <button
          type="button"
          class="decode-button"
          data-play={context.t('qlx.decodeAction')}
          data-pause={context.t('qlx.pauseAction')}
          disabled
        >
          <Film size={17} aria-hidden="true" />
          <span class="button-label">{context.t('qlx.decodeAction')}</span>
        </button>
      </div>

      <output aria-live="polite" data-decoded={context.t('qlx.decoded')}>
        <span class="preview-static">{context.t('qlx.staticPreview')}</span>
        <span class="preview-hint">{context.t('qlx.clickHint')}</span><span class="preview-result"></span>
      </output>
    </div>
  </div>
</qualix-example>
