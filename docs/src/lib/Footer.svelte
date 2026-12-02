<script lang="ts">
  import { Brand, FooterLinks } from 'svedocs/theme';
  import type { SvedocsFooterProps } from 'svedocs/theme/types';

  let { context }: SvedocsFooterProps = $props();
</script>

{#if context.config.theme.footer !== false && !context.isDocsPage}
  <footer class="site-footer" data-theme-component="footer">
    <div class="footer-signature">
      <Brand {context} />
      <small>{context.t('footer.text', { site: context.config.site.name })}</small>
    </div>
    <FooterLinks {context} />
  </footer>
{/if}
