<script lang="ts">
  import type { DocMethod } from '../../utils/types.js';
  import { t } from 'svelte-i18n';
  import { K } from '../../i18n/index.js';

  /**
   * Full per-method detail block (signature, params, returns, throws).
   */
  let { methods = [] }: { methods: DocMethod[] } = $props();

  const anchorId = (m: DocMethod) => 'fn-' + m.name.toLowerCase();
</script>

<h3 class="mt-12 text-[18px] font-semibold tracking-tight" id="detail">
  {$t(K.method.detail)}
</h3>

{#each methods as m}
  <div id={anchorId(m)} class="scroll-mt-20 border-t border-line pt-7 mt-7 first:mt-5">
    <h4 class="group flex items-center gap-2 text-[16px] font-mono font-medium">
      <span class="text-line group-hover:text-accent transition-colors select-none">#</span>{m.name}
    </h4>

    <div
      class="mt-3 rounded-lg border border-line bg-surface px-4 py-3 font-mono text-[13.5px] overflow-x-auto axle-scroll"
    >
      {m.sig}
    </div>
    <p class="mt-3 text-[14.5px] leading-relaxed text-muted">{@html m.desc}</p>

    {#if m.params?.length}
      <div class="mt-4">
        <div class="text-[11px] font-semibold uppercase tracking-wider text-faint mb-1">
          {$t(K.method.parameters)}
        </div>
        {#each m.params as p}
          <div class="flex gap-3 py-1.5 border-t border-line text-[13.5px]">
            <code class="font-mono text-accent shrink-0">{p.name}</code>
            <span class="text-muted leading-relaxed">{@html p.desc}</span>
          </div>
        {/each}
      </div>
    {/if}

    {#if m.returns}
      <div class="mt-4 flex gap-3 text-[13.5px]">
        <span
          class="text-[11px] font-semibold uppercase tracking-wider text-faint shrink-0 w-[68px] pt-0.5"
          >{$t(K.method.returns)}</span
        >
        <span class="text-muted leading-relaxed">{@html m.returns}</span>
      </div>
    {/if}

    {#if m.throws?.length}
      <div class="mt-4">
        <div class="text-[11px] font-semibold uppercase tracking-wider text-faint mb-1.5">
          {$t(K.method.throws)}
        </div>
        {#each m.throws as th}
          <div class="flex gap-2.5 py-1.5 border-t border-line text-[13.5px] items-baseline">
            <code
              class="font-mono text-[12.5px] rounded-md bg-[#dc2626]/10 text-[#dc2626] dark:text-[#f87171] dark:bg-[#f87171]/10 px-2 py-0.5 shrink-0"
              >{th.type}</code
            >
            <span class="text-muted leading-relaxed">{@html th.desc}</span>
          </div>
        {/each}
      </div>
    {/if}
  </div>
{/each}
