<script lang="ts">
  import type { PageProps } from './$types';
  import { BenchExplorer, Seo, Eyebrow } from '@axle/ui';
  import { t } from 'svelte-i18n';
  import Shell from '$lib/components/Shell.svelte';
  import { K } from '$lib/messages';
  import { version as siteVersion } from '$lib/site';

  let { data }: PageProps = $props();

  const benchVersion = $derived(data.version ? `v${data.version}` : siteVersion);
  const programCount = $derived(data.category.programs.length);
  const programNames = $derived(data.category.programs.map((program) => program.name).join(', '));
</script>

<Seo
  title={$t(K.page.benchmarks.categorySeoTitle, { values: { category: data.category.name } })}
  description={$t(K.page.benchmarks.categorySeoDesc, {
    values: { category: data.category.name, count: programCount, programs: programNames }
  })}
/>

<Shell>
  <section class="max-w-[1000px] mx-auto px-6 pt-14 pb-24">
    <nav aria-label="Breadcrumb" class="text-[13px] text-faint">
      <a href="/benchmarks" class="hover:text-fg">{$t(K.page.benchmarks.eyebrow)}</a>
      <span aria-hidden="true"> / </span>
      <span class="text-muted">{data.category.name}</span>
    </nav>

    <Eyebrow class="mt-6">{$t(K.page.benchmarks.eyebrow)}</Eyebrow>
    <h1 class="text-[clamp(30px,4vw,44px)] font-semibold tracking-[-0.02em] mt-3 leading-[1.1]">
      {$t(K.page.benchmarks.categoryTitle, { values: { category: data.category.name } })}
    </h1>
    <p class="mt-4 text-[16px] leading-relaxed text-muted max-w-[62ch]">
      {$t(K.page.benchmarks.categoryLead, {
        values: { count: programCount, programs: programNames }
      })}
    </p>
    <p class="mt-4 text-[13px] font-medium text-faint">
      {$t(K.page.benchmarks.runFor, { values: { version: benchVersion } })}
    </p>

    <div class="mt-10">
      <BenchExplorer data={{ metrics: data.metrics, categories: [data.category] }} />
    </div>

    <nav
      aria-label={$t(K.page.benchmarks.otherCategories)}
      class="mt-16 flex flex-wrap justify-between gap-4 border-t border-line pt-6 text-[14px]"
    >
      {#if data.previous}
        <a href={`/benchmarks/${data.previous.slug}`} class="text-muted hover:text-fg">
          ← {data.previous.name}
        </a>
      {:else}
        <span></span>
      {/if}
      <a href="/benchmarks" class="text-muted hover:text-fg">
        {$t(K.page.benchmarks.allCategories)}
      </a>
      {#if data.next}
        <a href={`/benchmarks/${data.next.slug}`} class="text-muted hover:text-fg">
          {data.next.name} →
        </a>
      {:else}
        <span></span>
      {/if}
    </nav>
  </section>
</Shell>
