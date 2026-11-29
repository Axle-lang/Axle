<script lang="ts">
  // Generic stdlib reference page, fed by axle_doc JSON (data.mod).
  import type { ReferenceClass, ReferenceTrait } from '$lib/types';
  import type { PageProps } from './$types';
  import { DocLayout, MethodSummary, MethodDetail, CodeChip, Seo, Tag } from '@axle/ui';
  import { K } from '$lib/messages';
  import { t } from 'svelte-i18n';

  let { data }: PageProps = $props();
  const mod = $derived(data.mod);
  // The description is inline HTML (axle_doc renders the doc-comment
  // Markdown); strip tags for the plain-text SEO meta description.
  const seoDesc = $derived(
    (mod.description || '')
      .replace(/<[^>]*>/g, '')
      .split('\n')[0]
      .slice(0, 180)
  );

  const classId = (c: ReferenceClass) => 'class-' + c.name.toLowerCase();
  const traitId = (i: ReferenceTrait) => 'trait-' + i.name.toLowerCase();

  const toc = $derived.by(() => {
    const items: { id: string; label: string }[] = [];
    if (mod.freeFunctions?.length)
      items.push({ id: 'free-functions', label: $t(K.page.module.freeFunctions) });
    for (const c of mod.classes ?? []) items.push({ id: classId(c), label: 'class ' + c.name });
    for (const i of mod.traits ?? []) items.push({ id: traitId(i), label: 'trait ' + i.name });
    return items;
  });
</script>

<Seo title={mod.label} description={seoDesc} />

<DocLayout crumb={$t(K.page.module.crumbPrefix) + ' / ' + mod.label} {toc}>
  <Tag icon="package">{$t(K.page.module.kind)}</Tag>
  <h1 class="mt-3 text-[32px] font-semibold tracking-[-0.02em] leading-tight font-mono">
    {mod.label}
  </h1>
  {#if mod.description}
    <p class="mt-4 text-[15px] leading-[1.7] text-muted whitespace-pre-line">
      {@html mod.description}
    </p>
  {/if}

  {#if mod.freeFunctions?.length}
    <h2 id="free-functions" class="mt-10 text-[20px] font-semibold tracking-tight scroll-mt-20">
      {$t(K.page.module.freeFunctions)}
    </h2>
    <div class="mt-3"><MethodSummary methods={mod.freeFunctions} /></div>
    <MethodDetail methods={mod.freeFunctions} />
  {/if}

  {#each mod.classes ?? [] as c}
    <h2
      id={classId(c)}
      class="mt-12 text-[20px] font-semibold tracking-tight flex items-center gap-2 scroll-mt-20"
    >
      <span
        class="inline-grid h-6 w-6 place-items-center rounded-md bg-[#1d4ed8]/12 text-[#1d4ed8] dark:text-[#82aaff] dark:bg-[#82aaff]/12 text-[12px] font-mono font-bold"
        >C</span
      >
      class <span class="font-mono">{c.name}{c.generics}</span>
    </h2>
    {#if c.description}
      <p class="mt-3 text-[15px] leading-[1.7] text-muted whitespace-pre-line">
        {@html c.description}
      </p>
    {/if}
    {#if c.instantiations?.length}
      <div class="mt-4 flex items-center gap-2 flex-wrap">
        <span class="text-[12px] text-faint mr-1">{$t(K.page.module.instantiations)}</span>
        {#each c.instantiations as inst}<CodeChip>{inst}</CodeChip>{/each}
      </div>
    {/if}
    {#if c.constructors?.length}
      <h3 class="mt-8 text-[15px] font-semibold tracking-tight text-fg/90">
        {$t(K.page.module.constructors)}
      </h3>
      <div class="mt-3"><MethodSummary methods={c.constructors} /></div>
      <MethodDetail methods={c.constructors} />
    {/if}
    {#if c.methods?.length}
      <h3 class="mt-8 text-[15px] font-semibold tracking-tight text-fg/90">
        {$t(K.page.module.methods)}
      </h3>
      <div class="mt-3"><MethodSummary methods={c.methods} /></div>
      <MethodDetail methods={c.methods} />
    {/if}
  {/each}

  {#each mod.traits ?? [] as i}
    <h2
      id={traitId(i)}
      class="mt-12 text-[20px] font-semibold tracking-tight flex items-center gap-2 scroll-mt-20"
    >
      <span
        class="inline-grid h-6 w-6 place-items-center rounded-md bg-[#7c3aed]/12 text-[#7c3aed] dark:text-[#c4b5fd] dark:bg-[#c4b5fd]/12 text-[12px] font-mono font-bold"
        >T</span
      >
      trait <span class="font-mono">{i.name}{i.generics}</span>
    </h2>
    {#if i.description}
      <p class="mt-3 text-[15px] leading-[1.7] text-muted whitespace-pre-line">
        {@html i.description}
      </p>
    {/if}
    {#if i.methods?.length}
      <div class="mt-3"><MethodSummary methods={i.methods} /></div>
      <MethodDetail methods={i.methods} />
    {/if}
  {/each}
</DocLayout>
