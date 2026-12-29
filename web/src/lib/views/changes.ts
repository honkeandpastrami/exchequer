// What a set changes besides its bank rows, as rows like theirs: what each
// is about, its amount, whether it's new, edited or deleted, and its values,
// or only those an edit changes; and what its form starts from and sends.

import type { Schemas } from '../api/client';
import { dayName, monthName } from '../dates';
import { accountKinds, commodityKinds, partyKinds } from '../labels';
import { formatAmount } from '../money';
import type { Reference } from '../reference';
import { cleanQuantity } from './editor';
import {
	amountOf,
	differences,
	entityLabel,
	facts,
	noun,
	type Snapshot,
	type Value
} from './history';
import {
	openingBalances,
	openingDrafts,
	openingIssues,
	type OpeningDraft
} from './opening-balances';
import {
	newRecurring,
	recurringDraft,
	recurringEdit,
	recurringKinds,
	recurringProblems,
	type RecurringDraft
} from './recurring';
import { scheduleName } from './repeats';
import type { Quantity } from './transactions';

type Body = { set?: Snapshot | null; before?: Snapshot | null; after?: Snapshot | null };
export type StagedChange = Omit<Schemas['StagedChange'], keyof Body> & Body;
type Entity = Schemas['Entity'];

export const changeKey = (c: Pick<StagedChange, 'entity' | 'id'>) => `${c.entity}/${c.id}`;

/** In History's words, and a new bank row's. */
export const actionNames: Record<Schemas['Action'], string> = {
	create: 'New',
	update: 'Edited',
	delete: 'Deleted'
};

export type ChangeView = {
	/** A transaction's day. */
	date?: string;
	title: string;
	/** What kind of thing it is, when not a transaction. */
	noun?: string;
	amount: Quantity[];
	values: Value[];
};

const str = (v: unknown) => (typeof v === 'string' ? v : '');
const list = <T>(v: unknown) => (Array.isArray(v) ? (v as T[]) : []);

/** `202606` at the end of a settlement's ID: its month. */
export const monthOf = (id: string) => `${id.slice(-6, -2)}-${id.slice(-2)}`;

/** What it will be, or was. One that can't be made is as it was asked for. */
export function snapshotOf(c: StagedChange): Snapshot {
	const s = { ...((c.after ?? { ...c.before, ...c.set }) as Snapshot) };
	if (c.entity === 'settlement') s.month = monthOf(c.id);
	if (c.entity === 'transaction' && !c.after)
		s.splits = list<Schemas['Split']>(s.splits).map((x) => ({
			...x,
			kind: x.kind ?? (x.from.account_id && !x.to.account_id ? 'expense' : 'income')
		}));
	return s;
}

const money = (amount: unknown, commodity: unknown, ref: Reference) =>
	`${formatAmount(str(amount))} ${ref.commodities.get(str(commodity))?.code ?? '?'}`;

/** What a thing that isn't a transaction holds, by name, as text; blank for
 * none. */
