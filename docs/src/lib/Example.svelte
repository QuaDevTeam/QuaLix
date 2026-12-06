<script lang="ts">
  import {
    ChevronLeft,
    ChevronRight,
    MoveHorizontal,
    Play,
  } from '@lucide/svelte';
  import type { SvedocsThemeContext } from 'svedocs/theme/types';
  import example from '../../.generated/examples.json';
  import previewScript from '../../.generated/preview.js?url&no-inline';
  import posterPngUrl from '../../.generated/demo/poster-original.png?url&no-inline';
  import posterQlxUrl from '../../.generated/demo/poster-original.qlx?url&no-inline';
  import losslessQlxUrl from '../../.generated/demo/bbb-lossless.qlx?url&no-inline';
  import vbrHighQlxUrl from '../../.generated/demo/bbb-vbr-high.qlx?url&no-inline';
  import vbrMidQlxUrl from '../../.generated/demo/bbb-vbr-mid.qlx?url&no-inline';
  import cbrMidQlxUrl from '../../.generated/demo/bbb-cbr-mid.qlx?url&no-inline';
  import vbrLowQlxUrl from '../../.generated/demo/bbb-vbr-low.qlx?url&no-inline';

  let { context }: { context: SvedocsThemeContext } = $props();
  const baseId = $props.id();
  const langGroup = baseId + '-lang';
  const profileGroup = baseId + '-profile';
  const viewGroup = baseId + '-view';
  const splitId = baseId + '-split';
  const scrubId = baseId + '-scrub';
  const descId = baseId + '-desc';
  const languages = ['ts', 'rust'] as const;

  const stats = example.stats;

  function formatSize(bytes: number): string {
    if (bytes >= 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
    return `${Math.round(bytes / 1024)} KiB`;
  }

  const presetItems = $derived([
    {
      id: 'vbr-mid' as const,
      src: vbrMidQlxUrl,
      name: context.t('qlx.profileVbrMid'),
      stat: stats.presets['vbr-mid'],
    },
    {
      id: 'vbr-high' as const,
      src: vbrHighQlxUrl,
      name: context.t('qlx.profileVbrHigh'),
      stat: stats.presets['vbr-high'],
    },
    {
      id: 'cbr-mid' as const,
      src: cbrMidQlxUrl,
      name: context.t('qlx.profileCbrMid'),
      stat: stats.presets['cbr-mid'],
    },
    {
      id: 'vbr-low' as const,
      src: vbrLowQlxUrl,
      name: context.t('qlx.profileVbrLow'),
      stat: stats.presets['vbr-low'],
    },
    {
      id: 'lossless' as const,
      src: losslessQlxUrl,
      name: context.t('qlx.profileLossless'),
      stat: stats.presets.lossless,
    },
  ]);
</script>

<svelte:head>
  <script type="module" src={previewScript}></script>
</svelte:head>

<qualix-example
  class="specimen"
  data-view="split"
  data-profile="vbr-mid"
  data-zoom="1"
  data-poster-qlx={posterQlxUrl}
  data-original-qlx={losslessQlxUrl}
  data-width={stats.width}
  data-height={stats.height}
  data-frames={stats.frames}
  data-fps={stats.fps}
  data-orig-label={context.t('qlx.origBadge')}
  data-orig-loading={context.t('qlx.origLoading')}
  data-diff-label={context.t('qlx.diffBadge')}
  data-split-text={context.t('qlx.splitText')}
  data-frame-text={context.t('qlx.frameText')}
>
  <div class="compare-theater">
    <div class="compare-bar">
      <fieldset class="profile-switch">
        <legend class="sd-visually-hidden">{context.t('qlx.profileLegend')}</legend>
        {#each presetItems as item, idx}
          <input
            type="radio"
            name={profileGroup}
            id={`${profileGroup}-${item.id}`}
            value={item.id}
            checked={idx === 0}
            data-src={item.src}
            data-label={`QLX ${item.name}`}
            data-badge={`${item.name} · ${formatSize(item.stat.encodedBytes)}`}
          />
          <label for={`${profileGroup}-${item.id}`}>{item.name}</label>
        {/each}
      </fieldset>

      <div class="compare-modes">
        <fieldset class="view-switch">
          <legend class="sd-visually-hidden">{context.t('qlx.viewLegend')}</legend>
          <input type="radio" name={viewGroup} id={viewGroup + '-split'} value="split" checked />
          <label for={viewGroup + '-split'}>{context.t('qlx.viewSplit')}</label>
          <input type="radio" name={viewGroup} id={viewGroup + '-sbs'} value="side-by-side" />
          <label for={viewGroup + '-sbs'}>{context.t('qlx.viewSideBySide')}</label>
          <input type="radio" name={viewGroup} id={viewGroup + '-diff'} value="diff" />
          <label for={viewGroup + '-diff'}>{context.t('qlx.viewDiff')}</label>
        </fieldset>

        <button
          type="button"
          class="zoom-toggle"
          aria-pressed="false"
          aria-label={context.t('qlx.zoomAria')}
          data-zoom-off={context.t('qlx.zoomOff')}
          data-zoom-on={context.t('qlx.zoomOn')}
          disabled
        >
          <span class="zoom-label">{context.t('qlx.zoomOff')}</span>
        </button>
      </div>
    </div>

    <div class="compare-stage-wrap">
      <div class="compare-stage" style="--split-pct: 50%">
        <img
          class="preview-poster"
          src={posterPngUrl}
          width={stats.width}
          height={stats.height}
          alt={context.t('qlx.posterAlt')}
          fetchpriority="high"
        />

        <div class="stage-dual">
          <div class="stage-slot stage-slot-orig">
            <canvas
              class="preview-canvas-orig"
              width={stats.width}
              height={stats.height}
              aria-hidden="true"
            ></canvas>
          </div>
          <div class="stage-slot stage-slot-main">
            <canvas
              class="preview-canvas"
              width={stats.width}
              height={stats.height}
              aria-label={context.t('qlx.canvasLabel')}
              aria-describedby={descId}
            ></canvas>
          </div>
        </div>

        <span class="stage-badge stage-badge-left">{context.t('qlx.origBadge')}</span>
        <span class="stage-badge stage-badge-right">
          {context.t('qlx.profileVbrMid')} · {formatSize(stats.presets['vbr-mid'].encodedBytes)}
        </span>

        <div class="diff-legend" aria-hidden="true">
          <span class="diff-swatch"></span>
          <span>{context.t('qlx.diffLegend')}</span>
        </div>

        <label class="sd-visually-hidden" for={splitId}>{context.t('qlx.splitLabel')}</label>
        <input
          type="range"
          id={splitId}
          class="split-range"
          min="0"
          max="100"
          step="1"
          value="50"
          disabled
        />
        <div class="split-divider" aria-hidden="true">
          <span class="split-knob">
            <MoveHorizontal size={15} aria-hidden="true" />
          </span>
        </div>
      </div>

      <span id={descId} class="sd-visually-hidden">{context.t('qlx.clipDescription')}</span>

      <div class="transport-bar">
        <div class="preview-stage">
          <button
            type="button"
            class="decode-button"
            aria-pressed="false"
            data-play={context.t('qlx.decodeAction')}
            data-pause={context.t('qlx.pauseAction')}
            disabled
          >
            <Play size={14} aria-hidden="true" />
            <span class="button-label">{context.t('qlx.decodeAction')}</span>
          </button>
        </div>

        <div class="step-group">
          <button
            type="button"
            class="step-button step-prev"
            aria-label={context.t('qlx.stepPrev')}
            disabled
          >
            <ChevronLeft size={15} aria-hidden="true" />
          </button>
          <button
            type="button"
            class="step-button step-next"
            aria-label={context.t('qlx.stepNext')}
            disabled
          >
            <ChevronRight size={15} aria-hidden="true" />
          </button>
        </div>

        <label class="sd-visually-hidden" for={scrubId}>{context.t('qlx.scrubberLabel')}</label>
        <input
          type="range"
          id={scrubId}
          class="timeline-range"
          min="0"
          max={stats.frames - 1}
          step="1"
          value="0"
          disabled
        />
        <span class="live-frame-readout">01/{stats.frames}</span>
      </div>

      <div class="spec-strip">
        {#each presetItems as item}
          <dl class="spec-row" data-profile={item.id}>
            <div>
              <dt>{context.t('qlx.metricSize')}</dt>
              <dd><strong>{formatSize(item.stat.encodedBytes)}</strong> <span>{item.stat.ratio}</span></dd>
            </div>
            <div>
              <dt>{context.t('qlx.metricQuality')}</dt>
              <dd>
                {#if item.stat.bitExact}
                  <strong>∞ dB</strong> <span>{context.t('qlx.exactSub')}</span>
                {:else}
                  <strong>{item.stat.psnrDb?.toFixed(1)} dB</strong> <span>SSIM {item.stat.ssim.toFixed(3)}</span>
                {/if}
              </dd>
            </div>
            <div>
              <dt>{context.t('qlx.metricDecode')}</dt>
              <dd><strong class="live-decode-ms">—</strong> <span class="live-delta-readout"></span></dd>
            </div>
          </dl>
        {/each}

        <div class="spec-foot">
          {#each presetItems as item}
            <code class="spec-flags" data-profile={item.id}>qualix encode {item.stat.cliFlags}</code>
          {/each}
          <span class="clip-credit">{context.t('qlx.clipCredit')}</span>
        </div>

        <output class="status-output" aria-live="polite" data-decoded={context.t('qlx.decoded')}>
          <span class="preview-static">{context.t('qlx.staticPreview')}</span><span class="preview-result"></span>
        </output>
      </div>
    </div>
  </div>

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
</qualix-example>
