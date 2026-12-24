import { describe, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import {
	OUTSIDE,
	blankDraft,
	blankSplit,
	cashLabels,
	differsFrom,
	fromTransaction,
	legOf,
	legTag,
	legText,
	newCounterparties,
	preview,
	problems,
	redepositsCash,
	sideChoices,
	splitTotals,
	toRequest,
	UNKNOWN,
	unknownLeg,
	type Draft,
	type SplitDraft
} from './editor';

const acct = (id: string, owner: string, liquid = true): Schemas['Account'] => ({
	id,
	name: id,
	owner_id: owner,
	kind: liquid ? 'checking' : 'brokerage',
	liquid,
	archived: false,
	numbers: [],
	opening_balances: []
});
const ref: Reference = {
	parties: new Map([['p-home', { id: 'p-home', name: 'Home', kind: 'household' }]]),
	commodities: new Map([
		['usd', { id: 'usd', code: 'USD', kind: 'fiat', precision: 2 }],
		['eur', { id: 'eur', code: 'EUR', kind: 'fiat', precision: 2 }]
	]),
	accounts: new Map([
		['alex', acct('alex', 'p-alex')],
		['sam', acct('sam', 'p-sam')],
		['alex2', acct('alex2', 'p-alex')],
		['broker', acct('broker', 'p-alex', false)]
	]),
	counterparties: new Map([
		['grocer', { id: 'grocer', name: 'Grocer' }],
		['opening', { id: 'opening', name: 'Opening balances', system: 'opening_balances' }],
		['cash', { id: 'cash', name: 'Cash', system: 'cash' }],
		// Yours, with the built-in's name.
		['cash-shop', { id: 'cash-shop', name: 'Cash' }]
	]),
	categories: new Map(),
	tags: new Map()
};

const split = (from: string, to: string, more: Partial<SplitDraft> = {}): SplitDraft => {
	// An account's ID, a built-in counterparty's ID, else a name.
	const leg = (x: string) =>
		ref.accounts.has(x)
			? { account: x, outside: '' }
			: ref.counterparties.get(x)?.system
				? { account: OUTSIDE, outside: '', builtin: x }
				: { account: OUTSIDE, outside: x };
	return { ...blankSplit('usd'), from: leg(from), to: leg(to), quantity: '12.50', ...more };
};

describe('editor preview', () => {
	it('derives the kind and the fields it allows', () => {
		expect(preview(split('alex', 'Grocer'), ref)).toEqual({
			kind: 'expense',
			category: true,
			purpose: true,
			settles: false
		});
		expect(preview(split('Grocer', 'alex'), ref).kind).toBe('income');
		expect(preview(split('alex', 'alex2'), ref)).toMatchObject({
			kind: 'transfer',
			category: false,
			settles: false
		});
		expect(preview(split('alex', 'sam'), ref).settles).toBe(true);
		// Out of an investment, and into it: income and an expense.
		expect(preview(split('broker', 'alex'), ref)).toMatchObject({
			kind: 'income',
			category: true,
			purpose: true
		});
		expect(preview(split('alex', 'broker'), ref)).toMatchObject({
			kind: 'expense',
			purpose: true
		});
		expect(preview(split('broker', 'Grocer'), ref)).toMatchObject({
			category: true,
			purpose: false
		});
		expect(preview(split('alex', 'alex', { converted: true, toCommodity: 'eur' }), ref).kind).toBe(
			'conversion'
		);
		// Opening balances are neither spending nor income.
		expect(preview(split('alex', 'opening'), ref)).toMatchObject({
			kind: 'adjustment',
			category: false,
			purpose: false
		});
		// Known by being built in, never by name: yours called that isn't it.
		expect(preview(split('alex', 'Opening balances'), ref).kind).toBe('expense');
		// Cash is spent and redeposited like any money: never an adjustment.
		expect(preview(split('alex', 'cash'), ref)).toMatchObject({
			kind: 'expense',
			category: true,
			purpose: true
		});
		expect(preview(split('cash', 'alex'), ref).kind).toBe('income');
		expect(preview(split('alex', 'alex'), ref).kind).toBeNull();
		expect(preview(split('Grocer', 'Someone'), ref).kind).toBeNull();
	});
});

describe('editor checks', () => {
	it('points out what the server would refuse', () => {
		const d = { ...blankDraft('usd', '2026-03-01'), description: 'Lunch' };
		d.splits = [
			split('alex', 'Grocer', { quantity: '1,234.50', category: 'food', purpose: 'p-alex' })
		];
		expect(problems(d, ref)).toEqual([]);
		// Income and spending say what they were and who they were for:
		// there's no default.
		d.splits = [split('alex', 'Grocer')];
		expect(problems(d, ref)).toEqual(['Choose a category.', "Choose who it's for."]);
		d.splits = [
			split('alex', 'Grocer', { quantity: '1.234', category: 'food', purpose: 'p-alex' }),
			{ ...split('alex', 'Grocer', { quantity: '0' }), to: { account: '', outside: '' } }
		];
		expect(problems(d, ref)).toEqual([
			'Split 1: USD has 2 decimal places.',
			'Split 2: choose both sides, at least one of them your account.',
			'Split 2: the amount must be more than zero.'
		]);
	});
});

describe('a copy', () => {
	const original = (): Draft => ({
		...blankDraft('usd', '2026-03-01'),
		description: 'Lunch',
		notes: 'with Sam',
		tags: ['work'],
		splits: [split('alex', 'Grocer', { quantity: '12.50', category: 'food', purpose: 'p-alex' })]
	});

	it("can't be saved as it was copied", () => {
		const o = original();
		expect(differsFrom(original(), o)).toBe(false);
		expect(problems(original(), ref, o)).toEqual([
			'Change something first: this is the same as the original.'
		]);
		const d = { ...original(), date: '2026-03-02' };
		expect(problems(d, ref, o)).toEqual([]);
	});

	it('differs by its date, description, sides, amount, currency, category or who it is for', () => {
		const o = original();
		const changed = (more: Partial<SplitDraft>) => ({
			...original(),
			splits: [{ ...original().splits[0], ...more }]
		});
		expect(differsFrom({ ...original(), date: '2026-04-01' }, o)).toBe(true);
		expect(differsFrom({ ...original(), description: 'Dinner' }, o)).toBe(true);
		expect(differsFrom(changed({ from: { account: 'sam', outside: '' } }), o)).toBe(true);
		expect(differsFrom(changed({ to: { account: OUTSIDE, outside: 'Bakery' } }), o)).toBe(true);
		expect(differsFrom(changed({ quantity: '12.51' }), o)).toBe(true);
		expect(differsFrom(changed({ commodity: 'eur' }), o)).toBe(true);
		expect(differsFrom(changed({ converted: true, toCommodity: 'eur', toQuantity: '11' }), o)).toBe(
			true
		);
		expect(differsFrom(changed({ category: 'fun' }), o)).toBe(true);
		expect(differsFrom(changed({ purpose: 'p-sam' }), o)).toBe(true);
	});

	it('differs by a split added or removed', () => {
		const o = original();
		const more = { ...original(), splits: [...original().splits, split('alex', 'Grocer')] };
		expect(differsFrom(more, o)).toBe(true);
		expect(differsFrom(o, more)).toBe(true);
	});

	it("doesn't differ by notes, tags, or the same amount written another way", () => {
		const o = original();
		expect(differsFrom({ ...original(), notes: 'alone', tags: [] }, o)).toBe(false);
		const same = (more: Partial<SplitDraft>) => ({
			...original(),
			splits: [{ ...original().splits[0], ...more }]
		});
		expect(differsFrom(same({ quantity: '12.5' }), o)).toBe(false);
		expect(differsFrom(same({ to: { account: OUTSIDE, outside: ' grocer ' } }), o)).toBe(false);
	});
});

describe('editor totals', () => {
	it('adds the typed amounts, per commodity, exactly', () => {
		expect(
			splitTotals([
				split('alex', 'Lender', { quantity: '1,200.10' }),
				split('alex', 'Lender', { quantity: '0.20' }),
				split('alex', 'Escrow', { quantity: '' }),
				split('alex', 'Shop', { quantity: '5', commodity: 'eur' })
			])
		).toEqual([
			{ commodity: 'usd', value: '1200.30' },
			{ commodity: 'eur', value: '5' }
		]);
	});
});

describe('editor request', () => {
	it('drops fields the split cannot have and resolves names', () => {
		const d = { ...blankDraft('usd', '2026-03-01'), description: ' Lunch ', tags: ['a', ' b', ''] };
		d.splits = [
			split('alex', 'grocer', { quantity: '1,000.00', category: 'food', purpose: 'p-sam' }),
			split('alex', 'alex2', { category: 'food', settles: '2026-02' })
		];
		const r = toRequest(d, ref);
		expect(r.description).toBe('Lunch');
		expect(r.tags).toEqual(['a', 'b']);
		expect(r.splits[0]).toEqual({
			from: { account_id: 'alex', commodity_id: 'usd', quantity: '1000.00' },
			to: { counterparty_id: 'grocer', commodity_id: 'usd', quantity: '1000.00' },
			category_id: 'food',
			purpose_id: 'p-sam',
			settles: null,
			description: null
		});
		expect(r.splits[1]).toMatchObject({ category_id: null, settles: null });
	});

	it('leaves an unnamed outside side unknown', () => {
		const d = { ...blankDraft('usd', '2026-03-01'), description: 'Cash' };
		d.splits = [split('alex', '  ', { category: 'food', purpose: 'p-alex' })];
		expect(problems(d, ref)).toEqual([]);
		expect(preview(d.splits[0], ref).kind).toBe('expense');
		expect(newCounterparties(d, ref)).toEqual([]);
		expect(toRequest(d, ref).splits[0].to).toEqual({ commodity_id: 'usd', quantity: '12.50' });
	});

	it('round-trips a transaction', () => {
		const tx: Schemas['Transaction'] = {
			id: 't',
			date: '2026-03-01',
			description: 'Euros',
			notes: null,
			tags: ['trip'],
			import_batch_id: 'b',
			external_refs: [{ source: 'bank', ref: '1' }],
			splits: [
				{
					from: { account_id: 'alex', commodity_id: 'usd', quantity: '110.00' },
					to: { account_id: 'alex2', commodity_id: 'eur', quantity: '100.00' },
					kind: 'conversion'
				}
			]
		};
		const r = toRequest(fromTransaction(tx, ref), ref);
		expect(r).toEqual({
			date: tx.date,
			description: tx.description,
			notes: null,
			tags: ['trip'],
			external_refs: tx.external_refs,
			splits: [
				{
					from: tx.splits[0].from,
					to: tx.splits[0].to,
					category_id: null,
					purpose_id: null,
					settles: null,
					description: null
				}
			]
		});
	});

	it('lists counterparties to create', () => {
		const d = blankDraft('usd', '2026-03-01');
		d.splits = [split('alex', 'grocer'), split('alex', 'New Shop'), split('new shop ', 'alex')];
		expect(newCounterparties(d, ref)).toEqual(['New Shop']);
		// A built-in's name is free for one of yours; the built-in is never created.
		const home = {
			...ref,
			counterparties: new Map([...ref.counterparties].filter(([k]) => k !== 'cash-shop'))
		};
		d.splits = [split('alex', 'cash'), split('alex', 'Cash')];
		expect(newCounterparties(d, home)).toEqual(['Cash']);
	});

	it('sends a built-in by ID, yours by name', () => {
		const d = { ...blankDraft('usd', '2026-03-01'), description: 'ATM' };
		d.splits = [
			split('alex', 'cash', { category: 'c', purpose: 'p-home' }),
			split('alex', 'Cash', { category: 'c', purpose: 'p-home' }),
			split('alex', 'Nobody', { category: 'c', purpose: 'p-home' })
		];
		d.splits[2].to = unknownLeg();
		const sent = toRequest(d, ref).splits.map((s) => s.to.counterparty_id);
		expect(sent).toEqual(['cash', 'cash-shop', undefined]);
		// And reads them back the same.
		const tx = { id: 't', version: 1, external_refs: [], kind: [], ...toRequest(d, ref) };
		expect(
			fromTransaction(tx as unknown as Schemas['Transaction'], ref).splits.map((s) => s.to)
		).toEqual([
			{ account: OUTSIDE, outside: '', builtin: 'cash' },
			{ account: OUTSIDE, outside: 'Cash' },
			{ account: OUTSIDE, outside: '' }
		]);
		// Cash isn't yours called Cash.
		const copy = { ...d, splits: [d.splits[1], d.splits[1], d.splits[2]] };
		expect(differsFrom(copy, d)).toBe(true);
	});

	it('fills a cash redeposit from the last cash withdrawal', () => {
		const redeposit = split('cash', 'alex');
		expect(redepositsCash(redeposit, ref)).toBe(true);
		expect(redepositsCash(split('Cash', 'alex'), ref)).toBe(false);
		expect(redepositsCash(split('alex', 'cash'), ref)).toBe(false);
		expect(redepositsCash(split('cash', 'alex', { category: 'c', purpose: 'p' }), ref)).toBe(false);
		const tx = (to: string, category: string): Schemas['Transaction'] =>
			({
				splits: [
					{
						from: { account_id: 'alex', commodity_id: 'usd', quantity: '100' },
						to: { counterparty_id: to, commodity_id: 'usd', quantity: '100' },
						category_id: category,
						purpose_id: 'p-home'
					}
				]
			}) as unknown as Schemas['Transaction'];
		expect(cashLabels([tx('cash-shop', 'shop'), tx('cash', 'travel')], ref)).toEqual({
			category: 'travel',
			purpose: 'p-home'
		});
		expect(cashLabels([tx('grocer', 'food')], ref)).toBeUndefined();
	});
});

describe('a side, typed', () => {
	const home = {
		...ref,
		parties: new Map([
			...ref.parties,
			['p-alex', { id: 'p-alex', name: 'Alex', kind: 'person' as const }]
		])
	};

	it('is an account by its label, else someone outside by name', () => {
		expect(legOf('alex · alex2', home)).toEqual({ account: 'alex2', outside: '' });
		expect(legOf(' grocer ', home)).toEqual({ account: OUTSIDE, outside: 'grocer' });
		expect(legOf('Corner shop', home)).toEqual({ account: OUTSIDE, outside: 'Corner shop' });
		// Text is always yours: never unknown, never a built-in.
		expect(legOf('unknown', home)).toEqual({ account: OUTSIDE, outside: 'unknown' });
		expect(legOf('cash', home)).toEqual({ account: OUTSIDE, outside: 'cash' });
		expect(legOf('  ', home)).toEqual({ account: '', outside: '' });
	});

	it('shows as it would be typed', () => {
		for (const t of ['Alex · alex2', 'Grocer', 'Cash', ''])
			expect(legText(legOf(t, home), home)).toBe(t);
	});

	it("is a tag when it isn't a value", () => {
		const cash = { account: OUTSIDE, outside: '', builtin: 'cash' };
		expect([legTag(cash, home), legText(cash, home)]).toEqual(['Cash', '']);
		expect([legTag(unknownLeg(), home), legText(unknownLeg(), home)]).toEqual([UNKNOWN, '']);
		expect(legTag(legOf('Cash', home), home)).toBeUndefined();
		expect(legTag(legOf('alex · alex2', home), home)).toBeUndefined();
	});

	it('offers accounts, then counterparties, matching anywhere', () => {
		expect(sideChoices('ALEX', home).map((c) => c.text)).toEqual([
			'Alex · alex',
			'Alex · alex2',
			'Alex · broker'
		]);
		// Yours only: the built-ins are tags, offered apart.
		expect(sideChoices('o', home, 'broker')).toEqual([{ text: 'Grocer', kind: 'counterparty' }]);
		expect(sideChoices('cash', home)).toEqual([{ text: 'Cash', kind: 'counterparty' }]);
	});
});
