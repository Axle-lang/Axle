# Axle web

The Axle website: a **landing** site and a **docs** site, sharing one
design system. pnpm workspace, SvelteKit + Tailwind v4, fully static
(`adapter-static`), two independent Cloudflare Pages deployments.

The design system is a workspace package, [`@axle/ui`](packages/ui), consumed
as source (no build step): Svelte 5 + Tailwind v4 components, tokenizer,
routing + SEO helpers and the i18n chrome catalogue. It builds on
[`@mirabelle-labs/vital-ui`](https://github.com/mirabelle-labs/vital-ui), whose
tokens are rewritten to Axle's values (`packages/ui/src/lib/vital-tokens.css`).
Everything is TypeScript.

```
web/
├── apps/
│   ├── landing/        axle-lang.dev  — hero, features, comparison, benchmarks
│   └── docs/           doc.axle-lang.dev — prose (mdsvex) + stdlib reference
├── packages/
│   └── ui/             @axle/ui — the design system shared by both apps
└── tools/              content generators (TypeScript, run by Node)
```

## Content is generated, never hand-duplicated

| Source of truth                                           | Generator       | Output (git-ignored unless noted)                                               |
| --------------------------------------------------------- | --------------- | ------------------------------------------------------------------------------- |
| repo `Cargo.toml` version                                 | `gen-version`   | `apps/{landing,docs}/src/lib/version.ts` _(committed)_                          |
| `crates/5-stdlib/axle_stdlib/axle/**` via `axle_doc --format json` | `gen-reference` | `apps/docs/src/content/reference/*.json`                                        |
| `docs/public/SUMMARY.md`                                     | `gen-nav`       | `apps/docs/src/lib/nav.json` _(committed)_                                      |
| `docs/public/**/*.md` (prose)                                | `gen-docs`      | `apps/docs/src/content/prose/**`                                                |
| `axle bench --format json`                                | `gen-bench`     | `apps/landing/src/lib/data/benchmarks.json` _(committed; sample until CI runs)_ |

Page copy that isn't compiler-derived lives in Markdown too:
`apps/landing/content/{landing,recipes,scenarios,features}` and the docs
prose — parsed at build, never inlined in `.svelte`.

## Commands

```bash
pnpm install
pnpm gen            # version + reference + nav + docs
pnpm gen:bench      # normalise axle bench results (keeps sample if none)
pnpm dev:landing    # or: pnpm --filter landing dev
pnpm dev:docs       # or: pnpm --filter docs dev
pnpm check          # svelte-check in every package (types)
pnpm lint           # prettier --check + eslint
pnpm build          # prebuild runs gen:version + gen:nav + gen:docs, then builds both
```

The generators in `tools/` are TypeScript files that Node runs itself
(`node tools/gen-docs.ts`): they use only syntax that can be erased, which needs
Node 22.18 or newer.

## Security headers

`web/csp.ts` is the Content-Security-Policy both sites pass to SvelteKit: in
`hash` mode the framework hashes each page's one inline script and writes the
policy into a `<meta>` tag, so `script-src` stays free of `'unsafe-inline'`.
`static/_headers` of each app carries what a `<meta>` cannot (`frame-ancestors`)
plus `nosniff` and the referrer policy; the landing's also fixes the content
type of `install.sh`. A new origin a page loads from (fonts, images) is added to
`web/csp.ts`, or the browser refuses it.

## Environment (per Cloudflare Pages project)

`PUBLIC_LANDING_DOMAIN`, `PUBLIC_DOCS_DOMAIN`, `PUBLIC_AXLE_VERSION` —
all optional, with production defaults in `@axle/ui`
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
`apps/landing/src/lib/site.ts` (`artifacts`) and **must** match the keys
the CI upload writes (`.github/workflows/release.yml`, the `release-r2` job):

| Key                              | Source artifact         |
| -------------------------------- | ----------------------- |
| `latest/axle-linux-amd64.deb`    | `package:deb`           |
| `latest/axle-windows-x86_64.msi` | `package:msi`           |
| `latest/axle-lang.vsix`          | `package:vsix`          |
| `latest/axle-lang-jetbrains.zip` | `package:jetbrains`     |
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

### What a release sets in motion

Pushing a `vX.Y.Z` tag, or running `release` by hand on `main` (which makes the
tag itself), starts `.github/workflows/release.yml`. Its first job refuses the
tag unless `tools/scripts/check-release-tag.sh` finds the same version in
`Cargo.toml`, a non-empty `CHANGELOG.md` section and the `README.md` badge, on a
commit that is on the default branch. Then:

| Step                | What it does                                              | Needs                                                    |
| ------------------- | --------------------------------------------------------- | -------------------------------------------------------- |
| `release-github`    | files the GitHub release: `.deb`, `.msi`, `.vsix`, JetBrains zip, `SHA256SUMS`, the changelog section as text | nothing: the workflow token |
| `release-r2`        | overwrites `latest/*` in the bucket                       | `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`          |
| `publish-apt`       | hands the signed `.deb` to the apt host                   | `APT_HOST`, `APT_DEPLOY_KEY`, `APT_HOST_FINGERPRINT`     |
| `deploy-web`        | rebuilds and deploys both sites once the bucket is updated | the Cloudflare pair above                               |

`.deb` signing reads `GPG_PRIVATE_KEY_B64` and `GPG_KEY_ID`. A step whose secrets are
unset is skipped with a warning, not failed. The last three steps run only when
the tag is the newest `vX.Y.Z`, so re-running an old tag files its GitHub release
and leaves what users download untouched.

R2's free tier (10 GB storage, free egress) covers latest-only hosting
comfortably. Override the download origin per Pages project with
`PUBLIC_DOWNLOADS_ORIGIN`.

## The `@axle/ui` design system

[`packages/ui`](packages/ui) is the presentation layer. It is content-agnostic:
it holds no page copy, and it takes everything route-aware (`$app/state`), the
i18n store and Svelte itself from the **consumer**, so the apps' own `svelte`,
`@sveltejs/kit` and `svelte-i18n` satisfy it. The apps import only its barrel:

```ts
import { Header, Footer, Seo, initI18n, setSite, buildSite, K } from '@axle/ui';
import { highlight } from '@axle/ui/tokenizer';
```

```css
@import '@axle/ui/app.css';
@source '../../../../packages/ui/src';
```

The `@source` line, in each app's Tailwind entry (`src/routes/layout.css`), makes
Tailwind scan the package's components: they live outside the app's root, so
their utilities would not be generated otherwise.

**Tokens.** `app.css` defines Axle's tokens (`--canvas`, `--surface`, `--fg`,
`--accent`, the `--sx-*` syntax colours). `vital-tokens.css` defines the
`vital-ui` tokens on top of them, so a vital component renders in Axle's colours.
Dark mode is the `dark` class on `<html>`; `data-theme="dark"` selects the same
palette, which is what `vital-ui` writes.

**Origin.** The code was imported from
[`axle-docs-ui`](https://github.com/Axle-lang/axle-docs-ui) 0.1.3, which this
workspace replaces: there is no `@axle-lang/ui` dependency left. The package keeps
that repository's MIT license, see [`packages/ui/LICENSE`](packages/ui/LICENSE).
