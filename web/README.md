# Axle web

The Axle website: a **landing** site and a **docs** site, sharing one
design system. pnpm workspace, SvelteKit + Tailwind v4, fully static
(`adapter-static`), two independent Cloudflare Pages deployments.

The design system lives in its own repo and is consumed from npm as
[`@axle-lang/ui`](https://github.com/axle-lang/axle-docs-ui) — a
content-agnostic Svelte 5 + Tailwind v4 component library (components,
tokens, tokenizer, cn/variants/icons, routing + SEO, and the i18n chrome
catalogue). The apps import it through its barrel; this repo holds zero
copy of the presentation layer.

```
web/
├── apps/
│   ├── landing/        axle-lang.dev  — hero, features, comparison, benchmarks
│   └── docs/           doc.axle-lang.dev — prose (mdsvex) + stdlib reference
└── tools/              content generators (run before build)
```

## Content is generated, never hand-duplicated

| Source of truth                                           | Generator       | Output (git-ignored unless noted)                                               |
| --------------------------------------------------------- | --------------- | ------------------------------------------------------------------------------- |
| repo `Cargo.toml` version                                 | `gen-version`   | `apps/{landing,docs}/src/lib/version.js` _(committed)_                          |
| `crates/5-stdlib/axle_stdlib/axle/**` via `axle_doc --format json` | `gen-reference` | `apps/docs/src/content/reference/*.json`                                        |
| `docs/src/SUMMARY.md`                                     | `gen-nav`       | `apps/docs/src/lib/nav.json` _(committed)_                                      |
| `docs/src/**/*.md` (prose)                                | `gen-docs`      | `apps/docs/src/content/prose/**`                                                |
| `axle bench --format json`                                | `gen-bench`     | `apps/landing/src/lib/data/benchmarks.json` _(committed; sample until CI runs)_ |

Page copy that isn't compiler-derived lives in Markdown too:
`apps/landing/content/{landing,recipes,scenarios,features}` and the docs
prose — parsed at build, never inlined in `.svelte`.

## Commands

```bash
pnpm install
pnpm gen            # version + reference + nav + docs
pnpm gen:bench      # normalise axle bench results (keeps sample if none)
pnpm --filter landing dev
pnpm --filter docs dev
pnpm build          # prebuild runs gen:version + gen:nav + gen:docs, then builds both
```

## Environment (per Cloudflare Pages project)

`PUBLIC_LANDING_DOMAIN`, `PUBLIC_DOCS_DOMAIN`, `PUBLIC_AXLE_VERSION` —
all optional, with production defaults in `@axle-lang/ui`
(`DEFAULT_DOMAINS`) and the version falling back to `Cargo.toml`. See
`apps/*/.env.example`.

`route(key)` resolves links across the two domains; same-site links stay
relative (so local dev works), cross-site links go absolute.

## Deploy

`.github/workflows/web.yml` builds and `wrangler pages deploy`s each app
to its project (`axle-landing`, `axle-docs`). `bench.yml` produces real
benchmark data (LLVM build → `axle bench` → `gen-bench` → commit).

## Downloads (`/download` → Cloudflare R2)

The landing `/download` page links straight to the **latest** release
artifacts hosted on a public **R2** bucket fronted by a custom domain
(`dl.axle-lang.dev`). R2 is object storage (S3-compatible); a Worker is
not involved — public object reads ride the CDN. Only the latest release
is kept: the release pipeline overwrites the same stable keys each tag,
so the page's URLs never change.

The keys the page links to live in
`apps/landing/src/lib/site.js` (`artifacts`) and **must** match the keys
the CI upload writes (`.gitlab/ci/release.yml`, `release:r2`):

| Key                              | Source artifact         |
| -------------------------------- | ----------------------- |
| `latest/axle-linux-amd64.deb`    | `package:deb`           |
| `latest/axle-windows-x86_64.msi` | `package:msi`           |
| `latest/axle-lang.vsix`          | `package:vsix`          |
| `latest/version.json`            | written by `release:r2` |

One-time Cloudflare setup:

1. Create the bucket: `wrangler r2 bucket create axle-downloads`.
2. Attach the custom domain `dl.axle-lang.dev` to the bucket (R2 →
   bucket → Settings → Public access → Custom Domains). This makes the
   `latest/*` objects publicly downloadable over the CDN.
3. Give the CI token `Workers R2 Storage: Edit` and add
   `CLOUDFLARE_API_TOKEN` + `CLOUDFLARE_ACCOUNT_ID` as masked CI/CD
   variables (the Pages-deploy token already used by `web:deploy` can
   carry the extra R2 scope). Override the bucket name with `R2_BUCKET`
   if it differs.

R2's free tier (10 GB storage, free egress) covers latest-only hosting
comfortably. Override the download origin per Pages project with
`PUBLIC_DOWNLOADS_ORIGIN`.

## The `@axle-lang/ui` design system

The presentation layer is content-agnostic and lives in its own repo
([`axle-docs-ui`](https://github.com/axle-lang/axle-docs-ui)), published
to npm as `@axle-lang/ui`. The seam is clean: the apps consume **only**
the package barrel (no deep imports), and the library pulls everything
route-aware (`$app/state`), the i18n store, and Svelte itself from the
**consumer** via `peerDependencies` — so it holds zero copy of the
runtime, which the apps' own `svelte`, `@sveltejs/kit`, and `svelte-i18n`
satisfy.

```js
import { Header, Footer, Seo, initI18n, setSite, buildSite, K } from '@axle-lang/ui';
import '@axle-lang/ui/app.css';
```

Each app's Tailwind entry (`src/routes/layout.css`) registers the
package as a scan source so its component utilities are generated:
`@source '@axle-lang/ui';`.

To pick up a new design-system release, bump `@axle-lang/ui` in both
`apps/*/package.json` and re-run `pnpm install`.
