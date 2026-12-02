import { defineConfig } from 'svedocs/config';
import { en, zh } from './src/lib/messages.ts';

export default defineConfig({
  site: {
    name: 'QuaLix',
    title: 'QuaLix',
    description: '面向 QuaEngine 的 Cleanroom 游戏视频编解码器：无损 RGBA、自适应 VBR、严格 CBR、HDR10 与多引擎解码运行时。',
    url: process.env.DOCS_SITE_URL ?? 'https://video.quaengine.com',
  },
  content: { root: 'content' },
  build: { mode: 'static' },
  theme: {
    defaultMode: 'system',
    pageTransition: true,
    palette: { accent: '#136f63', neutral: '#536764' },
    fonts: {
      sans: '"Nunito Variable", "PingFang SC", "Microsoft YaHei", sans-serif',
      display: '"Nunito Variable", "PingFang SC", sans-serif',
      mono: 'ui-monospace, "SFMono-Regular", Consolas, monospace',
    },
    radius: '14px',
    brand: { label: 'QuaLix', href: '/', logo: '/brand/favicon.png', mark: false },
    nav: [
      { label: '文档', labelKey: 'nav.docs', href: '/docs' },
      { label: 'Quack', labelKey: 'nav.quack', href: '/docs/quack' },
      { label: 'v7 性能', labelKey: 'qlx.benchmarks', href: '/docs/benchmarks' },
      { label: '码流规范', labelKey: 'qlx.bitstream', href: '/docs/bitstream' },
      { label: 'API 参考', labelKey: 'nav.api', href: '/docs/api' },
      { label: 'QuaEngine', href: 'https://quaengine.com', external: true },
    ],
    social: [{ label: 'GitHub', href: 'https://github.com/QuaDevTeam/QuaLix', external: true }],
    footer: {
      text: 'QuaDevTeam · Apache-2.0',
      links: [
        { label: zh['qlx.overview'], labelKey: 'qlx.overview', href: '/docs' },
        { label: zh['qlx.bitstream'], labelKey: 'qlx.bitstream', href: '/docs/bitstream' },
        { label: zh['qlx.benchmarks'], labelKey: 'qlx.benchmarks', href: '/docs/benchmarks' },
      ],
    },
    codeTheme: { light: 'github-light', dark: 'github-dark' },
    code: { copyButton: true, lineNumbers: false, wrap: false },
  },
  i18n: {
    defaultLocale: 'zh',
    locales: [
      { code: 'zh', label: '简体中文', hreflang: 'zh-CN', ogLocale: 'zh_CN' },
      { code: 'en', label: 'English', hreflang: 'en', ogLocale: 'en_US' },
    ],
    messages: { zh, en },
  },
  search: { enabled: true, provider: 'local', scope: 'current' },
  ai: false,
  seo: { ogImage: false, sitemap: true, robots: true, defaultAuthor: 'QuaDevTeam', defaultAuthorType: 'Organization' },
  checks: { assets: true, translations: true, externalLinks: false },
});
