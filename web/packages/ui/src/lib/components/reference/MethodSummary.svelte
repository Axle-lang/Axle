<script lang="ts">
  import type { DocMethod } from '../../utils/types.js';
  import Code from '../code/Code.svelte';
  import { t } from 'svelte-i18n';
  import { K } from '../../i18n/index.js';

  /**
   * Method summary table (Type | Method and description).
   */
  let { methods = [], dense = false }: { methods: DocMethod[]; dense?: boolean } = $props();

  const pad = $derived(dense ? 'py-2 px-4' : 'py-3 px-4');
  const anchorId = (m: DocMethod) => 'fn-' + m.name.toLowerCase();
  const shortSig = (m: DocMethod) => m.sig.split(' ! ')[0];
</script>

<div class="rounded-xl border border-line overflow-hidden overflow-x-auto axle-scroll">
  <table class="w-full text-[13px] border-separate border-spacing-0">
    <thead>
      <tr class="bg-surface text-left text-[12px] uppercase tracking-wider text-faint">
        <th class="font-semibold py-2.5 px-4 w-[1%] whitespace-nowrap">{$t(K.method.type)}</th>
        <th class="font-semibold py-2.5 px-4">{$t(K.method.summary)}</th>
      </tr>
    </thead>
    <tbody>
      {#each methods as m}
        <tr class="align-top hover:bg-surface/60 transition-colors">
          <td class="{pad} border-t border-line font-mono text-[12px] whitespace-nowrap">
            <Code code={m.ret} fontSize={12} lineHeight={18} class="!overflow-visible" />
          </td>
          <td class="{pad} border-t border-line">
            <a href={`#${anchorId(m)}`} class="font-mono text-[13px] text-accent hover:underline"
              >{shortSig(m)}</a
            >
            <span class="block text-muted mt-0.5 text-[13px] leading-snug">{@html m.desc}</span>
          </td>
        </tr>
      {/each}
    </tbody>
  </table>
</div>
