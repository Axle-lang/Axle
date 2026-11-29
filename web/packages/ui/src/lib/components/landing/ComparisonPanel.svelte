<script lang="ts">
  import Code from '../code/Code.svelte';
  import Section from '../molecules/Section.svelte';
  import SectionHeading from '../molecules/SectionHeading.svelte';
  import Card from '../molecules/Card.svelte';
  import { tab, segmented } from '../../utils/variants.js';

  /**
   * "Side by side" — pick a task (scenario) × a language. Both selections persist
   * independently. Data comes from the route (parsed from content/scenarios/*.md).
   */
  interface Scenario {
    label: string;
    file: string;
    axle: string;
    langs: Record<string, { src: string; note: string }>;
  }

  let { scenarios = [] }: { scenarios?: Scenario[] } = $props();

  let si = $state(0);
  let li = $state(0);

  const scenario = $derived(scenarios[si]);
  const langKeys = $derived(scenario ? Object.keys(scenario.langs) : []);
  const lang = $derived(langKeys[Math.min(li, langKeys.length - 1)]);
  const ref = $derived((scenario && lang && scenario.langs[lang]) || { src: '', note: '' });
</script>

<Section bordered>
  <SectionHeading eyebrow="Side by side" title="The same job. Far less ceremony.">
    Pick a task, then pick the language you would otherwise reach for. Same outcome — Axle just asks
    less of you to get there.
  </SectionHeading>

  <div class="mt-8 flex flex-wrap gap-2">
    {#each scenarios as s, i}
      <button type="button" onclick={() => (si = i)} class={segmented({ active: i === si })}
        >{s.label}</button
      >
    {/each}
  </div>

  <Card class="mt-5 overflow-hidden">
    <div class="grid md:grid-cols-2">
      <div class="bg-surface p-5 md:border-r border-line">
        <div class="flex items-center gap-2 mb-3.5">
          <span
            class="text-[11px] font-semibold uppercase tracking-wider text-accent rounded bg-accent-soft px-2 py-0.5"
            >Axle</span
          >
          <span class="text-[12px] text-faint font-mono">{scenario?.file}</span>
        </div>
        <Code code={scenario?.axle ?? ''} fontSize={13} lineHeight={21} />
      </div>

      <div class="bg-canvas p-5 border-t md:border-t-0 border-line">
        <div class="flex items-center gap-1 mb-3.5">
          {#each langKeys as l, i}
            <button
              type="button"
              onclick={() => (li = i)}
              class={tab({ active: l === lang, size: 'sm' })}>{l}</button
            >
          {/each}
        </div>
        <Code code={ref.src} fontSize={13} lineHeight={21} />
      </div>
    </div>
    <div class="px-5 py-3 border-t border-line flex items-start gap-2.5 text-[13.5px] text-muted">
      <span class="mt-[7px] h-1.5 w-1.5 shrink-0 rounded-full bg-accent"></span>
      <span class="leading-relaxed">{ref.note}</span>
    </div>
  </Card>
</Section>
