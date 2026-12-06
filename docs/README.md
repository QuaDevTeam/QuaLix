# QuaLix Documentation

Built with [svedocs](https://www.npmjs.com/package/svedocs) and deployed to Cloudflare Workers Assets on `qualix.quaengine.com`.

## Commands

```sh
pnpm --dir docs install
pnpm --dir docs run dev
pnpm --dir docs run check
pnpm --dir docs run build
```

## Notes

- `pnpm --dir docs run brand` renders the favicon, social image and README covers from [the master logo](static/brand/qualix.svg) and the site's [brand styles](src/lib/brand.css).
- `pnpm --dir docs run examples` reads the official 48-frame 640×360 uncompressed Big Buck Bunny PNG master (Blender Foundation, CC-BY 3.0), encodes Lossless q0, High VBR (2.4 Mb/s), Balanced VBR (1.2 Mb/s), Strict CBR (1.2 Mb/s), and Compact VBR (450 kb/s) QLX streams plus a Frame-0 lossless poster via `target/release/qualix`, verifies bit-exact SHA-256 parity between Rust CLI decode and `@quajs/qualix` WASM across every frame, computes real PSNR/SSIM metrics, and highlights `examples/decode-canvas.ts` + `examples/decode-stream.rs`.
- `wrangler` publishes `docs/build/` to the `qualix-docs` Worker on `qualix.quaengine.com` with immutable cache headers for `/_app/immutable/*` and static `404.html`.
- Run `pnpm --dir docs exec wrangler dev --port 4378` and `DOCS_TEST_URL=http://127.0.0.1:4378 pnpm --dir docs test:smoke` to verify WebKit progressive enhancement, live canvas WASM decode, responsive tables, and all localized routes.
