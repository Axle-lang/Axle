/**
 * Icon path data (24x24 viewBox, stroke-based).
 * Use with <Icon name="search" /> — see Icon.svelte.
 * Each entry is an array of `d` attributes for <path>.
 */
export const icons = {
  search: ['M11 11m-7 0a7 7 0 1 0 14 0a7 7 0 1 0 -14 0', 'M21 21l-4.3 -4.3'],
  theme: ['M12 3a6 6 0 0 0 9 9a9 9 0 1 1 -9 -9'],
  git: [
    'M9 19c-4.3 1.4 -4.3 -2.5 -6 -3m12 5v-3.5c0 -1 .1 -1.4 -.5 -2c2.8 -.3 5.5 -1.4 5.5 -6a4.6 4.6 0 0 0 -1.3 -3.2a4.2 4.2 0 0 0 -.1 -3.2s-1.1 -.3 -3.5 1.3a12 12 0 0 0 -6.2 0c-2.4 -1.6 -3.5 -1.3 -3.5 -1.3a4.2 4.2 0 0 0 -.1 3.2a4.6 4.6 0 0 0 -1.3 3.2c0 4.6 2.7 5.7 5.5 6c-.6 .6 -.6 1.2 -.5 2v3.5'
  ],
  arrow: ['M5 12h14', 'M13 6l6 6l-6 6'],
  copy: [
    'M9 9m0 2a2 2 0 0 1 2 -2h7a2 2 0 0 1 2 2v7a2 2 0 0 1 -2 2h-7a2 2 0 0 1 -2 -2z',
    'M5 15H4a2 2 0 0 1 -2 -2V4a2 2 0 0 1 2 -2h9a2 2 0 0 1 2 2v1'
  ],
  check: ['M5 12l5 5l10 -11'],
  info: ['M12 12m-9 0a9 9 0 1 0 18 0a9 9 0 1 0 -18 0', 'M12 9h.01', 'M11 12h1v4h1'],
  edit: ['M4 20h4l10.5 -10.5a2.1 2.1 0 0 0 -3 -3l-10.5 10.5v3z', 'M13.5 6.5l3 3'],
  package: ['M12 3l8 4.5v9l-8 4.5l-8 -4.5v-9z', 'M12 12l8 -4.5', 'M12 12v9', 'M12 12l-8 -4.5'],
  prev: ['M15 6l-6 6l6 6'],
  next: ['M9 6l6 6l-6 6'],
  // feature icons
  noGc: [
    'M4 7h16',
    'M10 11v6',
    'M14 11v6',
    'M5 7l1 12a2 2 0 0 0 2 2h8a2 2 0 0 0 2 -2l1 -12',
    'M9 7V4a1 1 0 0 1 1 -1h4a1 1 0 0 1 1 1v3'
  ],
  shield: ['M12 3l8 4v5c0 4.4 -3 7.4 -8 9c-5 -1.6 -8 -4.6 -8 -9v-5z', 'M9 12l2 2l4 -4'],
  alert: [
    'M12 9v4',
    'M12 17h.01',
    'M10.3 4.3l-8 14a2 2 0 0 0 1.7 3h16a2 2 0 0 0 1.7 -3l-8 -14a2 2 0 0 0 -3.4 0z'
  ],
  cpu: [
    'M9 3v2',
    'M15 3v2',
    'M9 19v2',
    'M15 19v2',
    'M3 9h2',
    'M3 15h2',
    'M19 9h2',
    'M19 15h2',
    'M6 6h12v12h-12z',
    'M10 10h4v4h-4z'
  ],
  timer: ['M12 8v4l3 2', 'M3.05 11a9 9 0 1 1 .5 4', 'M3 4v5h5'],
  stack: [
    'M4 6a8 3 0 1 0 16 0a8 3 0 1 0 -16 0',
    'M4 6v6a8 3 0 0 0 16 0v-6',
    'M4 12v6a8 3 0 0 0 16 0v-6'
  ]
};

/** A valid icon name (key of the `icons` map). */
export type IconName = keyof typeof icons;
