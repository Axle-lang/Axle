<script>
  // Renders a prose doc page (mdsvex component) inside the docs shell.
  // Crumb comes from the generated nav; the TOC is derived from the
  // rendered headings (rehype-slug gives them ids).
  import { DocLayout, getSite, Seo } from '@axle-lang/ui';
  import { pages } from '$lib/prose.js';

  let { data } = $props();
  const { nav } = getSite();

  const entry = $derived(pages[data.slug]);

  const crumb = $derived.by(() => {
    const href = '/' + data.slug;
    for (const sec of nav ?? []) {
      const it = sec.items.find((i) => i.href === href);
      if (it) return `${sec.title} / ${it.label}`;
    }
    return data.slug;
  });

  let article = $state(null);
  let toc = $state([]);
  $effect(() => {
    data.slug; // re-run on navigation
    if (!article) return;
    toc = Array.from(article.querySelectorAll('h2[id], h3[id]')).map((h) => ({
      id: h.id,
      label: h.textContent,
      sub: h.tagName === 'H3'
    }));
  });
</script>

<Seo title={entry?.title} description={entry?.description} />

<DocLayout {crumb} {toc}>
  <div bind:this={article} class="prose dark:prose-invert max-w-none prose-headings:scroll-mt-20">
    {#if entry}
      {@const Page = entry.Component}
      <Page />
    {/if}
  </div>
  {#if entry?.tags?.length}
    <div class="not-prose mt-10 flex flex-wrap gap-2 border-t border-line pt-6">
      {#each entry.tags as t}
        <span class="rounded-md border border-line bg-surface px-2 py-0.5 text-[12px] text-muted"
          >{t}</span
        >
      {/each}
    </div>
  {/if}
</DocLayout>
