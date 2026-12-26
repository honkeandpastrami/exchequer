// Upgrades on the History page (design §14.3): each release's migrations
// as one row, with how much each changed; and every row they changed, one
// row each, in the words of the forms.

import type { Schemas } from '../api/client';
import type { Tone } from '../components/Mark.svelte';
import { dayName, localDate } from '../dates';
import { adjustments } from '../labels';
import type { Reference } from '../reference';
import { noun, timeOf, type Value } from './history';

type Upgrade = Schemas['Upgrade'];
type UpgradeRow = Schemas['UpgradeRow'];
type Action = Schemas['RowAction'];

const irregular: Record<string, string> = {
	import_batch: 'import batches',
	category: 'categories',
	party: 'parties',
	commodity: 'commodities',
	counterparty: 'counterparties'
};
/** `2 balance checks`. */
function some(count: number, table: string): string {
	const one = noun(table).toLowerCase();
	return `${count} ${count === 1 ? one : (irregular[table] ?? `${one}s`)}`;
}

const done: Record<Action, string> = {
	add: 'added',
	change: 'changed',
	delete: 'deleted',
	drop: 'dropped'
};

const sentence = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** What a migration did: "3 balance checks added, 2 splits changed". */
export function summary(m: Schemas['Migration']): string {
	if (!m.rows) return 'Not recorded';
	if (!m.rows.length) return 'No data changed';
	return m.rows.map((r) => `${some(r.count, r.table)} ${done[r.action]}`).join(', ');
}

export type UpgradeView = {
	date: string;
	title: string;
	tone: Tone;
	words: string;
	/** When, and how often it failed. */
	when: string;
	values: Value[];
};

/** An upgrade as a row. */
export function upgradeRow(u: Upgrade): UpgradeView {
	const values: Value[] = u.failed
		? [
				{ name: 'Data', value: 'Left as it was' },
				...(u.error ? [{ name: 'Why', value: u.error }] : [])
			]
		: u.migrations.map((m) => ({ name: sentence(m.description), value: summary(m) }));
	if (u.backup) values.push({ name: 'Backup', value: u.backup });
	return {
		date: localDate(u.at),
		title: `Upgrade to ${u.release}`,
		tone: u.failed ? 'error' : 'ok',
		words: u.failed ? 'Failed' : 'Done',
		when: timeOf(u.at) + (u.attempts > 1 ? `, tried ${u.attempts} times` : ''),
		values
	};
}

/** The upgrades to show among the operations loaded so far, which go back to
 * `oldest`; all of them once there are no more (`null`). */
export const upgradesSince = (all: Upgrade[], oldest: string | null) =>
	all.filter((u) => oldest === null || Date.parse(u.at) >= Date.parse(oldest));

/** Values that say nothing to a person. */
const hidden = new Set(['id', 'version', 'created_at', 'updated_at', 'position', 'transaction_id']);

/** A column's name in words: `from_counterparty_id` → "From counterparty". */
const column = (c: string) => sentence(c.replace(/_id$/, '').replaceAll('_', ' '));

function show(v: unknown, ref: Reference): string {
	if (v === null || v === undefined || v === '') return 'none';
	if (typeof v === 'object') return JSON.stringify(v);
	const s = String(v);
	if (s in adjustments) return adjustments[s as keyof typeof adjustments];
	if (/^\d{4}-\d\d-\d\d$/.test(s)) return dayName(s);
	if (/^\d{4}-\d\d-\d\dT/.test(s)) return `${dayName(localDate(s))}, ${timeOf(s)}`;
	const account = ref.accounts.get(s);
	if (account) return `${ref.parties.get(account.owner_id)?.name ?? '?'} · ${account.name}`;
	return (
		ref.commodities.get(s)?.code ??
		[ref.parties, ref.counterparties, ref.categories, ref.tags]
			.map((m) => m.get(s)?.name)
			.find((n) => n !== undefined) ??
		s
	);
}

export type RowView = {
	date: string;
	title: string;
	noun: string;
	tone: Tone;
	words: string;
	values: Value[];
	transaction?: string;
};

const tones: Record<Action, Tone> = { add: 'ok', change: 'open', delete: 'error', drop: 'error' };

/** A row a migration changed: what it belongs to, and its values. Dated like
 * its transaction, else like the upgrade. */
export function changedRow(r: UpgradeRow, upgraded: string, ref: Reference): RowView {
	const before = (r.before ?? {}) as Record<string, unknown>;
	const after = (r.after ?? {}) as Record<string, unknown>;
	const key = (r.key ?? {}) as Record<string, unknown>;
	const id = String(key.id ?? '');
	const own = after.name ?? before.name;
	const known = show(id, ref);
	const values: Value[] =
		r.action === 'change'
			? Object.keys(after)
					.sort()
					.map((c) => ({
						name: column(c),
						from: show(before[c], ref),
						value: show(after[c], ref)
					}))
			: Object.entries(r.action === 'add' ? after : before)
					.filter(([c, v]) => !hidden.has(c) && v !== null)
					.map(([c, v]) => ({ name: column(c), value: show(v, ref) }));
	return {
		date: r.transaction?.date ?? localDate(upgraded),
		title:
			r.transaction?.description ??
			(typeof own === 'string' ? own : id && known !== id ? known : ''),
		noun: sentence(noun(r.table)),
		tone: tones[r.action],
		words: sentence(done[r.action]),
		values,
		transaction: r.transaction?.id
	};
}
