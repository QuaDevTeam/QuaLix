<script lang="ts">
  import { CornerDownLeft, FileText, Hash, Search, X } from '@lucide/svelte';
  import { SearchPopup } from 'svedocs/theme';
  import { fallbackTranslate } from 'svedocs/theme/headless';
  import type { SvedocsSearchPopupProps } from 'svedocs/theme/types';

  let props: SvedocsSearchPopupProps = $props();

  type MessageKey = Parameters<typeof fallbackTranslate>[0];
  const t = (key: string, values?: Record<string, string | number>) =>
    props.context?.t(key as MessageKey, values) ?? fallbackTranslate(key as MessageKey, values);
  const activeOptionId = $derived(
    props.results[props.activeIndex] ? `svedocs-search-option-${props.activeIndex}` : undefined
  );
</script>

<SearchPopup {...props} class="site-search-popup">
  <div slot="header" let:query let:setQuery let:close class="sd-search-header site-search-header">
    <label class="sd-search-box site-search-box">
      <span class="sd-visually-hidden">{t('search.query')}</span>
      <span class="site-search-icon" aria-hidden="true">
        <Search size={18} strokeWidth={2.2} />
      </span>
      <input
        value={query}
        placeholder={t('search.placeholder')}
        role="combobox"
        aria-autocomplete="list"
        aria-controls="svedocs-search-results"
        aria-expanded={props.open}
        aria-activedescendant={activeOptionId}
        oninput={(event) => setQuery(event.currentTarget.value)}
      />
    </label>
    <button
      class="sd-search-close site-search-close"
      type="button"
      aria-label={t('search.close')}
      title={t('search.close')}
      onclick={close}
    >
      <X size={18} strokeWidth={2.2} />
    </button>
  </div>

  <a
    slot="result"
    let:result
    let:index
    let:active
    let:activate
    id={`svedocs-search-option-${index}`}
    class:sd-active={active}
    class="site-search-option"
    href={result.url}
    role="option"
    aria-selected={active}
    onmouseenter={activate}
    onclick={props.onClose}
  >
    <span class="site-search-option-icon" aria-hidden="true">
      {#if result.section}
        <Hash size={15} strokeWidth={2.2} />
      {:else}
        <FileText size={15} strokeWidth={2.1} />
      {/if}
    </span>
    <span class="site-search-option-body">
      <span class="site-search-option-head">
        <span class="site-search-option-title">{result.section ?? result.title}</span>
        {#if result.section}
          <small class="site-search-option-crumb">{result.title}</small>
        {/if}
      </span>
      {#if result.excerpt}
        <p class="site-search-option-excerpt">{result.excerpt}</p>
      {/if}
    </span>
    <span class="site-search-option-enter" aria-hidden="true">
      <CornerDownLeft size={14} strokeWidth={2.2} />
    </span>
  </a>

  <div slot="footer" let:results class="site-search-footer">
    <span class="site-search-hints">
      <span><kbd>↑</kbd><kbd>↓</kbd> {t('search.hint.navigate')}</span>
      <span><kbd>↵</kbd> {t('search.hint.open')}</span>
      <span><kbd>Esc</kbd> {t('search.hint.close')}</span>
    </span>
    <span class="site-search-count">{t('search.count', { count: results.length })}</span>
  </div>
</SearchPopup>
