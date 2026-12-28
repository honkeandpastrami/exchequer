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

it("a button's background is no page's or card's, light or dark", () => {
	const css = readFileSync(join(src, 'lib/theme/tokens.css'), 'utf8');
	const values = (name: string) =>
		[...css.matchAll(new RegExp(`--color-${name}: (#\\w+);`, 'g'))].map((m) => m[1]);
	const content = ['bg', 'surface', 'surface-alt'].flatMap(values);
	const buttons = ['button-bg', 'button-active', 'danger-bg', 'danger-active'].flatMap(values);
	expect(buttons).toHaveLength(12);
	expect(buttons.filter((c) => content.includes(c))).toEqual([]);
});
