// Only Button.svelte styles buttons. ESLint rejects drawing another one; this
// rejects reaching into it from another component's styles.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { expect, it } from 'vitest';

const src = join(import.meta.dirname, '../..');

it('no other component restyles a button', () => {
	const found = readdirSync(src, { recursive: true, encoding: 'utf8' })
		.filter((f) => f.endsWith('.svelte') && !f.endsWith('components/Button.svelte'))
		.flatMap((f) =>
			[
				...readFileSync(join(src, f), 'utf8').matchAll(
					/:global\([^)]*(?:\.button|\bbutton)(?![\w-])[^)]*\)/g
				)
			].map((m) => `${f}: ${m[0]}`)
		);
	expect(found).toEqual([]);
});

const css = readFileSync(join(src, 'lib/theme/tokens.css'), 'utf8');
/** A color's values: light, then dark twice (by system, by choice). */
const values = (name: string) =>
	[...css.matchAll(new RegExp(`--color-${name}: (#\\w+);`, 'g'))].map((m) => m[1]);

it("a button's background is no page's or card's, light or dark", () => {
	const content = ['bg', 'surface', 'surface-alt'].flatMap(values);
	const buttons = ['button-bg', 'button-active', 'danger-bg', 'danger-active'].flatMap(values);
	expect(buttons).toHaveLength(12);
	expect(buttons.filter((c) => content.includes(c))).toEqual([]);
});

/** WCAG's contrast ratio. */
function contrast(a: string, b: string) {
	const [dark, light] = [a, b]
		.map((hex) => {
			const [r, g, b] = [1, 3, 5].map((i) => {
				const v = parseInt(hex.slice(i, i + 2), 16) / 255;
				return v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4;
			});
			return 0.2126 * r + 0.7152 * g + 0.0722 * b;
		})
		.sort((x, y) => x - y);
	return (light + 0.05) / (dark + 0.05);
}

it.each(['button', 'danger'])("a %s's text has a contrast of 7 or more, light or dark", (kind) => {
	const text = values(`${kind}-text`);
	expect(text).toHaveLength(3);
	for (const background of [values(`${kind}-bg`), values(`${kind}-active`)])
		text.forEach((t, i) => expect(contrast(t, background[i])).toBeGreaterThanOrEqual(7));
});
