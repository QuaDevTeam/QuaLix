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
- `pnpm --dir docs run examples` synthesizes an animated 16:9 straight-alpha RGBA specimen, encodes Lossless q0, Perceptual VBR, and Strict CBR QLX streams via `target/release/qualix`, verifies bit-exact SHA-256 parity between Rust CLI decode and `@quajs/qualix` WASM across all frames, and highlights `examples/decode-canvas.ts` + `examples/decode-stream.rs`.
- `wrangler` publishes `docs/build/` to the `qualix-docs` Worker on `qualix.quaengine.com` with immutable cache headers for `/_app/immutable/*` and static `404.html`.
- Run `pnpm --dir docs exec wrangler dev --port 4378` and `DOCS_TEST_URL=http://127.0.0.1:4378 pnpm --dir docs test:smoke` to verify WebKit progressive enhancement, live canvas WASM decode, responsive tables, and all localized routes.
