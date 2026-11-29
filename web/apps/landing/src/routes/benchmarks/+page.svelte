<script lang="ts">
  import type { PageProps } from './$types';
  import { Seo, Eyebrow } from '@axle/ui';
  import { categoryEntries } from '$lib/benchmarkCategories';
  import Shell from '$lib/components/Shell.svelte';
  import { K } from '$lib/messages';
  import { version as siteVersion } from '$lib/site';
  import { t } from 'svelte-i18n';

  let { data }: PageProps = $props();

  // The benchmark set is stamped with the compiler version it was run
  // against; until CI produces real data it falls back to the live site
  // version so the badge still reads "for vX.Y.Z".
  const benchVersion = data.benchmarks.version ? `v${data.benchmarks.version}` : siteVersion;

  // One prerendered page per category: the index only links to them, so a
  // crawler follows plain anchors instead of a client-side tab switch.
  const categories = $derived(categoryEntries(data.benchmarks));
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
        <h2 class="sr-only">{$t(K.page.benchmarks.categoriesHeading)}</h2>
        <ul class="grid gap-4 sm:grid-cols-2">
          {#each categories as { slug, category }}
            <li>
              <a
                href={`/benchmarks/${slug}`}
                class="block h-full rounded-lg border border-line bg-surface p-5 transition-colors hover:border-accent/40"
              >
                <h3 class="text-[16px] font-semibold">{category.name}</h3>
                <p class="mt-1 text-[12px] font-medium text-faint">
                  {$t(K.page.benchmarks.programsCount, {
                    values: { count: category.programs.length }
                  })}
                </p>
                <p class="mt-3 text-[13px] leading-relaxed text-muted">
                  {category.programs.map((program) => program.name).join(' · ')}
                </p>
              </a>
            </li>
          {/each}
        </ul>
      {/if}
    </div>
  </section>
</Shell>
