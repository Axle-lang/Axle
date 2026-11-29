# @axle/ui

The design system of the Axle web sites: Svelte 5 and Tailwind v4 components, the
routing helpers (`buildSite`, `setSite`, `getSite`) and the i18n chrome catalog the
landing and docs apps share. It is a private workspace package consumed as source:
there is no build step, an app imports `src/lib` directly.

```ts
import { Header, Footer, DocLayout, Seo } from '@axle/ui';
import { highlight } from '@axle/ui/tokenizer';
```

```css
@import '@axle/ui/app.css';
@source '../../../../packages/ui/src';
```

## Origin

The code comes from [`Axle-lang/axle-docs-ui`](https://github.com/Axle-lang/axle-docs-ui)
at version 0.1.3 (commit `5ce0315`), published until then as `@axle-lang/ui`. It keeps
that repository's MIT license ([`LICENSE`](LICENSE)); the rest of this repository is
under the license at its root.

The components build on [`@mirabelle-labs/vital-ui`](https://github.com/mirabelle-labs/vital-ui)
(MIT) wherever that keeps the rendered page the same.

## vital-ui: what is reused, what is kept

[`@mirabelle-labs/vital-ui`](https://github.com/mirabelle-labs/vital-ui) supplies the components
below. Their look is set by two layers, both in this package:

1. **Tokens.** [`src/lib/vital-tokens.css`](src/lib/vital-tokens.css) defines the names vital's variants
   write (`bg-primary-600`, `rounded-control`, `h-control-md`, `shadow-raised`…) on Axle's values. Colours
   point at Axle's variables in `app.css`, so they switch under `.dark` and `[data-theme='dark']` without a
   second palette. Only the names an adopted component uses are defined.
2. **Class overrides.** Where a vital variant has a value Axle does not (hover as opacity, `select-none`,
   `text-sm` at a different size, a fixed height), the Axle wrapper passes the Axle value through `class`.
   vital's `cn` is `twMerge(clsx())`, so the later class wins a conflict of the same group. twMerge does
   not dedupe every case (arbitrary widths, unknown radius names); those are handled as noted below.

Import from `@mirabelle-labs/vital-ui/components/<family>/<Name>`; the `cn` helper is
`@mirabelle-labs/vital-ui/utils`.

### Adopted

| Component                  | Vital piece                                              | Overrides and tokens                                                                                                                                                                                                                                                                                     | Old DOM and classes                                                                                                                                                                       | New DOM and classes                                                                                      |
| -------------------------- | -------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------- |
| `Button`                   | `button/Button`                                          | primary `hover:opacity-90`; secondary `bg-canvas text-fg border border-line hover:bg-surface`; `justify-normal gap-1.5 select-auto whitespace-normal disabled:opacity-100 cursor-pointer leading-normal`; md `px-5 text-[14px]`, sm `px-4`; tokens: accent ramp, `radius-control` 8px, `control-md` 44px | `<button type="button">` or `<a>`: `inline-flex items-center gap-1.5 font-medium cursor-pointer transition-colors rounded-lg bg-accent text-white hover:opacity-90 h-11 px-5 text-[14px]` | same element; the vital base classes plus the overrides above                                            |
| `Badge`                    | `badge/Badge` (subtle, neutral)                          | `border border-line h-auto px-2 py-0.5 text-[11px] leading-normal text-muted`; tokens: neutral fill transparent, `radius-inline` pill                                                                                                                                                                    | `<span>`: `inline-flex items-center rounded-full border border-line px-2 py-0.5 text-[11px] font-medium text-muted whitespace-nowrap`                                                     | `<span>`, same resolved values; the caller's class is merged first (see note)                            |
| `Kbd`                      | `misc/Kbd` (md)                                          | `inline font-sans text-muted bg-canvas rounded leading-normal`; token `spacing-4xs` 2px                                                                                                                                                                                                                  | `<kbd>`: `rounded border border-line bg-canvas px-1.5 py-0.5 text-[11px] font-sans text-muted`                                                                                            | `<kbd>`: `inline` replaces `inline-flex`; `py-4xs` = 2px                                                 |
| `Tag`                      | `badge/Tag` (primary, md)                                | `rounded-md h-auto px-2 py-0.5 text-[11px] font-semibold uppercase tracking-wider leading-normal`; tokens: accent-soft fill, accent ink; the icon is a child                                                                                                                                             | `<div>`: `inline-flex … rounded-md bg-accent-soft text-accent px-2 py-0.5 text-[11px] font-semibold uppercase tracking-wider`                                                             | `<span>`, same resolved values                                                                           |
| `CodeChip`                 | `typography/Code` (inline)                               | `rounded-md px-2 py-1 text-[12px] bg-surface text-muted`                                                                                                                                                                                                                                                 | `<code>`: `font-mono text-[12px] rounded-md border border-line bg-surface px-2 py-1 text-muted`                                                                                           | `<code>`, same resolved values (vital adds `border border-line font-mono`)                               |
| `Card`                     | `surface/Card` (outline for canvas, default for surface) | canvas: `bg-canvas`; both: `overflow-visible` and `![text-align:inherit]`; tokens: `shadow-raised` none, `radius-surface` 12px                                                                                                                                                                           | `<div class="card">` / `card-muted`                                                                                                                                                       | `<div>` with the vital base and the overrides above                                                      |
| `DataTable`                | `data/Table`, `Tr`, `Th`, `Td`                           | `border-separate border-spacing-0 text-[13.5px]`; rows `border-b-0`; head `bg-surface text-fg whitespace-nowrap`; body `text-muted`, code cells `font-mono text-accent text-[12.5px]`                                                                                                                    | `<div class="overflow-x-auto axle-scroll rounded-xl border border-line"><table>`                                                                                                          | same frame; vital's `Table` adds one inner `div.overflow-x-auto`, and `Th` adds `scope="col"`            |
| `Section`                  | `layout/Section`                                         | `py-20` on the band (the padding the inner column used); `bg-surface` and `border-t border-line` through vital's `bg` and `bordered`                                                                                                                                                                     | `<section>` > `div.max-w-[1180px] mx-auto px-6 py-20`                                                                                                                                     | `<section class="py-20 …">` > `div.max-w-[1180px] mx-auto px-6`                                          |
| `SectionHeading` (heading) | `typography/Heading` (level 2)                           | `weight="semibold"`; `mt-3 leading-[1.1] tracking-[-0.02em] text-[clamp(27px,3.6vw,40px)]` (and `sm:`)                                                                                                                                                                                                   | `<h2 class="text-[clamp(27px,3.6vw,40px)] font-semibold tracking-[-0.02em] mt-3 leading-[1.1]">`                                                                                          | `<h2>` with vital's `text-fg` and the overrides                                                          |
| `PageHeading` (title)      | `typography/Heading` (level 1)                           | `weight="semibold"`; `mt-3 text-[34px] sm:text-[34px] leading-tight tracking-[-0.02em]`                                                                                                                                                                                                                  | `<h1 class="mt-3 text-[34px] font-semibold tracking-[-0.02em] leading-tight">`                                                                                                            | `<h1>` with the overrides                                                                                |
| `Eyebrow`                  | `editorial/Eyebrow` (sm, as div)                         | tokens: `text-2xs` 12px with no line-height; `text-primary-fg` = accent                                                                                                                                                                                                                                  | `<div class="text-[12px] font-semibold tracking-[0.14em] text-accent uppercase">`                                                                                                         | `<div class="font-semibold uppercase tracking-[0.14em] text-2xs text-primary-fg">`                       |
| `ThemeToggle`              | `button/IconButton` (ghost, md, square)                  | `size-9 grid place-items-center border border-line bg-surface text-muted hover:bg-surface hover:text-fg`                                                                                                                                                                                                 | `<button class="h-9 w-9 grid place-items-center rounded-lg border border-line bg-surface text-muted hover:text-fg">`                                                                      | `<button type="button">` with the same values                                                            |
| `SearchButton`             | `button/Button` (outline, sm)                            | `flex justify-normal gap-2 bg-surface pl-3 pr-2 h-9 text-[13px] font-normal text-faint select-auto whitespace-normal hover:bg-surface hover:border-faint`                                                                                                                                                | `<button class="flex items-center gap-2 rounded-lg border border-line bg-surface pl-3 pr-2 h-9 text-[13px] text-faint hover:border-faint">`                                               | `<button type="button">` with the same values; the caller's `hidden sm:flex` still wins by cascade order |
| `cn`                       | `utils`                                                  | none                                                                                                                                                                                                                                                                                                     | local `twMerge(clsx())`                                                                                                                                                                   | vital's `cn` (same result for every class string Axle uses)                                              |

Equivalence was read from the generated CSS and the token file, not from a browser (no pixel check was run).
Examples: `text-2xs` is `font-size:.75rem` with no line-height rule; `rounded-control` is `.5rem`; `h-control-md`
is `2.75rem`; `text-sm` in Axle's theme is 13.5px, which is why the Button md sets `text-[14px]`.

Note on `Badge` and the caller's class: the old Badge emitted its classes next to the caller's, so the
stylesheet order decided conflicts. In `DocHeader` the base `px-2`, `text-[11px]` and `text-muted` won over
`px-1.5`, `text-[10.5px]` and `text-faint`. The new Badge merges the caller's class first so the same
values stay in effect. The call site's intent is not applied; changing it is an app edit.

### Kept (Axle), with the reason

| Component                                                                                            | Reason                                                                                                                                                                                                                                                                                                          |
| ---------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Callout`                                                                                            | Vital's icon slot is a fixed `flex items-center text-sm leading-relaxed` span (`calloutIconVariants`) with no class hook. Axle sets the 18px svg inline on the text baseline in a block span with `mt-0.5`. The two centre the icon differently; the vertical gap is a few pixels, estimated from line metrics. |
| `CopyCommand`                                                                                        | Vital hard-codes its own copy and check SVG glyphs and a 1600 ms feedback constant; Axle uses its `Icon` set and 1400 ms. Neither is an override.                                                                                                                                                               |
| `HandNote`                                                                                           | Its `size` prop is a free pixel value that Axle's API takes. Vital only offers `text-lg/2xl/3xl` tokens and has no style hook.                                                                                                                                                                                  |
| `CodeWindow`                                                                                         | Axle's `header`, `footer`, `meta` and `lights` snippets have no vital slot. Vital also sets `data-theme="dark"` on its root, which this bridge maps to Axle's dark palette, so the window would change palette in light mode.                                                                                   |
| `Code` and `tokenizer` (`highlight`)                                                                 | Vital's highlighter has no Axle grammar and emits 10 token kinds with other colours. The Axle tokenizer keeps its `t-*` output.                                                                                                                                                                                 |
| `Icon`, `Logo`                                                                                       | Vital's `Icon` renders Font Awesome glyphs, which are not a dependency. `Logo` has no vital counterpart.                                                                                                                                                                                                        |
| `Header`, `DocHeader`, `Footer`, `Sidebar`, `RightRail`, `PrevNext`, `DocLayout`, `PageShell`        | Site structure. They use the adopted pieces (`Button`, `Badge`, `SearchButton`, `ThemeToggle`, `Kbd`) and keep Axle's grid and rules. `Sidebar` keeps `navItem`: vital's navigation parts are not links with Axle's active state.                                                                               |
| `Hero`, `FeatureGrid`, `FeatureCard`, `CTASection`, `RecipeDeck`, `BenchExplorer`, `ComparisonPanel` | Landing shells. They use `Card`, `Section`, `Button`, `Code` where they fit. `tab` and `segmented` (in `utils/variants.ts`) stay: vital's `ToggleGroup` is a different element with its own fill, not converted in this change.                                                                                 |
| `MethodSummary`, `MethodDetail`                                                                      | Reference rendering built on `Code` and Axle's rules. No vital table with their columns.                                                                                                                                                                                                                        |
| `Seo`                                                                                                | Head metadata; vital has none.                                                                                                                                                                                                                                                                                  |

`utils/variants.ts` keeps `tab`, `segmented` and `navItem`. Its `button` variant was removed: `Button` no longer uses it.

### Public API

The exports and props of `src/lib/index.ts` are unchanged. Exported components no app imports (kept, since the API is fixed):
`Callout`, `Kbd`, `Code`, `CodeWindow`, `Card`, `DataTable`, `PageHeading`, `PageShell`, `PrevNext`, `RightRail`,
`Sidebar`, `DocHeader`, `Header`.

### Dependencies

- `clsx` and `tailwind-merge` are not imported by this package any more; they can go from `package.json`.
- `class-variance-authority` stays (`utils/variants.ts`).
- vital's own dependencies (`clsx`, `tailwind-merge`, `class-variance-authority`, `@fortawesome/fontawesome-free`) come with it. None of them needs a line here: the components never import Font Awesome.
