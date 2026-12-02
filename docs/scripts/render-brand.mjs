import { copyFile, readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

const brand = new URL('../static/brand/', import.meta.url);
const assets = new URL('../../assets/brand/', import.meta.url);
const svg = await readFile(new URL('qualix.svg', brand), 'base64');
const logo = `data:image/svg+xml;base64,${svg}`;
const styles = await readFile(new URL('../src/lib/brand.css', import.meta.url), 'utf8');
const font = await readFile(new URL(import.meta.resolve('@fontsource-variable/nunito/files/nunito-latin-wght-normal.woff2')), 'base64');

const browser = await chromium.launch();
try {
  const icon = await browser.newPage({ colorScheme: 'light' });
  await icon.setContent(`<style>body { margin: 0 } img { display: block; width: 100vw }</style><img src="${logo}">`);
  await icon.locator('img').evaluate(img => img.decode());
  for (const [size, filename] of [[64, 'favicon.png'], [1024, 'qualix.png']]) {
    await icon.setViewportSize({ width: size, height: size });
    await icon.screenshot({ omitBackground: true, path: fileURLToPath(new URL(filename, brand)) });
  }
  await copyFile(new URL('qualix.png', brand), new URL('qualix.png', assets));
  await icon.close();

  const cover = await browser.newPage({ viewport: { width: 1100, height: 310 }, deviceScaleFactor: 1.5 });
  await cover.setContent(`<!doctype html><html><head><style>
    @font-face { font-family: 'Nunito Variable'; src: url(data:font/woff2;base64,${font}); font-weight: 200 1000; }
    ${styles}
    * { box-sizing: border-box; }
    body { margin: 0; color: var(--ink); font-family: 'Nunito Variable', sans-serif; }
    main {
      display: grid; grid-template-columns: 1.4fr 1fr; align-items: center;
      height: 100vh; padding-inline: 70px 42px;
      background: radial-gradient(ellipse at 82% 44%, var(--accent-tint), transparent 65%), var(--paper);
    }
    h1 { margin: 0; font-size: 108px; }
    p { margin: 16px 0 0 4px; font-size: 21px; font-weight: 700; color: var(--muted); }
  </style></head><body><main>
    <div><h1 class="wordmark">Qua<span>Lix</span></h1><p>QLX · RGBA · Adaptive VBR / CBR · PQ10</p></div>
    <div class="artboard"><img src="${logo}" alt="" width="128" height="128"></div>
  </main></body></html>`);
  await cover.evaluate(async () => {
    await document.fonts.ready;
    await document.images[0].decode();
  });
  for (const mode of ['light', 'dark']) {
    await cover.evaluate(mode => { document.documentElement.dataset.theme = mode; }, mode);
    await cover.screenshot({ path: fileURLToPath(new URL(`readme-${mode}.png`, assets)) });
  }
} finally {
  await browser.close();
}
