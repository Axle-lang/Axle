<script lang="ts">
  // Landing page — all copy lives in content/*.md, parsed at build
  // (see +page.server.ts). Library components are content-agnostic shells.
  import type { PageProps } from './$types';
  import {
    Hero,
    RecipeDeck,
    FeatureGrid,
    FeatureCard,
    ComparisonPanel,
    BenchExplorer,
    Section,
    SectionHeading,
    CTASection,
    Eyebrow,
    HandNote,
    Button,
    Icon,
    CopyCommand,
    Seo
  } from '@axle/ui';
  import Shell from '$lib/components/Shell.svelte';
  import { K } from '$lib/messages';
  import { docsOrigin, route, version as siteVersion } from '$lib/site';
  import { t } from 'svelte-i18n';

  let { data }: PageProps = $props();
  const L = data.landing;

  // The landing teaser shows one representative program per category in the
  // same table view as /benchmarks, switchable via tabs; the full set lives
  // at /benchmarks. Suppressed while the data is the placeholder sample so
  // the home page never shows numbers that aren't real measurements.
  const benchTabs =
    data.benchmarks.sample || !data.benchmarks.categories?.length
      ? []
      : data.benchmarks.categories
          .filter((cat) => cat.programs?.length)
          .map((cat) => ({
            label: cat.name,
            data: {
              metrics: data.benchmarks.metrics,
              categories: [{ name: cat.name, programs: [cat.programs[0]] }]
            }
          }));
  let selectedTab = $state(0);
  const benchVersion = data.benchmarks.version ? `v${data.benchmarks.version}` : siteVersion;
</script>

<Seo title={L.seo.title} description={L.seo.description} />

