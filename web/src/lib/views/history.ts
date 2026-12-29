// The History page: each recent operation that deleted something, edited a
// transaction or an opening balance, or committed an import, as one row like a
// transaction's: what it was about, its amount, a status saying what
// happened, and only the values that tell it apart.

import type { Schemas } from '../api/client';
import type { Tone } from '../components/Mark.svelte';
import { dayName, localDate, monthName } from '../dates';
import { adjustments } from '../labels';
import { formatAmount, negate, sum } from '../money';
import type { Reference } from '../reference';
import { batchName } from './batches';
import { legName, type Quantity } from './transactions';

type Operation = Schemas['Operation'];
type Change = Schemas['Change'];
type Who = Schemas['Who'];
/** An entity as the API showed it. */
export type Snapshot = Record<string, unknown>;
type Split = Schemas['Split'];

/** One value of a row: `from` → `to` for what an edit changed; or who. */
export type Value = { name: string; value: string; from?: string; who?: Who };

/** Someone did something, at a time: "9:05 AM". */
export type Act = { who: Who; time: string };

export type Row = {
	/** The day it happened. */
	date: string;
	/** What it was about: a transaction's description, a category's name. */
	title: string;
	/** What kind of thing that is, when not a transaction. */
	noun?: string;
	amount: Quantity[];
	tone: Tone;
	/** The status: "Deleted". */
	words: string;
	done: Act;
	undone?: Act;
	values: Value[];
	/** The transaction it's about, if just one. */
	transaction?: string;
	/** The import batch it made. */
	batch?: string;
};

const nouns: Record<string, string> = {
	account: 'Account',
	category: 'Category',
	counterparty: 'Counterparty',
	tag: 'Tag',
	party: 'Party',
	commodity: 'Commodity',
	price: 'Price',
	balance_check: 'Balance check',
	import_batch: 'Import batch',
	settlement: 'Settlement',
	recurring: 'Recurring'
};
export const noun = (entity: string) => nouns[entity] ?? entity.replaceAll('_', ' ');

const str = (v: unknown) => (typeof v === 'string' ? v : '');
const snap = (v: Change['before']) => (v ?? {}) as Snapshot;
const adjustmentOf = (t: Snapshot) => t.adjustment as Schemas['Adjustment'] | undefined;
const splitsOf = (t: Snapshot) => (Array.isArray(t.splits) ? (t.splits as Split[]) : []);

/** `9:05 AM`, local time. */
export function timeOf(at: string): string {
	return new Date(at).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit' });
}

/** Who, as plain text: "Claude Code for Sam". */
export const whoText = (w: Who) => [w.via, w.by ?? 'the server'].filter(Boolean).join(' for ');

/** Who did it and when, and who undid it, as plain text. */
export const actsText = (r: Pick<Row, 'done' | 'undone'>) =>
	`by ${whoText(r.done.who)}, ${r.done.time}` +
	(r.undone ? `; undone by ${whoText(r.undone.who)}, ${r.undone.time}` : '');

/** What transactions moved, per commodity: spent negative, received positive. */
export function amountOf(txs: Snapshot[], ref: Reference): Quantity[] {
	const by = new Map<string, string[]>();
	const add = (id: string, q: string) => by.set(id, [...(by.get(id) ?? []), q]);
	for (const t of txs) {
		for (const s of splitsOf(t))
			add(s.from.commodity_id, s.kind === 'expense' ? negate(s.from.quantity) : s.from.quantity);
		const a = adjustmentOf(t);
		if (a) add(a.commodity_id, a.amount);
	}
	return [...by].map(([id, qs]) => ({ commodity: ref.commodities.get(id), quantity: sum(qs) }));
}

