<script lang="ts">
  import { ArrowRight, ArrowUpRight } from '@lucide/svelte';
  import { resolveLocalizedHref } from 'svedocs/theme/headless';
  import type { SvedocsThemeContext } from 'svedocs/theme/types';
  import Example from './Example.svelte';

  let { context }: { context: SvedocsThemeContext } = $props();
  const href = (path: string) => resolveLocalizedHref(path, context);
</script>

<div class="landing">
  <section class="hero" aria-labelledby="product">
    <div class="hero-copy">
      <h1 id="product" class="wordmark">Qua<span>Lix</span></h1>
      <p class="headline">{context.t('qlx.headline')}</p>
      <p class="intro">{context.t('qlx.intro')}</p>
      <div class="actions">
        <a class="primary-action" href={href('/docs/typescript')}>{context.t('qlx.tsStart')} <ArrowRight size={17} /></a>
        <a class="secondary-action" href={href('/docs/rust')}>{context.t('qlx.rustStart')} <ArrowUpRight size={16} /></a>
      </div>
    </div>
    <div class="artboard">
      <img src="/brand/qualix.svg" width="128" height="128" alt={context.t('qlx.logoAlt')} fetchpriority="high" />
    </div>
  </section>

  <section class="example-section" aria-labelledby="example-title">
    <h2 id="example-title">{context.t('qlx.example')}</h2>
    <p>{context.t('qlx.exampleIntro')}</p>
    <Example {context} />
  </section>
</div>
