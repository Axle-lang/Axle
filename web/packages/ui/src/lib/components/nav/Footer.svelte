<script lang="ts">
  import Logo from '../atoms/Logo.svelte';
  import { getSite } from '../../site/site.js';
  import { t } from 'svelte-i18n';
  import { K } from '../../i18n/index.js';

  const { route } = getSite();
  const cols = $derived([
    {
      title: $t(K.footer.docs),
      links: [
        [$t(K.footer.link.guide), route('guide')],
        [$t(K.footer.link.reference), route('reference')],
        [$t(K.footer.link.recipes), route('recipes')]
      ]
    },
    {
      title: $t(K.footer.project),
      links: [
        [$t(K.footer.link.repo), route('repo')],
        [$t(K.footer.link.roadmap), route('roadmap')],
        [$t(K.footer.link.issues), route('issues')]
      ]
    },
    {
      title: $t(K.footer.language),
      links: [
        [$t(K.footer.link.memory), route('memory')],
        [$t(K.footer.link.simd), route('simd')],
        [$t(K.footer.link.ffi), route('ffi')]
      ]
    }
  ]);
</script>

<footer class="border-t border-line bg-surface">
  <div
    class="max-w-[1180px] mx-auto px-6 py-14 grid sm:grid-cols-2 lg:grid-cols-[1.4fr_1fr_1fr_1fr] gap-10"
  >
    <div>
      <span class="flex items-center gap-2.5 text-fg">
        <Logo size={20} /><span class="text-[16px] font-semibold tracking-tight">Axle</span>
      </span>
      <p class="mt-4 text-[13px] leading-relaxed text-muted max-w-[34ch]">
        {$t(K.footer.tagline)}
      </p>
    </div>
    {#each cols as col}
      <div class="flex flex-col gap-2.5 text-[13.5px]">
        <span class="text-[12px] font-semibold uppercase tracking-wider text-faint mb-1"
          >{col.title}</span
        >
        {#each col.links as [label, href]}
          <a {href} class="text-muted hover:text-fg">{label}</a>
        {/each}
      </div>
    {/each}
  </div>
  <div class="border-t border-line">
    <div
      class="max-w-[1180px] mx-auto px-6 h-14 flex items-center justify-between text-[12.5px] text-faint"
    >
      <span>© 2026 Axle Language</span>
      <span class="font-mono">{$t(K.footer.note)}</span>
    </div>
  </div>
</footer>