/** What to call an entity that isn't a transaction. */
export function entityLabel(entity: string, s: Snapshot, ref: Reference): string {
	const code = (id: unknown) => ref.commodities.get(str(id))?.code ?? '?';
	switch (entity) {
		case 'account':
			return `${ref.parties.get(str(s.owner_id))?.name ?? '?'} · ${str(s.name)}`;
		case 'commodity':
			return str(s.code);
		case 'price':
			return `1 ${code(s.base_id)} = ${str(s.rate)} ${code(s.quote_id)}`;
		case 'balance_check': {
			const a = ref.accounts.get(str(s.account_id));
			const owner = a ? ref.parties.get(a.owner_id)?.name : undefined;
			return a ? `${owner ?? '?'} · ${a.name}` : 'Unknown account';
		}
		case 'settlement':
			return monthName(str(s.month));
		case 'import_batch':
			return batchName(s as unknown as Schemas['ImportBatch']);
		default:
			return str(s.name);
	}
}

/** A transaction's values as its row shows them: From, To, Category. */
export function facts(t: Snapshot, ref: Reference): Value[] {
	const a = adjustmentOf(t);
	if (a) return [{ name: adjustments[a.type], value: legName(a, ref) }];
	const splits = splitsOf(t);
	if (splits.length !== 1) return [{ name: 'Splits', value: String(splits.length) }];
	const s = splits[0];
	const out: Value[] = [
		{ name: 'From', value: legName(s.from, ref) },
		{ name: 'To', value: legName(s.to, ref) }
	];
	if (s.category_id)
		out.push({ name: 'Category', value: ref.categories.get(s.category_id)?.name ?? '?' });
	if (s.recurring_id)
		out.push({ name: 'Recurring', value: ref.recurring.get(s.recurring_id)?.name ?? '?' });
	return out;
}

/** Only what an edit changed, as `from` → `value`, in the words of the form. */
export function differences(before: Snapshot, after: Snapshot, ref: Reference): Value[] {
	const out: Value[] = [];
	const add = (name: string, a: string, b: string) => {
		if (a !== b) out.push({ name, from: a || 'none', value: b || 'none' });
	};
	add('Date', dayName(str(before.date)), dayName(str(after.date)));
	add('Description', str(before.description), str(after.description));
	add('Notes', str(before.notes), str(after.notes));
	const tags = (v: Snapshot) => ((v.tags as string[] | undefined) ?? []).join(', ');
	add('Tags', tags(before), tags(after));
	const [x, y] = [splitsOf(before), splitsOf(after)];
	if (x.length === 1 && y.length === 1) {
		const [a, b] = [x[0], y[0]];
		const amount = (s: Split) =>
			`${formatAmount(s.from.quantity)} ${ref.commodities.get(s.from.commodity_id)?.code ?? '?'}`;
		const cat = (s: Split) =>
			s.category_id ? (ref.categories.get(s.category_id)?.name ?? '?') : '';
		const purpose = (s: Split) =>
			s.purpose_id ? (ref.parties.get(s.purpose_id)?.name ?? '?') : '';
		add('Amount', amount(a), amount(b));
		add('From', legName(a.from, ref), legName(b.from, ref));
		add('To', legName(a.to, ref), legName(b.to, ref));
		add('Category', cat(a), cat(b));
		add('For', purpose(a), purpose(b));
		const pays = (s: Split) =>
			s.recurring_id ? (ref.recurring.get(s.recurring_id)?.name ?? '?') : '';
		add('Recurring', pays(a), pays(b));
	} else if (
		JSON.stringify(x.map((s) => ({ ...s, kind: undefined }))) !==
		JSON.stringify(y.map((s) => ({ ...s, kind: undefined })))
	) {
		add('Splits', `${x.length}`, `${y.length}${x.length === y.length ? ', changed' : ''}`);
	}
	return out;
}

