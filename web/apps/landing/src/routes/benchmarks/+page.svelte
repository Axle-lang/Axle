<script>
  import { BenchExplorer, Seo, Eyebrow } from '@axle-lang/ui';
  import Shell from '$lib/components/Shell.svelte';
  import { K } from '$lib/messages.js';
  import { version as siteVersion } from '$lib/site.js';
  import { t } from 'svelte-i18n';

  let { data } = $props();

  // The benchmark set is stamped with the compiler version it was run
  // against; until CI produces real data it falls back to the live site
  // version so the badge still reads "for vX.Y.Z".
  const benchVersion = data.benchmarks.version ? `v${data.benchmarks.version}` : siteVersion;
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
        <BenchExplorer data={data.benchmarks} />
      {/if}
    </div>
  </section>
</Shell>
