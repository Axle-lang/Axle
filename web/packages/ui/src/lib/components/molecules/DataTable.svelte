<script lang="ts">
  import { Table, Tr, Th, Td } from '@mirabelle-labs/vital-ui/components/data/Table';

  interface CodeCell {
    code?: boolean;
    text: string;
  }
  type Cell = string | CodeCell;

  /**
   * Generic doc table. Pass `head` (column labels) and `rows` (array of cell arrays).
   * A cell can be a string, or { code:true, text } to render monospace/accent.
   * Vital's table parts; the frame, the rules and the text colours are Axle's.
   */
  let { head = [], rows = [] }: { head?: string[]; rows?: Cell[][] } = $props();

  const isCode = (c: Cell): boolean => typeof c === 'object' && !!c?.code;
  const text = (c: Cell): string => (typeof c === 'object' ? c.text : c);
</script>

<div class="rounded-xl border border-line axle-scroll">
  <Table class="border-separate border-spacing-0 text-[13.5px]">
    {#if head.length}
      <thead>
        <Tr class="border-b-0 bg-surface text-left">
          {#each head as h}
            <Th class="py-2.5 px-4 text-fg whitespace-nowrap font-semibold">{h}</Th>
          {/each}
        </Tr>
      </thead>
    {/if}
    <tbody>
      {#each rows as row}
        <Tr class="border-b-0">
          {#each row as cell}
            <Td
              class="py-2.5 px-4 border-t border-line {isCode(cell)
                ? 'font-mono text-accent text-[12.5px] whitespace-nowrap'
                : 'text-muted'}">{text(cell)}</Td
            >
          {/each}
        </Tr>
      {/each}
    </tbody>
  </Table>
</div>
