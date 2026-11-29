// Atoms
export { default as Icon } from './components/atoms/Icon.svelte';
export { default as Logo } from './components/atoms/Logo.svelte';
export { default as Button } from './components/atoms/Button.svelte';
export { default as Badge } from './components/atoms/Badge.svelte';
export { default as Kbd } from './components/atoms/Kbd.svelte';
export { default as CodeChip } from './components/atoms/CodeChip.svelte';
export { default as Eyebrow } from './components/atoms/Eyebrow.svelte';
export { default as Callout } from './components/atoms/Callout.svelte';
export { default as HandNote } from './components/atoms/HandNote.svelte';
export { default as ThemeToggle } from './components/atoms/ThemeToggle.svelte';
export { default as SearchButton } from './components/atoms/SearchButton.svelte';
export { default as Tag } from './components/atoms/Tag.svelte';

// Code
export { default as Code } from './components/code/Code.svelte';
export { default as CodeWindow } from './components/code/CodeWindow.svelte';
export { default as CopyCommand } from './components/code/CopyCommand.svelte';

// Molecules
export { default as DataTable } from './components/molecules/DataTable.svelte';
export { default as PageHeading } from './components/molecules/PageHeading.svelte';
export { default as Section } from './components/molecules/Section.svelte';
export { default as SectionHeading } from './components/molecules/SectionHeading.svelte';
export { default as Card } from './components/molecules/Card.svelte';

// Navigation
export { default as Header } from './components/nav/Header.svelte';
export { default as DocHeader } from './components/nav/DocHeader.svelte';
export { default as Sidebar } from './components/nav/Sidebar.svelte';
export { default as RightRail } from './components/nav/RightRail.svelte';
export { default as PrevNext } from './components/nav/PrevNext.svelte';
export { default as Footer } from './components/nav/Footer.svelte';

// Layout
export { default as DocLayout } from './components/layout/DocLayout.svelte';
export { default as PageShell } from './components/layout/PageShell.svelte';

// Landing (shells — the route fills them with content)
export { default as Hero } from './components/landing/Hero.svelte';
export { default as RecipeDeck } from './components/landing/RecipeDeck.svelte';
export { default as ComparisonPanel } from './components/landing/ComparisonPanel.svelte';
export { default as FeatureGrid } from './components/landing/FeatureGrid.svelte';
export { default as FeatureCard } from './components/landing/FeatureCard.svelte';
export { default as BenchExplorer } from './components/landing/BenchExplorer.svelte';
export { default as CTASection } from './components/landing/CTASection.svelte';

// Reference (business)
export { default as MethodSummary } from './components/reference/MethodSummary.svelte';
export { default as MethodDetail } from './components/reference/MethodDetail.svelte';

// Site / routing (cross-domain links + injected version via context)
export { buildSite, createRoute, setSite, getSite, DEFAULT_DOMAINS } from './site/site.js';
export { default as Seo } from './components/Seo.svelte';

// i18n (chrome catalog; keys via K; keysOf lets apps build keys for their
// own page-level messages, merged into the locale with addMessages)
export { initI18n, K, keysOf } from './i18n/index.js';
export type { Keys } from './i18n/index.js';

// Utilities & data
export { cn } from '@mirabelle-labs/vital-ui/utils';
export { highlight } from './utils/tokenizer.js';
export { icons } from './utils/icons.js';
export type { IconName } from './utils/icons.js';

// Shared content data shapes (the apps build these; re-exported for them)
export type {
  DocMethod,
  DocParam,
  DocThrow,
  Metric,
  BenchResult,
  BenchProgram,
  BenchCategory,
  BenchData
} from './utils/types.js';
export type { NavItem, NavSection, Site, RouteFn, RouteConfig } from './site/site.js';