function fields(entity: Entity, s: Snapshot, ref: Reference): [string, string][] {
	const party = (id: unknown) => ref.parties.get(str(id))?.name ?? '?';
	const yes = (v: unknown) => (v ? 'Yes' : '');
	switch (entity) {
		case 'party':
			return [['Kind', partyKinds[s.kind as Schemas['PartyKind']] ?? '']];
		case 'commodity':
			return [
				['Kind', commodityKinds[s.kind as Schemas['CommodityKind']] ?? ''],
				['Decimals', String(s.precision ?? '')]
			];
		case 'account': {
			const limit = s.credit_limit as Schemas['CreditLimit'] | null | undefined;
			return [
				['Kind', accountKinds[s.kind as Schemas['AccountKind']] ?? ''],
				['Liquid', yes(s.liquid)],
				['Archived', yes(s.archived)],
				['Credit limit', limit ? money(limit.quantity, limit.commodity_id, ref) : ''],
				[
					'Opening balance',
					list<Schemas['OpeningBalance']>(s.opening_balances)
						.map((o) => `${money(o.amount, o.commodity_id, ref)} on ${dayName(o.date)}`)
						.join(', ')
				]
			];
		}
		case 'balance_check': {
			const made = s.reconciliation ? money(s.reconciliation, s.commodity_id, ref) : '';
			return [
				['Ledger', s.ledger && !made ? money(s.ledger, s.commodity_id, ref) : ''],
				['Reconciliation', made || yes(list(s.reconciled).length || s.reconcile)]
			];
		}
		case 'settlement':
			return [
				...list<Schemas['Stipend']>(s.stipends).map((x): [string, string] => [
					`Stipend for ${party(x.party_id)}`,
					`${formatAmount(x.amount)} USD`
				])
			];
		case 'recurring': {
			const name = (m: Map<string, { name: string }>, id: unknown) =>
				id ? (m.get(str(id))?.name ?? '?') : '';
			return [
				['Kind', recurringKinds[s.kind as Schemas['RecurringKind']] ?? ''],
				[
					'Amount',
					s.amounts
						? list<Schemas['RecurringAmount']>(s.amounts)
								.map((a) => `${money(a.amount, s.commodity_id, ref)} from ${dayName(a.from)}`)
								.join(', ')
						: money(s.amount, s.commodity_id, ref)
				],
				['Repeats', scheduleName(s as unknown as Schemas['Recurring'])],
				['First due', dayName(str(s.first_due))],
				['Ends', s.ends ? dayName(str(s.ends)) : ''],
				[s.kind === 'income' ? 'From' : 'To', name(ref.counterparties, s.counterparty_id)],
				['Category', name(ref.categories, s.category_id)],
				['For', name(ref.parties, s.purpose_id)],
				['Past payments', s.match_past ? 'Matched' : '']
			];
		}
		default:
			return [];
	}
}

/** A change as its row shows it. */
export function changeView(c: StagedChange, ref: Reference): ChangeView {
	const s = snapshotOf(c);
	const before = (c.before ?? {}) as Snapshot;
	if (c.entity === 'transaction')
		return {
			date: str(s.date),
			title: str(s.description),
			amount: amountOf([s], ref),
			values: c.action === 'update' ? differences(before, s, ref) : facts(s, ref)
		};
	const label = (x: Snapshot) => entityLabel(c.entity, x, ref);
	const now = fields(c.entity, s, ref);
	const values: Value[] = [];
	if (c.action === 'update') {
		if (label(before) !== label(s) && c.entity !== 'settlement')
			values.push({
				name: c.entity === 'price' ? 'Price' : c.entity === 'commodity' ? 'Code' : 'Name',
				from: c.entity === 'account' ? str(before.name) : label(before),
				value: c.entity === 'account' ? str(s.name) : label(s)
			});
		const was = new Map(fields(c.entity, before, ref));
		for (const [name, value] of now)
			// The reconciliation says what it does to the ledger.
			if (name !== 'Ledger' && (was.get(name) ?? '') !== value)
				values.push({ name, from: was.get(name) || 'none', value: value || 'none' });
	} else for (const [name, value] of now) if (value) values.push({ name, value });
	const check = c.entity === 'balance_check';
	if (str(s.date)) values.unshift({ name: 'Date', value: dayName(str(s.date)) });
	return {
		title: c.entity === 'settlement' ? monthName(monthOf(c.id)) : label(s),
		noun: noun(c.entity),
		amount: check
			? [{ commodity: ref.commodities.get(str(s.commodity_id)), quantity: str(s.amount) || '0' }]
			: [],
		values
	};
}

/** The names a set creates, next to those there are, so what refers to them
 * reads the same. */