/** An account's opening balances that changed, by commodity. */
function openingChanges(before: Snapshot, after: Snapshot, ref: Reference): Value[] {
	const by = (s: Snapshot) =>
		new Map(
			((s.opening_balances as Schemas['OpeningBalance'][] | undefined) ?? []).map((o) => [
				o.commodity_id,
				`${formatAmount(o.amount)} ${ref.commodities.get(o.commodity_id)?.code ?? '?'} on ${dayName(o.date)}`
			])
		);
	const [a, b] = [by(before), by(after)];
	return [...new Set([...a.keys(), ...b.keys()])]
		.filter((id) => a.get(id) !== b.get(id))
		.map((id) => ({
			name: 'Opening balance',
			from: a.get(id) ?? 'none',
			value: b.get(id) ?? 'none'
		}));
}

/** `Mar 2, 2026 – Mar 30, 2026`, or one day. */
const span = (a: string, b: string) => (a === b ? dayName(a) : `${dayName(a)} – ${dayName(b)}`);

const setTitle = (s: Snapshot) => str(s.title) || str(s.file_name) || 'A file';

/** A committed set's changes named, besides its file's. */
const LISTED = 10;

const transactions = (n: number) => `${n} ${n === 1 ? 'transaction' : 'transactions'}`;

const verbs = { create: 'Added', update: 'Edited', delete: 'Deleted' };

/** A change in one line: "Added", "Tag food". */
function said(x: Change, ref: Reference): Value {
	const s = snap(x.after ?? x.before);
	const what = x.entity === 'transaction' ? str(s.description) : entityLabel(x.entity, s, ref);
	return {
		name: verbs[x.action],
		value: `${x.entity === 'transaction' ? 'Transaction' : noun(x.entity)} ${what}`
	};
}

