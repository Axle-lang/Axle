<script lang="ts">
  import type { Snippet } from 'svelte';
  import DocHeader from '../nav/DocHeader.svelte';
  import Sidebar from '../nav/Sidebar.svelte';
  import RightRail from '../nav/RightRail.svelte';
  import PrevNext from '../nav/PrevNext.svelte';

  // Full docs shell: header + sidebar + main content + right TOC + prev/next.
  let {
    crumb = '',
    toc = [],
    prev,
    next,
    children
  }: {
    crumb?: string;
    toc?: { id: string; label: string; sub?: boolean }[];
    prev?: { label: string; href: string };
    next?: { label: string; href: string };
    children?: Snippet;
  } = $props();
</script>

<div class="min-h-screen flex flex-col">
  <DocHeader {crumb} />
  <div class="flex-1 w-full max-w-[1400px] mx-auto flex items-start">
    <Sidebar />
    <main class="flex-1 min-w-0 px-6 md:px-12 py-10 max-w-[860px]">
      <article>
        {@render children?.()}
        <PrevNext {prev} {next} />
      </article>
    </main>
    <RightRail items={toc} />
  </div>
</div>