export function withStaged(ref: Reference, changes: StagedChange[]): Reference {
	const created = changes.filter((c) => c.action === 'create');
	if (!created.length) return ref;
	const add = <T extends { id: string }>(m: Map<string, T>, entity: Entity) =>
		new Map([
			...m,
			...created
				.filter((c) => c.entity === entity && !m.has(c.id))
				.map((c): [string, T] => [c.id, { ...snapshotOf(c), id: c.id } as unknown as T])
		]);
	return {
		parties: add(ref.parties, 'party'),
		commodities: add(ref.commodities, 'commodity'),
		accounts: add(ref.accounts, 'account'),
		counterparties: add(ref.counterparties, 'counterparty'),
		categories: add(ref.categories, 'category'),
		tags: add(ref.tags, 'tag'),
		recurring: add(ref.recurring, 'recurring')
	};
}

const REFERS: Record<string, keyof Reference> = {
	account_id: 'accounts',
	counterparty_id: 'counterparties',
	category_id: 'categories',
	purpose_id: 'parties',
	owner_id: 'parties',
	party_id: 'parties',
	recurring_id: 'recurring',
	commodity_id: 'commodities',
	base_id: 'commodities',
	quote_id: 'commodities'
};

/** Whether everything `value` refers to has a name here. */
export function named(value: unknown, ref: Reference): boolean {
	if (Array.isArray(value)) return value.every((v) => named(v, ref));
	if (!value || typeof value !== 'object') return true;
	return Object.entries(value).every(([k, v]) =>
		k in REFERS && typeof v === 'string' ? ref[REFERS[k]].has(v) : named(v, ref)
	);
}

/** The counterparties `names` would add, each with its ID already. */
export const newNames = (names: string[]) =>
	names.map((name) => ({ id: crypto.randomUUID() as string, name }));

/** An edit that sets these fields: the API's own, whatever it's of. */
export const setting = (
	of: Pick<StagedChange, 'entity' | 'id'>,
	action: 'create' | 'update',
	set: object
): Schemas['ChangeEdit'] => ({
	entity: of.entity,
	id: of.id,
	action,
	set: set as Schemas['ChangeEdit']['set']
});

export const createNames = (fresh: { id: string; name: string }[]) =>
	fresh.map(({ id, name }) => setting({ entity: 'counterparty', id }, 'create', { name }));

/** `ref` with these counterparties too. */
export const withNames = (ref: Reference, fresh: { id: string; name: string }[]): Reference => ({
	...ref,
	counterparties: new Map([
		...ref.counterparties,
		...fresh.map((c): [string, Schemas['Counterparty']] => [c.id, c])
	])
});

/** What a transaction's form starts from. */
export function transactionOf(c: StagedChange): Schemas['Transaction'] {
	const s = { ...c.before, ...c.set } as Snapshot;
	return {
		...s,
		tags: list(s.tags),
		external_refs: list(s.external_refs),
		splits: list(s.splits)
	} as unknown as Schemas['Transaction'];
}

// ------------------------------------------------- Everything else's form ----

/** The form of anything but a transaction: every field any has, as typed. */
export type ChangeDraft = {
	name: string;
	kind: string;
	precision: string;
	owner: string;
	liquid: boolean;
	archived: boolean;
	limit: string;
	limitCommodity: string;
	openings: OpeningDraft[];
	base: string;
	quote: string;
	rate: string;
	date: string;
	account: string;
	commodity: string;
	amount: string;
	reconcile: boolean;
	stipends: Schemas['Stipend'][];
	recurring: RecurringDraft;
};

export function changeDraft(c: StagedChange, usd: string): ChangeDraft {
	const s = { ...snapshotOf(c), ...c.set } as Snapshot;
	const limit = s.credit_limit as Schemas['CreditLimit'] | null | undefined;
	return {
		name: str(s.name) || str(s.code),
		kind: str(s.kind),
		precision: String(s.precision ?? ''),
		owner: str(s.owner_id),
		liquid: s.liquid === undefined ? s.kind !== 'mortgage' && s.kind !== 'brokerage' : !!s.liquid,
		archived: !!s.archived,
		limit: limit?.quantity ?? '',
		limitCommodity: limit?.commodity_id ?? usd,
		openings: openingDrafts(list(s.opening_balances), usd),
		base: str(s.base_id),
		quote: str(s.quote_id),
		rate: str(s.rate),
		date: str(s.date),
		account: str(s.account_id),
		commodity: str(s.commodity_id) || usd,
		amount: str(s.amount),
		reconcile: typeof s.reconcile === 'boolean' ? s.reconcile : list(s.reconciled).length > 0,
		stipends: list<Schemas['Stipend']>(s.stipends).map((x) => ({ ...x })),
		recurring: { ...recurringDraft(s, usd), matchPast: !!s.match_past }
	};
}