<Shell>
  <!-- HERO -->
  <Hero>
    {#snippet media()}
      <RecipeDeck recipes={data.recipes} />
    {/snippet}

    <div class="mb-4 md:mb-5">
      <HandNote>{@html L.hero.kicker}</HandNote>
    </div>
    <h1 class="text-[clamp(36px,5.2vw,58px)] leading-[1.04] font-semibold tracking-[-0.025em]">
      {@html L.hero.title}
    </h1>
    <p class="mt-6 text-[17px] leading-[1.6] text-muted max-w-[48ch]">{L.hero.lead}</p>
    <div class="mt-8 flex flex-wrap items-center gap-3">
      <Button href={route('guide')}>{L.hero.ctaPrimary} <Icon name="arrow" stroke={2} /></Button>
      <Button href={route('reference')} variant="secondary">{L.hero.ctaSecondary}</Button>
    </div>
    <CopyCommand command={L.hero.install} class="mt-7 max-w-[460px]" />
    <a
      class="mt-3 inline-flex items-center gap-1 text-[14px] text-muted underline underline-offset-2 hover:text-fg"
      href="/download"
    >
      {$t(K.action.downloadPrebuilt)}
      <Icon name="arrow" stroke={2} />
    </a>
  </Hero>

  <!-- WHY AXLE -->
  <FeatureGrid>
    {#snippet header()}
      <Eyebrow>{L.why.eyebrow}</Eyebrow>
      <h2 class="text-[clamp(27px,3.6vw,40px)] font-semibold tracking-[-0.02em] mt-3 leading-[1.1]">
        {@html L.why.title}
      </h2>
    {/snippet}

    {#each data.features as f}
      <FeatureCard icon={f.icon} title={f.title}>{@html f.desc}</FeatureCard>
    {/each}
  </FeatureGrid>

  <!-- SIDE BY SIDE (interactive — stays a component, fed by data) -->
  <ComparisonPanel scenarios={data.scenarios} />

  <!-- INSIDE THE OPTIMISER — sets up the benchmarks below by saying what the
       compiler actually proves, and just as plainly where it refuses to. -->
  <Section bordered>
    <!-- The heading is hand-rolled rather than <SectionHeading>: that component
         renders `title` as text, and this one carries an accent span. Same
         markup and classes as the "Why Axle" heading above. -->
    <div class="max-w-[700px]">
      <Eyebrow>{L.optimiser.eyebrow}</Eyebrow>
      <h2 class="text-[clamp(27px,3.6vw,40px)] font-semibold tracking-[-0.02em] mt-3 leading-[1.1]">
        {@html L.optimiser.title}
      </h2>
      <p class="mt-4 text-[16px] leading-relaxed text-muted">{@html L.optimiser.lead}</p>
    </div>

    <div
      class="mt-10 grid gap-px bg-line rounded-2xl overflow-hidden border border-line sm:grid-cols-3"
    >
      {#each L.optimiser.points as p}
        <div class="bg-surface p-6">
          <h3 class="text-[15px] font-semibold tracking-[-0.01em]">{p.title}</h3>
          <p class="mt-2 text-[14px] leading-[1.65] text-muted">{@html p.body}</p>
        </div>
      {/each}
    </div>

    <p class="mt-6 max-w-[680px] text-[13px] leading-[1.7] text-faint">
      {@html L.optimiser.note}
    </p>

    <div class="mt-6">
      <Button href={`${docsOrigin}/optimisations/bounds-checks`} variant="secondary">
        {L.optimiser.cta}
        <Icon name="arrow" stroke={2} />
      </Button>
    </div>
  </Section>

  <!-- BENCHMARKS -->
  <Section bordered>
    <SectionHeading eyebrow={L.bench.eyebrow} title={L.bench.title}>{L.bench.note}</SectionHeading>
    {#if benchTabs.length}
      <p class="mt-6 text-[13px] font-medium text-faint">
        {$t(K.page.benchmarks.runFor, { values: { version: benchVersion } })}
      </p>
      <div class="mt-4 flex flex-wrap gap-1.5" role="tablist" aria-label={L.bench.eyebrow}>
        {#each benchTabs as tab, i}
          <button
            type="button"
            role="tab"
            aria-selected={selectedTab === i}
            onclick={() => (selectedTab = i)}
            class={selectedTab === i
              ? 'h-8 rounded-md border border-accent/40 bg-accent/10 px-3 text-[13px] font-medium text-accent transition-colors'
              : 'h-8 rounded-md border border-line bg-surface px-3 text-[13px] text-muted hover:text-fg transition-colors'}
            >{tab.label}</button
          >
        {/each}
      </div>
      <div class="mt-4 max-w-[880px]">
        {#key selectedTab}
          <BenchExplorer data={benchTabs[selectedTab].data} />
        {/key}
      </div>
    {:else}
      <p class="mt-6 max-w-[52ch] text-[14px] text-muted">
        {$t(K.page.benchmarks.pendingTitle, { values: { version: benchVersion } })}
      </p>
    {/if}
    <div class="mt-6">
      <Button href={route('benchmarks')} variant="secondary"
        >{$t(K.action.seeAllBenchmarks)} <Icon name="arrow" stroke={2} /></Button
      >
    </div>
  </Section>

  <!-- ROADMAP -->
  <Section bordered>
    <Eyebrow>{L.roadmap.eyebrow}</Eyebrow>
    <h2 class="text-[clamp(27px,3.6vw,40px)] font-semibold tracking-[-0.02em] mt-3 leading-[1.1]">
      {@html L.roadmap.title}
    </h2>
    <p class="mt-4 max-w-[62ch] text-[16px] leading-relaxed text-muted">{L.roadmap.lead}</p>
    <div class="mt-8 grid gap-4 sm:grid-cols-2">
      {#each L.roadmap.items as item}
        <div class="rounded-lg border border-line bg-surface p-5">
          <div class="flex items-center gap-2.5">
            <span
              class="rounded border border-accent/40 bg-accent/10 px-2 py-0.5 text-[11px] font-medium text-accent"
              >Planned</span
            >
            <h3 class="text-[15px] font-semibold">{item.title}</h3>
          </div>
          <p class="mt-2 text-[14px] leading-relaxed text-muted">{@html item.body}</p>
        </div>
      {/each}
    </div>
  </Section>

  <!-- CTA -->
  <CTASection>
    <div class="mb-4 md:mb-5">
      <HandNote>{@html L.cta.kicker}</HandNote>
    </div>
    <h2
      class="text-[clamp(28px,4vw,44px)] font-semibold tracking-[-0.025em] leading-[1.08] max-w-[720px] mx-auto"
    >
      {@html L.cta.title}
    </h2>
    <p class="mt-5 text-[17px] text-muted max-w-[52ch] mx-auto">{L.cta.lead}</p>
    <div class="mt-8 flex flex-wrap justify-center gap-3">
      <Button href={route('guide')}>{L.cta.ctaPrimary} <Icon name="arrow" stroke={2} /></Button>
      <Button href={route('repo')} variant="secondary"><Icon name="git" /> {L.cta.ctaRepo}</Button>
    </div>
  </CTASection>
</Shell>
