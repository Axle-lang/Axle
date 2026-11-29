<script lang="ts">
  import Icon from '../atoms/Icon.svelte';

  // Right "On this page" table of contents.
  let {
    items = [],
    editHref = '#'
  }: { items?: { id: string; label: string; sub?: boolean }[]; editHref?: string } = $props();
</script>

<aside
  class="hidden xl:block w-[232px] shrink-0 sticky top-14 self-start h-[calc(100vh-3.5rem)] overflow-y-auto axle-scroll py-10 px-6"
>
  <div class="text-[11px] font-semibold uppercase tracking-[0.08em] text-faint mb-3">
    On this page
  </div>
  {#each items as t}
    <a
      href={`#${t.id}`}
      class="block py-1.5 text-[13px] text-muted hover:text-fg transition-colors {t.sub
        ? 'pl-3 text-[12.5px]'
        : ''}">{t.label}</a
    >
  {/each}
  <div class="mt-6 pt-5 border-t border-line">
    <a href={editHref} class="flex items-center gap-2 text-[13px] text-muted hover:text-fg">
      <Icon name="edit" size={15} /> Suggest an edit
    </a>
  </div>
</aside>
