// The History page (design §3.1): each recent operation that deleted
// something or edited a transaction, in words, so the one to undo can be
// told apart.

import type { Schemas } from '../api/client';
import { dayName, localDate } from '../dates';
import { formatAmount } from '../money';
import { accountLabel } from '../names';
import type { Reference } from '../reference';
import { legName } from './transactions';

type Operation = Schemas['Operation'];
type Change = Schemas['Change'];
/** An entity as the API showed it. */
type Snapshot = Record<string, unknown>;
type Split = Schemas['Split'];

const nouns: Record<string, string> = {
	transaction: 'transaction',
	account: 'account',
	category: 'category',
	counterparty: 'counterparty',
	tag: 'tag',
	party: 'party',
	commodity: 'commodity',
	price: 'price',
	balance_check: 'balance check',
	import_batch: 'import batch'
};
const noun = (entity: string) => nouns[entity] ?? entity.replaceAll('_', ' ');
const plural = (word: string, n: number) =>
	n === 1 ? word : word.endsWith('y') ? `${word.slice(0, -1)}ies` : `${word}s`;

const str = (v: unknown) => (typeof v === 'string' ? v : '');

/** `Aug 14, 2026, 9:05 AM`: when an operation was made, in local time. */
export function operationTime(at: string): string {
	const time = new Date(at).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit' });
	return `${dayName(localDate(at))}, ${time}`;
}

/** `80.00 USD, Alex · Card → Grocer`: one split on one line. */
export function splitLine(s: Split, ref: Reference): string {
	const amount = (l: Schemas['Leg']) =>
		`${formatAmount(l.quantity)} ${ref.commodities.get(l.commodity_id)?.code ?? '?'}`;
	const converted = s.from.commodity_id !== s.to.commodity_id;
	const what = converted ? `${amount(s.from)} → ${amount(s.to)}` : amount(s.from);
	return `${what}, ${legName(s.from, ref)} → ${legName(s.to, ref)}`;
}

const splitsOf = (t: Snapshot) => (Array.isArray(t.splits) ? (t.splits as Split[]) : []);

/** What to call one entity, from how the API showed it. */
export function entityLabel(entity: string, s: Snapshot, ref: Reference): string {
	switch (entity) {
		case 'transaction':
			return `${dayName(str(s.date))} “${str(s.description)}”`;
		case 'account': {
			const owner = ref.parties.get(str(s.owner_id))?.name ?? '?';
			return `${owner} · ${str(s.name)}`;
		}
		case 'commodity':
			return str(s.code);
		case 'price': {
			const code = (id: unknown) => ref.commodities.get(str(id))?.code ?? '?';
			return `1 ${code(s.base_id)} = ${str(s.rate)} ${code(s.quote_id)} on ${dayName(str(s.date))}`;
		}
		case 'balance_check': {
			const a = ref.accounts.get(str(s.account_id));
			return `${a ? accountLabel(a, ref) : 'an account'} on ${dayName(str(s.date))}`;
		}
		case 'import_batch':
			return str(s.label) || 'without a label';
		default:
			return `“${str(s.name)}”`;
	}
}

/** What an edit of a transaction changed, one line per field. */
export function differences(before: Snapshot, after: Snapshot, ref: Reference): string[] {
	const out: string[] = [];
	const quoted = (v: unknown) => (str(v) ? `“${str(v)}”` : 'none');
	if (before.date !== after.date)
		out.push(`Date: ${dayName(str(before.date))} → ${dayName(str(after.date))}`);
	if (before.description !== after.description)
		out.push(`Description: ${quoted(before.description)} → ${quoted(after.description)}`);
	if (str(before.notes) !== str(after.notes))
		out.push(`Notes: ${quoted(before.notes)} → ${quoted(after.notes)}`);
	const tags = (v: Snapshot) => ((v.tags as string[] | undefined) ?? []).join(', ') || 'none';
	if (tags(before) !== tags(after)) out.push(`Tags: ${tags(before)} → ${tags(after)}`);
	// Kinds are derived: they change only with what they're derived from.
	const written = (v: Snapshot) =>
		JSON.stringify(splitsOf(v).map((s) => ({ ...s, kind: undefined })));
	if (written(before) !== written(after)) {
		const lines = (v: Snapshot) =>
			splitsOf(v)
				.map((s) => splitLine(s, ref))
				.join('; ');
		out.push(`Splits: were ${lines(before)}; now ${lines(after)}`);
	}
	return out;
}

const snap = (v: Change['before']) => (v ?? {}) as Snapshot;

/** An operation in words: a title, and lines saying what it changed. */
export function describe(op: Operation, ref: Reference): { title: string; lines: string[] } {
	const c = op.changes;
	const deletes = c.filter((x) => x.action === 'delete');
	const edits = c.filter((x) => x.action === 'update' && x.entity === 'transaction');
	const batch = deletes.find((x) => x.entity === 'import_batch');
	const deletedTx = deletes.filter((x) => x.entity === 'transaction');
	const txLines = (x: Change) => [
		entityLabel('transaction', snap(x.before), ref),
		...splitsOf(snap(x.before)).map((s) => splitLine(s, ref))
	];

	if (batch) {
		const n = deletedTx.length;
		return {
			title: `Removed import batch ${entityLabel('import_batch', snap(batch.before), ref)} and its ${n} ${plural('transaction', n)}`,
			lines: deletedTx.map((x) => entityLabel('transaction', snap(x.before), ref))
		};
	}
	if (deletes.length && deletes.length === c.length) {
		const entity = deletes[0].entity;
		if (deletes.every((x) => x.entity === entity)) {
			if (deletes.length === 1) {
				const x = deletes[0];
				return entity === 'transaction'
					? { title: 'Deleted transaction', lines: txLines(x) }
					: {
							title: `Deleted ${noun(entity)} ${entityLabel(entity, snap(x.before), ref)}`,
							lines: []
						};
			}
			return {
				title: `Deleted ${deletes.length} ${plural(noun(entity), deletes.length)}`,
				lines: deletes.flatMap((x) =>
					entity === 'transaction' ? txLines(x) : [entityLabel(entity, snap(x.before), ref)]
				)
			};
		}
	}
	const account = c.find((x) => x.action === 'update' && x.entity === 'account');
	if (account && c.length === 1) {
		return {
			title: `Removed a number from account ${entityLabel('account', snap(account.after), ref)}`,
			lines: []
		};
	}
	if (edits.length === 1 && c.length === 1) {
		const x = edits[0];
		return {
			title: op.undoes ? 'Undid an edit of transaction' : 'Edited transaction',
			lines: [
				entityLabel('transaction', snap(x.before), ref),
				...differences(snap(x.before), snap(x.after), ref)
			]
		};
	}
	return {
		title: `Changed ${c.length} ${plural('thing', c.length)}`,
		lines: c.map((x) => {
			const s = snap(x.after ?? x.before);
			const verb = { create: 'Added', update: 'Edited', delete: 'Deleted' }[x.action];
			return `${verb} ${noun(x.entity)} ${entityLabel(x.entity, s, ref)}`;
		})
	};
}