/** An operation as a row. */
export function rowOf(op: Operation, ref: Reference): Row {
	const c = op.changes;
	const act = (o: Who & { at: string }): Act => ({
		who: { by: o.by, via: o.via },
		time: timeOf(o.at)
	});
	const acts = { done: act(op), undone: op.undone ? act(op.undone) : undefined };
	const date = localDate(op.at);
	const tone = (t: Tone): Tone => (op.undone ? 'off' : t);
	const undid = c.find((x) => x.entity === 'staged_import' && snap(x.after).undone);
	if (undid)
		return {
			date,
			title: setTitle(snap(undid.after)),
			noun: 'Staging',
			amount: [],
			tone: tone('ok'),
			words: 'Undone',
			...acts,
			values: []
		};
	const set = op.uploaded && c.find((x) => x.entity === 'staged_import');
	if (set) {
		const [before, after] = [snap(set.before), snap(set.after)];
		const others = c.filter((x) => x !== set && x.entity !== 'import_batch');
		const batch = str(after.import_batch_id) || undefined;
		return {
			date,
			title: setTitle(before),
			noun: 'Staging',
			amount: [],
			tone: tone('ok'),
			words: 'Committed',
			...acts,
			values: [
				{
					name: before.file_name ? 'Uploaded by' : 'Started by',
					value: whoText(op.uploaded!),
					who: op.uploaded!
				},
				...(batch ? [{ name: 'Transactions', value: `${after.added ?? 0}` }] : []),
				...others.slice(0, LISTED).map((x) => said(x, ref)),
				...(others.length > LISTED
					? [{ name: 'And', value: `${others.length - LISTED} more changes` }]
					: [])
			],
			batch
		};
	}
	const deletes = c.filter((x) => x.action === 'delete');
	const batch = deletes.find((x) => x.entity === 'import_batch');
	const txDeletes = deletes.filter((x) => x.entity === 'transaction');

	if (batch) {
		const all = txDeletes.map((x) => snap(x.before));
		const n = all.length;
		const dates = all.map((t) => str(t.date)).sort();
		return {
			date,
			title: entityLabel('import_batch', snap(batch.before), ref),
			noun: noun('import_batch'),
			amount: amountOf(all, ref),
			tone: tone('error'),
			words: 'Removed',
			...acts,
			values: [
				{ name: 'Transactions', value: String(n) },
				...(n ? [{ name: 'Dated', value: span(dates[0], dates[n - 1]) }] : [])
			]
		};
	}
	const check = deletes.find((x) => x.entity === 'balance_check');
	if (check && c.every((x) => x === check || txDeletes.includes(x))) {
		const s = snap(check.before);
		const code = ref.commodities.get(str(s.commodity_id))?.code ?? '?';
		return {
			date,
			title: entityLabel('balance_check', s, ref),
			noun: noun('balance_check'),
			amount: amountOf(
				txDeletes.map((x) => snap(x.before)),
				ref
			),
			tone: tone('error'),
			words: `Deleted`,
			...acts,
			values: [
				{ name: 'Dated', value: dayName(str(s.date)) },
				{ name: 'Bank', value: `${formatAmount(str(s.amount))} ${code}` },
				...(txDeletes.length ? [{ name: 'With', value: 'its reconciliation' }] : [])
			]
		};
	}
	// A recurring one, with the transactions matched to it or no longer.
	const item = c.find((x) => x.entity === 'recurring' && x.action !== 'update');
	const others = c.filter((x) => x !== item);
	if (item && others.every((x) => x.entity === 'transaction' && x.action === 'update')) {
		const created = item.action === 'create';
		return {
			date,
			title: entityLabel('recurring', snap(item.after ?? item.before), ref),
			noun: noun('recurring'),
			amount: [],
			tone: tone(created ? 'ok' : 'error'),
			words: created ? (op.undoes ? 'Restored' : 'Added') : 'Deleted',
			...acts,
			values: others.length
				? [{ name: created ? 'Matched' : 'No longer matched', value: transactions(others.length) }]
				: []
		};
	}
	const edits = c.filter((x) => x.action === 'update' && x.entity === 'transaction');
	if (edits.length === 1 && c.length === 1) {
		const x = edits[0];
		const after = snap(x.after);
		return {
			date,
			title: str(after.description),
			amount: amountOf([after], ref),
			tone: tone(op.undoes ? 'ok' : 'open'),
			words: `${op.undoes ? 'Edit undone' : 'Edited'}`,
			...acts,
			values: differences(snap(x.before), after, ref),
			transaction: x.entity_id
		};
	}
	if (txDeletes.length === 1 && c.length === 1) {
		const t = snap(txDeletes[0].before);
		return {
			date,
			title: str(t.description),
			amount: amountOf([t], ref),
			tone: tone('error'),
			words: `Deleted`,
			...acts,
			values: [{ name: 'Dated', value: dayName(str(t.date)) }, ...facts(t, ref)],
			transaction: txDeletes[0].entity_id
		};
	}
	if (deletes.length === 1 && c.length === 1) {
		const x = deletes[0];
		return {
			date,
			title: entityLabel(x.entity, snap(x.before), ref),
			noun: noun(x.entity),
			amount: [],
			tone: tone('error'),
			words: `Deleted`,
			...acts,
			values: []
		};
	}
	const account = c.find((x) => x.action === 'update' && x.entity === 'account');
	if (account && c.length === 1) {
		const values = openingChanges(snap(account.before), snap(account.after), ref);
		if (values.length)
			return {
				date,
				title: entityLabel('account', snap(account.after), ref),
				noun: noun('account'),
				amount: [],
				tone: tone(op.undoes ? 'ok' : 'open'),
				words: op.undoes ? 'Edit undone' : 'Edited',
				...acts,
				values
			};
		return {
			date,
			title: entityLabel('account', snap(account.after), ref),
			noun: noun('account'),
			amount: [],
			tone: tone('error'),
			words: `Number removed`,
			...acts,
			values: []
		};
	}
	// Several things at once, such as a reconciliation's adjustments.
	return {
		date,
		title: `${c.length} changes`,
		amount: [],
		tone: tone(deletes.length ? 'error' : 'open'),
		words: `Made`,
		...acts,
		values: c.map((x) => said(x, ref))
	};
}