const isAmount = (v: string) => /^-?\d+(\.\d+)?$/.test(cleanQuantity(v));

/** What to fix before asking the server. */
export function changeProblems(c: StagedChange, d: ChangeDraft, ref: Reference): string[] {
	const amount = (what: string, v: string) =>
		isAmount(v) ? [] : [`${what}: "${v}" isn't an amount.`];
	switch (c.entity) {
		case 'price':
			return amount('Price', d.rate);
		case 'balance_check':
			return c.action === 'create' ? amount('Bank', d.amount) : [];
		case 'account':
			return [
				...(d.kind === 'credit_card' && d.limit.trim() ? amount('Credit limit', d.limit) : []),
				...openingIssues(d.openings, ref)
			];
		case 'settlement':
			return d.stipends.flatMap((x) =>
				amount(`Stipend for ${ref.parties.get(x.party_id)?.name ?? '?'}`, x.amount)
			);
		case 'recurring':
			return recurringProblems(d.recurring);
		default:
			return [];
	}
}

/** Left out while nothing changes them: a new kind alone doesn't. */
function changedOpenings(c: StagedChange, d: ChangeDraft) {
	const now = openingBalances(d.openings);
	const key = (o: Schemas['OpeningBalance']) => `${o.commodity_id} ${o.date} ${o.amount}`;
	const keys = (l: Schemas['OpeningBalance'][]) => l.map(key).sort().join();
	const staged = !!c.set && 'opening_balances' in c.set;
	return staged || keys(now) !== keys(list(c.before?.opening_balances))
		? { opening_balances: now }
		: {};
}

/** What the form sends: the fields of the API's request. An edit leaves out
 * what can't change. */
export function changeSet(c: StagedChange, d: ChangeDraft): Record<string, unknown> {
	const creates = c.action === 'create';
	const name = d.name.trim();
	switch (c.entity) {
		case 'party':
			return creates ? { name, kind: d.kind } : { name };
		case 'commodity':
			return { code: name, kind: d.kind, precision: parseInt(d.precision, 10) };
		case 'price':
			return creates
				? { base_id: d.base, quote_id: d.quote, date: d.date, rate: cleanQuantity(d.rate) }
				: { rate: cleanQuantity(d.rate) };
		case 'account': {
			const limit = d.kind === 'credit_card' ? cleanQuantity(d.limit) : '';
			return {
				name,
				kind: d.kind,
				...(creates ? { owner_id: d.owner } : {}),
				// A mortgage is never liquid.
				liquid: d.kind !== 'mortgage' && d.liquid,
				archived: d.archived,
				credit_limit: limit ? { commodity_id: d.limitCommodity, quantity: limit } : null,
				...changedOpenings(c, d)
			};
		}
		case 'balance_check':
			return creates
				? {
						account_id: d.account,
						commodity_id: d.commodity,
						date: d.date,
						amount: cleanQuantity(d.amount),
						reconcile: d.reconcile
					}
				: { reconcile: d.reconcile };
		case 'settlement':
			return {
				stipends: d.stipends.map((x) => ({ ...x, amount: cleanQuantity(x.amount) }))
			};
		case 'recurring':
			return creates
				? newRecurring(d.recurring)
				: recurringEdit(changeDraft(c, d.commodity).recurring, d.recurring);
		default:
			return { name };
	}
}
