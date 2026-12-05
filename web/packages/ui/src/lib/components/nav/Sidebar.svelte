<script lang="ts">
  import { page } from '$app/state';
  import { getSite, type NavSection } from '../../site/site.js';
  import { navItem } from '../../utils/variants.js';

  // Sidebar sections come from the site context (generated from
  // docs/public/SUMMARY.md by gen-nav). The active item is derived from
  // the current URL — no prop to thread through every page.
  const { nav } = getSite();
  const sections: NavSection[] = nav ?? [];

  const norm = (p: string) => (p === '/' ? '/' : p.replace(/\/$/, ''));

  const itemClass = (href: string, indent?: boolean) =>
    navItem({ active: norm(page.url.pathname) === norm(href), indent: !!indent });
</script>

<aside
  class="hidden lg:block w-[280px] shrink-0 sticky top-14 self-start h-[calc(100vh-3.5rem)] overflow-y-auto axle-scroll border-r border-line px-4 py-6"
>
  {#each sections as sec}
    <div class="mb-1">
      <div
        class="px-3 mt-4 mb-1.5 text-[11px] font-semibold uppercase tracking-[0.08em] text-faint"
      >
        {sec.title}
      </div>
      {#each sec.items as it}
        <a href={it.href} class={itemClass(it.href, it.indent)}>{it.label}</a>
      {/each}
    </div>
  {/each}
</aside>
