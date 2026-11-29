<script lang="ts">
  import type { PageProps } from './$types';
  import { BenchExplorer, Seo, Eyebrow } from '@axle/ui';
  import Shell from '$lib/components/Shell.svelte';
  import { K } from '$lib/messages';
  import { version as siteVersion } from '$lib/site';
  import { t } from 'svelte-i18n';

  let { data }: PageProps = $props();

  // The benchmark set is stamped with the compiler version it was run
  // against; until CI produces real data it falls back to the live site
  // version so the badge still reads "for vX.Y.Z".
  const benchVersion = data.benchmarks.version ? `v${data.benchmarks.version}` : siteVersion;

  // A lateral category nav replaces the long scroll: pick a category and
  // only its table renders, fed to BenchExplorer as a single-category slice
  // (the same shape the landing teaser uses).
  const categories = data.benchmarks.categories ?? [];
  let selected = $state(0);
</script>

<Seo title={$t(K.page.benchmarks.seoTitle)} description={$t(K.page.benchmarks.seoDesc)} />

<Shell>
  <section class="max-w-[1000px] mx-auto px-6 pt-14 pb-24">
    <Eyebrow>{$t(K.page.benchmarks.eyebrow)}</Eyebrow>
    <h1 class="text-[clamp(30px,4vw,44px)] font-semibold tracking-[-0.02em] mt-3 leading-[1.1]">
      {$t(K.page.benchmarks.title)}
    </h1>
    <p class="mt-4 text-[16px] leading-relaxed text-muted max-w-[62ch]">
      {$t(K.page.benchmarks.lead)}
    </p>

    <div class="mt-10">
      {#if data.benchmarks.sample}
        <div class="rounded-lg border border-line bg-surface px-6 py-12 text-center">
          <p class="text-[15px] font-semibold">
            {$t(K.page.benchmarks.pendingTitle, { values: { version: benchVersion } })}
          </p>
          <p class="mt-2 mx-auto max-w-[52ch] text-[14px] text-muted">
            {$t(K.page.benchmarks.pendingBody)}
          </p>
        </div>
      {:else}
        <p class="mb-4 text-[13px] font-medium text-faint">
          {$t(K.page.benchmarks.runFor, { values: { version: benchVersion } })}
        </p>
        <div class="flex flex-col gap-6 md:flex-row md:gap-8">
          <nav
            class="md:sticky md:top-24 md:w-52 md:shrink-0 md:self-start"
            aria-label={$t(K.page.benchmarks.eyebrow)}
          >
            <ul class="flex flex-wrap gap-1.5 md:flex-col">
              {#each categories as cat, i}
                <li>
                  <button
                    type="button"
                    aria-current={selected === i ? 'page' : undefined}
                    onclick={() => (selected = i)}
                    class={selected === i
                      ? 'w-full rounded-md border border-accent/40 bg-accent/10 px-3 py-2 text-left text-[13px] font-medium text-accent transition-colors'
                      : 'w-full rounded-md border border-line bg-surface px-3 py-2 text-left text-[13px] text-muted transition-colors hover:text-fg'}
                  >
                    {cat.name}
                  </button>
                </li>
              {/each}
            </ul>
          </nav>
          <div class="min-w-0 flex-1">
            {#if categories[selected]}
              {#key selected}
                <BenchExplorer
                  data={{ metrics: data.benchmarks.metrics, categories: [categories[selected]] }}
                />
              {/key}
            {/if}
          </div>
        </div>
      {/if}
    </div>
  </section>
</Shell>
