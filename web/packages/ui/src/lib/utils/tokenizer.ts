/**
 * Lightweight multi-language syntax tokenizer.
 * Emits HTML with .t-kw / .t-ty / .t-fn / .t-str / .t-num / .t-com / .t-p
 * spans, coloured by the design-system tokens in app.css.
 *
 * `highlight(src, lang)` covers Axle plus the C / C++ / Rust / Go / Java
 * comparison snippets (general mode: line + block comments and
 * double/back/single-quoted strings) and a shell mode (sh / bash) with
 * hash comments and $vars.
 */

const KEYWORDS = new Set([
  'class',
  'fn',
  'let',
  'return',
  'new',
  'this',
  'constructor',
  'for',
  'of',
  'in',
  'if',
  'else',
  'while',
  'do',
  'defer',
  'throw',
  'throws',
  'try',
  'catch',
  'use',
  'spawn',
  'await',
  'true',
  'false',
  'extern',
  'import',
  'pub',
  'mut',
  'match',
  'as',
  'null',
  'break',
  'continue',
  'native',
  'static',
  'unsafe',
  'shared',
  'synchronized',
  'const',
  'struct',
  'enum',
  'func',
  'package',
  'var',
  'nil',
  'public',
  'private',
  'protected',
  'final',
  'finally',
  'interface',
  'implements',
  'readonly',
  'async',
  'int',
  'long',
  'short',
  'double',
  'float',
  'unsigned',
  'signed',
  // Rust
  'impl',
  'trait',
  'where',
  'dyn',
  'move',
  'ref',
  'mod',
  'crate',
  'Self',
  // shell control words
  'then',
  'fi',
  'elif',
  'done',
  'esac',
  'case',
  'function',
  'export',
  'local'
]);

const PRIMITIVES = new Set([
  'i8',
  'i16',
  'i32',
  'i64',
  'u8',
  'u16',
  'u32',
  'u64',
  'f32',
  'f64',
  'bool',
  'string',
  'void',
  'char',
  'isize',
  'usize',
  'boolean',
  'str'
]);

const GENERAL_RE =
  /(\/\*[\s\S]*?\*\/|\/\/[^\n]*)|("(?:\\.|[^"\\])*"|`(?:\\.|[^`\\])*`|'(?:\\.|[^'\\])*')|(\b\d[\d_]*(?:\.\d+)?)|([A-Za-z_]\w*)|(\s+)|([\s\S])/g;
const SHELL_RE =
  /(#[^\n]*)|("(?:\\.|[^"\\])*"|'(?:\\.|[^'\\])*')|(\$\w+|\$\{[^}]*\})|(\b\d[\d_]*(?:\.\d+)?)|([A-Za-z_]\w*)|(\s+)|([\s\S])/g;

function esc(s: string): string {
  return String(s).replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;');
}

const isShell = (lang?: string): boolean =>
  ['sh', 'bash', 'shell', 'console', 'zsh'].includes((lang || '').toLowerCase());

type Token = [type: string, value: string];

/** Returns an HTML string. Use with {@html ...} inside a <code> element. */
export function highlight(src: string, lang?: string): string {
  const sh = isShell(lang);
  const re = sh ? SHELL_RE : GENERAL_RE;
  re.lastIndex = 0;
  const tokens: Token[] = [];
  let m: RegExpExecArray | null;
  while ((m = re.exec(src))) {
    if (m[1] != null) tokens.push(['com', m[1]]);
    else if (m[2] != null) tokens.push(['str', m[2]]);
    else if (sh && m[3] != null) tokens.push(['var', m[3]]);
    else if (m[sh ? 4 : 3] != null) tokens.push(['num', m[sh ? 4 : 3]]);
    else if (m[sh ? 5 : 4] != null) tokens.push(['id', m[sh ? 5 : 4]]);
    else if (m[sh ? 6 : 5] != null) tokens.push(['ws', m[sh ? 6 : 5]]);
    else tokens.push(['p', m[sh ? 7 : 6]]);
  }

  let out = '';
  for (let i = 0; i < tokens.length; i++) {
    const [type, value] = tokens[i];
    if (type === 'ws') {
      out += esc(value);
      continue;
    }
    if (type === 'id') {
      let cls = 't-id';
      if (KEYWORDS.has(value)) cls = 't-kw';
      else if (PRIMITIVES.has(value)) cls = 't-ty';
      else if (/^[A-Z]/.test(value)) cls = 't-ty';
      else {
        let j = i + 1;
        while (j < tokens.length && tokens[j][0] === 'ws') j++;
        if (j < tokens.length && tokens[j][1].charAt(0) === '(') cls = 't-fn';
      }
      out += cls === 't-id' ? esc(value) : `<span class="${cls}">${esc(value)}</span>`;
    } else {
      const cls =
        type === 'com'
          ? 't-com'
          : type === 'str'
            ? 't-str'
            : type === 'num'
              ? 't-num'
              : type === 'var'
                ? 't-fn'
                : 't-p';
      out += `<span class="${cls}">${esc(value)}</span>`;
    }
  }
  return out;
}
