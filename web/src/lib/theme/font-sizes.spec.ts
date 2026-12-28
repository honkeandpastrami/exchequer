/* eslint-disable no-restricted-globals -- lengths in pixels, not amounts */
// Only the theme sets font sizes: a component's text is content, a title
// (a heading, `.title-2`, `.title-3`) or `.small`.
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { describe, expect, it } from 'vitest';

const src = join(import.meta.dirname, '../..');
const theme = 'lib/theme/';
const files = readdirSync(src, { recursive: true, encoding: 'utf8' })
	.filter((f) => /\.(svelte|css|ts|html)$/.test(f) && !/\.spec\.ts$|schema\.d\.ts$/.test(f))
	.map((f) => ({ name: relative('.', f), text: readFileSync(join(src, f), 'utf8') }));
const outside = files.filter((f) => !f.name.startsWith(theme));
const read = (name: string) => files.find((f) => f.name === theme + name)!.text;

/** `file: match` for each match. */
const found = (pattern: RegExp, among = outside) =>
	among.flatMap((f) => [...f.text.matchAll(pattern)].map((m) => `${f.name}: ${m[0].trim()}`));

describe('font sizes', () => {
	it('are set only by the theme', () => {
		expect(found(/font-size|fontSize\s*[:=]|--text-(?:title|content|small)[\w-]*/g)).toEqual([]);
		// The shorthand sets the size too.
		expect(found(/(?:^|[\s;{"'`:])font\s*[:=][^;\n]*/g)).toEqual([]);
	});

	it('come from the tokens', () => {
		const sizes = [...read('base.css').matchAll(/font-size:\s*([^;]+);/g)].map((m) => m[1]);
		expect(sizes.length).toBeGreaterThan(0);
		expect(sizes.filter((s) => !/^(inherit|var\(--text-[\w-]+\))$/.test(s))).toEqual([]);
	});

	it('are 16px and up for titles, 14px and down for the rest', () => {
		const tokens = [...read('tokens.css').matchAll(/--text-([\w-]+):\s*([\d.]+)rem;/g)];
		const px = tokens.map((m) => ({ name: m[1], size: parseFloat(m[2]) * 16 }));
		const title = (t: { name: string }) => t.name.startsWith('title-');
		expect(px.map((t) => t.name)).toEqual(['title-1', 'title-2', 'title-3', 'content', 'small']);
		expect(px.filter(title).filter((t) => t.size < 16)).toEqual([]);
		expect(px.filter((t) => !title(t) && t.size > 14)).toEqual([]);
	});
});

it('every style variable used exists', () => {
	const all = files.map((f) => f.text).join('\n');
	const defined = new Set([...all.matchAll(/(--[\w-]+)\s*[:=]/g)].map((m) => m[1]));
	// `var(--chart-${n})` is built where it's used.
	const used = files.flatMap((f) =>
		[...f.text.matchAll(/var\((--[\w-]+)(?!\$|[\w-])/g)].map((m) => ({ in: f.name, name: m[1] }))
	);
	expect(used.filter((u) => !u.name.endsWith('-') && !defined.has(u.name))).toEqual([]);
});
