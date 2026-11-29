import { cva } from 'class-variance-authority';

// Variant definitions for the recurring interactive controls, so call
// sites pass props (active/size/tone) instead of hand-writing ternary
// class strings.

/** Segmented pill button — metric / language / source tabs. */
export const tab = cva(
  'flex items-center rounded-md font-medium cursor-pointer transition-colors',
  {
    variants: {
      size: { sm: 'h-7 px-2.5 text-[12px]', md: 'h-8 px-3 text-[12.5px]' },
      active: { true: 'bg-accent text-white', false: 'text-muted hover:text-fg' },
      // hover background depends on the surface the tab sits on
      tone: { surface: '', canvas: '' }
    },
    compoundVariants: [
      { active: false, tone: 'surface', class: 'hover:bg-surface' },
      { active: false, tone: 'canvas', class: 'hover:bg-canvas' }
    ],
    defaultVariants: { size: 'md', active: false, tone: 'surface' }
  }
);

/** Bordered segmented control — the comparison-panel task tabs. */
export const segmented = cva(
  'flex items-center h-8 px-3 rounded-lg border text-[12.5px] font-medium cursor-pointer transition-colors',
  {
    variants: {
      active: {
        true: 'bg-accent text-white border-accent',
        false: 'bg-canvas text-muted border-line hover:text-fg hover:border-faint'
      }
    },
    defaultVariants: { active: false }
  }
);

/** Docs sidebar nav item. */
export const navItem = cva('block rounded-md px-3 py-1.5 text-[13px] transition-colors', {
  variants: {
    active: {
      true: 'bg-accent-soft text-accent font-medium',
      false: 'text-muted hover:text-fg hover:bg-surface'
    },
    indent: { true: 'pl-7', false: '' }
  },
  defaultVariants: { active: false, indent: false }
});
