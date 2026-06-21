# Axle web

The Axle website: a **landing** site and a **docs** site, sharing one
design system. pnpm workspace, SvelteKit + Tailwind v4, fully static
(`adapter-static`), two independent Cloudflare Pages deployments.

The design system lives in its own repo and is consumed from npm as
[`@axle-lang/ui`](https://github.com/axle-lang/axle-docs-ui) — a
content-agnostic Svelte 5 + Tailwind v4 component library (components,
tokens, tokenizer, cn/variants/icons, routing + SEO, and the i18n chrome
catalog). The apps import it through its barrel; this repo holds zero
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
| `crates/axle_stdlib/axle/**` via `axle_doc --format json` | `gen-reference` | `apps/docs/src/content/reference/*.json`                                        |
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
