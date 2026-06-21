<script>
  import { PageShell, BenchExplorer, Seo, Eyebrow } from '@axle-lang/ui';
  import { K } from '$lib/messages.js';
  import { t } from 'svelte-i18n';

  let { data } = $props();
</script>

<Seo title={$t(K.page.benchmarks.seoTitle)} description={$t(K.page.benchmarks.seoDesc)} />

<PageShell>
  <section class="max-w-[1000px] mx-auto px-6 pt-14 pb-24">
    <Eyebrow>{$t(K.page.benchmarks.eyebrow)}</Eyebrow>
    <h1 class="text-[clamp(30px,4vw,44px)] font-semibold tracking-[-0.02em] mt-3 leading-[1.1]">
      {$t(K.page.benchmarks.title)}
    </h1>
    <p class="mt-4 text-[16px] leading-relaxed text-muted max-w-[62ch]">
      {$t(K.page.benchmarks.lead)}
      {#if data.benchmarks.sample}<span class="text-faint">{$t(K.page.benchmarks.sample)}</span
        >{/if}
    </p>

    <div class="mt-10">
      <BenchExplorer data={data.benchmarks} />
    </div>
  </section>
</PageShell>
