<script lang="ts">
  // Stdlib API reference index — one card per module, fed by axle_doc.
  import type { PageProps } from './$types';
  import { DocLayout, Tag, Seo } from '@axle/ui';
  import { K } from '$lib/messages';
  import { t } from 'svelte-i18n';

  let { data }: PageProps = $props();
  const modules = $derived(data.modules);

  const toc = [{ id: 'modules', label: $t(K.page.reference.modules) }];
</script>

<Seo title={$t(K.page.reference.seoTitle)} description={$t(K.page.reference.seoDesc)} />

<DocLayout crumb={$t(K.page.reference.crumb)} {toc}>
  <Tag icon="package">{$t(K.page.reference.kind)}</Tag>
  <h1 class="mt-3 text-[32px] font-semibold tracking-[-0.02em]">{$t(K.page.reference.title)}</h1>
  <p class="mt-4 text-[16px] leading-[1.65] text-muted">{$t(K.page.reference.intro)}</p>

  <h2 id="modules" class="mt-10 text-[20px] font-semibold tracking-tight scroll-mt-20">
    {$t(K.page.reference.modules)}
    <span class="text-faint font-normal text-[15px]">({modules.length})</span>
  </h2>
  <div class="mt-4 grid gap-2 sm:grid-cols-2">
    {#each modules as m}
      <a
        href={`/reference/${m.slug}`}
        class="group flex items-center gap-2 rounded-lg border border-line bg-surface px-4 py-2.5 hover:border-accent/50 transition-colors"
      >
        <span class="font-mono text-[13.5px] text-accent group-hover:underline">{m.label}</span>
      </a>
    {/each}
  </div>
</DocLayout>
