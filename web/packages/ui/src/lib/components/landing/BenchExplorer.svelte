<script lang="ts">
  // Full benchmark view (à la `axle bench`). Programs grouped by category;
  // each shows a metric table (columns grouped Run / Compile / Output,
  // best value per column highlighted, rows sorted fastest-run first) and
  // the per-language source in a collapsible block.
  import type { BenchData, BenchResult, Metric } from '../../utils/types.js';
  import Code from '../code/Code.svelte';
  import Card from '../molecules/Card.svelte';
  import { cn } from '@mirabelle-labs/vital-ui/utils';
  import { tab } from '../../utils/variants.js';
  import { t } from 'svelte-i18n';
  import { K } from '../../i18n/index.js';

  // `primary` names the reference language whose row is tinted so it
  // stands out from the others; defaults to Axle (this being Axle's site).
  let { data, primary = 'Axle' }: { data: BenchData; primary?: string } = $props();

  let selected = $state<Record<string, string>>({});
  const pick = (name: string, sources: Record<string, string>) =>
    selected[name] ?? Object.keys(sources)[0];

  // Consecutive metrics sharing a `group` form a spanning header cell.
  const groups = $derived.by(() => {
    const out: { group: string; metrics: Metric[] }[] = [];
    for (const m of data.metrics) {
      const last = out[out.length - 1];
      if (last && last.group === m.group) last.metrics.push(m);
      else out.push({ group: m.group, metrics: [m] });
    }
    return out;
  });
  const startsGroup = (i: number) => i > 0 && data.metrics[i - 1].group !== data.metrics[i].group;

  function fmt(v: number | string, unit: string) {
    const n = Number(v) || 0;
    if (unit === 'B') return n >= 1024 ? (n / 1024).toFixed(0) + ' KB' : n + ' B';
    if (unit === 'KB') return n >= 1024 ? (n / 1024).toFixed(1) + ' MB' : n + ' KB';
    if (unit === 'ms') return n >= 1000 ? (n / 1000).toFixed(2) + ' s' : n + ' ms';
    return String(n);
  }
  const best = (results: BenchResult[], key: string) =>
    Math.min(...results.map((r) => Number(r[key]) || Infinity));
  const sorted = (results: BenchResult[]) =>
    [...results].sort((a, b) => (Number(a.runMs) || 0) - (Number(b.runMs) || 0));
  const slug = (s: string) =>
    s
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, '-')
      .replace(/(^-|-$)/g, '');
</script>

{#if data.categories.length > 1}
  <nav
    class="sticky top-16 z-10 -mx-2 mb-4 flex flex-wrap gap-1.5 border-b border-line bg-canvas/85 px-2 py-2 backdrop-blur"
  >
    {#each data.categories as cat}
      <a
        href={'#cat-' + slug(cat.name)}
        class="flex h-7 items-center rounded-md border border-line bg-surface pl-2.5 text-[12px] text-muted hover:text-fg"
        >{cat.name}
        <span class="ml-2.5 flex h-full items-center border-l border-line px-2 text-faint"
          >{cat.programs.length}</span
        ></a
      >
    {/each}
  </nav>
{/if}

{#each data.categories as cat}
  <div id={'cat-' + slug(cat.name)} class="mt-14 first:mt-0 scroll-mt-24">
    <h2
      class="text-[12px] font-semibold uppercase tracking-[0.1em] text-faint border-b border-line pb-2"
    >
      {cat.name}
    </h2>

    {#each cat.programs as p}
      <section class="mt-7">
        <h3 class="text-[18px] font-semibold tracking-tight font-mono">{p.name}</h3>
        {#if p.blurb}<p class="mt-1 text-[14px] text-muted">{p.blurb}</p>{/if}

        <Card class="mt-4 overflow-x-auto axle-scroll">
          <table class="w-full text-[13px] border-separate border-spacing-0">
            <thead>
              <tr class="bg-surface text-[11px] uppercase tracking-wider text-faint">
                <th rowspan="2" class="text-left font-semibold py-2 px-4 align-bottom"
                  >{$t(K.bench.variant)}</th
                >
                {#each groups as g}
                  <th
                    colspan={g.metrics.length}
                    class="font-semibold py-2 px-4 text-center border-l border-line"
                  >
                    {g.group}
                  </th>
                {/each}
              </tr>
              <tr class="bg-surface text-[11px] uppercase tracking-wider text-faint">
                {#each data.metrics as m, i}
                  <th
                    class={cn(
                      'font-medium py-1.5 px-4 text-right whitespace-nowrap',
                      startsGroup(i) && 'border-l border-line'
                    )}
                  >
                    {m.label}
                  </th>
                {/each}
              </tr>
            </thead>
            <tbody>
              {#each sorted(p.results) as r}
                {@const isPrimary = r.lang === primary}
                <tr
                  class={cn('hover:bg-surface/60 transition-colors', isPrimary && 'bg-accent/10')}
                >
                  <td
                    class={cn(
                      'py-2 px-4 border-t border-line font-mono whitespace-nowrap',
                      isPrimary && 'text-accent font-semibold'
                    )}
                  >
                    {r.lang} <span class="text-faint">{r.opt}</span>
                  </td>
                  {#each data.metrics as m, i}
                    {@const isBest = (Number(r[m.key]) || 0) === best(p.results, m.key)}
                    <td
                      class={cn(
                        'py-2 px-4 border-t border-line text-right font-mono whitespace-nowrap',
                        startsGroup(i) && 'border-l border-line',
                        isBest ? 'text-accent font-semibold' : 'text-muted'
                      )}>{fmt(r[m.key], m.unit)}</td
                    >
                  {/each}
                </tr>
              {/each}
            </tbody>
          </table>
        </Card>

        <details class="group mt-3">
          <summary
            class="cursor-pointer select-none text-[13px] text-muted hover:text-fg inline-flex items-center gap-1.5"
          >
            <span class="transition-transform group-open:rotate-90 text-faint">▸</span>
            {$t(K.bench.source)}
          </summary>
          <Card tone="surface" class="mt-2 p-3">
            <div class="flex flex-wrap gap-1">
              {#each Object.keys(p.sources) as l}
                <button
                  type="button"
                  onclick={() => (selected = { ...selected, [p.name]: l })}
                  class={tab({ active: pick(p.name, p.sources) === l, size: 'sm', tone: 'canvas' })}
                  >{l}</button
                >
              {/each}
            </div>
            <div class="mt-3">
              <Code code={p.sources[pick(p.name, p.sources)]} fontSize={12.5} lineHeight={20} />
            </div>
          </Card>
        </details>
      </section>
    {/each}
  </div>
{/each}
