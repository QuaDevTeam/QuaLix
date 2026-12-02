import { sveltekit } from '@sveltejs/kit/vite';
import tailwindcss from '@tailwindcss/vite';
import { defineConfig } from 'vite';
import { svedocs } from 'svedocs/vite';
import config from './svedocs.config.ts';

export default defineConfig({
  plugins: [
    svedocs({ config, theme: { components: { Footer: '$lib/Footer.svelte', SearchPopup: '$lib/SearchPopup.svelte' } } }),
    tailwindcss(),
    sveltekit()
  ]
});
