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
