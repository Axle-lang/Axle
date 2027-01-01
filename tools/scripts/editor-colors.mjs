#!/usr/bin/env node
// Writes the colours of both editors from editors/palette.json.
//
//   node tools/scripts/editor-colors.mjs           write the four files
//   node tools/scripts/editor-colors.mjs --check   fail when one of them differs
//
// The palette is the only place a colour is chosen: two hand-kept copies give one
// thing two colours. A colour that is hard to read on a background it is meant for
// is refused, whatever the mode.

import { readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const PALETTE = "editors/palette.json";
const MODES = [
    { mode: "dark", label: "Axle Dark", scheme: "AxleDark" },
    { mode: "light", label: "Axle Light", scheme: "AxleLight" },
];

/** The least contrast of a role that names none of its own. */
const READABLE = 4.5;
/** The italic bit of a font in a JetBrains scheme. */
const ITALIC_FONT = 2;

/** The share of a channel in what the eye sees as light (WCAG 2). */
const CHANNEL_WEIGHTS = [0.2126, 0.7152, 0.0722];

function luminance(color) {
    return CHANNEL_WEIGHTS.reduce((sum, weight, channel) => {
        const from = 1 + channel * 2;
        const value = parseInt(color.slice(from, from + 2), 16) / 255;
        const linear = value <= 0.03928 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
        return sum + weight * linear;
    }, 0);
}

function contrast(one, other) {
    const [light, dark] = [luminance(one), luminance(other)].sort((a, b) => b - a);
    return (light + 0.05) / (dark + 0.05);
}

/** One message per colour that cannot be read, or name claimed by two roles. */
function faultsOf(palette) {
    const unreadable = MODES.flatMap(({ mode }) =>
        palette.roles.flatMap((role) =>
            palette.backgrounds[mode]
                .filter((background) => contrast(role[mode], background) < (role.contrast ?? READABLE))
                .map((background) => `${role.name}: ${role[mode]} is too close to ${background}`),
        ),
    );
    const twice = ["semantic", "scopes"].flatMap((list) => {
        const claimed = palette.roles.flatMap((role) => role[list]);
        return claimed.filter((name, at) => claimed.indexOf(name) !== at);
    });
    return [...unreadable, ...twice.map((name) => `${name} belongs to two roles`)];
}

function themeOf(palette, { mode, label }) {
    const styled = (role) => ({
        foreground: role[mode],
        fontStyle: role.italic ? "italic" : "",
    });
    const semantic = palette.roles.flatMap((role) => role.semantic.map((name) => [name, styled(role)]));
    const theme = {
        $schema: "vscode://schemas/color-theme",
        name: label,
        type: mode,
        semanticHighlighting: true,
        semanticTokenColors: Object.fromEntries(semantic),
        tokenColors: palette.roles.map((role) => ({
            name: role.covers,
            scope: role.scopes,
            settings: styled(role),
        })),
    };
    return `${JSON.stringify(theme, null, 4)}\n`;
}

function schemeOf(palette, { mode }) {
    const options = palette.roles.map((role) => {
        const font = role.italic ? `\n      <option name="FONT_TYPE" value="${ITALIC_FONT}"/>` : "";
        return `  <option name="AXLE_${role.name.toUpperCase()}">
    <value>
      <option name="FOREGROUND" value="${role[mode].slice(1)}"/>${font}
    </value>
  </option>
`;
    });
    return `<?xml version="1.0" encoding="UTF-8"?>
<!-- Written by tools/scripts/editor-colors.mjs from ${PALETTE}. -->
<list>
${options.join("")}</list>
`;
}

function filesOf(palette) {
    return MODES.flatMap((variant) => [
        [`editors/vscode/themes/axle-${variant.mode}-color-theme.json`, themeOf(palette, variant)],
        [
            `editors/jetbrains/src/main/resources/colorSchemes/${variant.scheme}.xml`,
            schemeOf(palette, variant),
        ],
    ]);
}

/** The text of a file with one form of line ending, whatever the checkout gave it. */
function read(path) {
    return readFileSync(join(ROOT, path), "utf8").replaceAll("\r\n", "\n");
}

const palette = JSON.parse(read(PALETTE));
const faults = faultsOf(palette);
const files = filesOf(palette);
if (process.argv.includes("--check")) {
    const stale = files.filter(([path, text]) => read(path) !== text);
    faults.push(...stale.map(([path]) => `${path} does not hold the colours of ${PALETTE}`));
} else if (faults.length === 0) {
    files.forEach(([path, text]) => writeFileSync(join(ROOT, path), text));
}
faults.forEach((fault) => console.error(`editor-colors: ${fault}`));
process.exitCode = faults.length === 0 ? 0 : 1;
