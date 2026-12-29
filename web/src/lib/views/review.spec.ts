import { describe, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import { OUTSIDE, UNSET, blankSplit } from './editor';
import { rowDraft, rowProblems, rowUpdate } from './review';

const acct = (id: string, owner: string): Schemas['Account'] => ({
	id,
	name: id,
	owner_id: owner,
	kind: 'checking',
	liquid: true,
	archived: false,
	numbers: [],
	opening_balances: []
});
const ref: Reference = {
	parties: new Map([['home', { id: 'home', name: 'Home', kind: 'household' }]]),
	commodities: new Map([['usd', { id: 'usd', code: 'USD', kind: 'fiat', precision: 2 }]]),
	accounts: new Map([
		['checking', acct('checking', 'home')],
		['escrow', acct('escrow', 'home')]
	]),
	counterparties: new Map([
		['lender', { id: 'lender', name: 'Lender' }],
		['cash', { id: 'cash', name: 'Cash', system: 'cash' }],
		['cash-shop', { id: 'cash-shop', name: 'Cash' }]
	]),
	categories: new Map([
		['interest', { id: 'interest', name: 'Interest' }],
		['principal', { id: 'principal', name: 'Principal' }]
	]),
	tags: new Map(),
	recurring: new Map()
};
const bank = { account: 'checking', commodity: 'usd' };

const suggestion = (
	label: Schemas['Label'],
	value: string,
	confident: boolean
): Schemas['LabelSuggestion'] => ({
	label,
	value,
	confidence: confident ? 950 : 600,
	confident,
	reason: 'like before',
	suggester: { id: 's', kind: 'local', name: 'lexical-knn', version: '1', details: {} }
});

const row = (more: Partial<Schemas['StagedRow']> = {}): Schemas['StagedRow'] => ({
	statement: 0,
	position: 3,
	date: '2026-10-01',
	amount: '-1900.00',
	description: 'MORTGAGE PMT',
	status: 'new',
	options: ['add', 'omit'],
	decided: false,
	confirmed: false,
	state: 'unconfirmed',
	decision: 'add',
	tags: [],
	raw: {},
	chosen: [],
	suggestions: [],
	missing: [],
	not_applicable: [],
	splits: [],
	...more
});

describe('a bank row as a form', () => {
	it('shows yours and suggestions, and leaves the rest to choose', () => {
		const r = row({
			chosen: ['purpose'],
			purpose_id: 'home',
			suggestions: [suggestion('counterparty', 'lender', false)],
			missing: ['category']
		});
		const d = rowDraft(r, bank, ref);
		expect(d.splits).toHaveLength(1);
		const [s] = d.splits;
		expect(s.from).toEqual({ account: 'checking', outside: '' });
		expect(s.to).toEqual({ account: OUTSIDE, outside: 'Lender' });
		expect([s.quantity, s.category, s.purpose]).toEqual(['1900.00', UNSET, 'home']);
	});

	it('keeps the built-in Cash apart from yours called Cash', () => {
		for (const [id, to] of [
			['cash', { account: OUTSIDE, outside: '', builtin: 'cash' }],
			['cash-shop', { account: OUTSIDE, outside: 'Cash' }]
		] as const) {
			const r = row({ chosen: ['counterparty'], counterparty_id: id });
			const d = rowDraft(r, bank, ref);
			expect(d.splits[0].to).toEqual(to);
			expect(rowUpdate(r, d, ref).counterparty_id).toBe(id);
		}
	});

	it('sends everything it shows, so it is all yours', () => {
		const r = row({
			suggestions: [suggestion('counterparty', 'lender', true)],
			counterparty_id: 'lender',
			tags: ['trip']
		});
		const after = rowDraft(r, bank, ref);
		expect(rowUpdate(r, after, ref)).toEqual({ tags: ['trip'], counterparty_id: 'lender' });
		after.splits[0].category = 'principal';
		after.description = ' Monthly payment ';
		after.tags.push('home ');
		expect(rowUpdate(r, after, ref)).toEqual({
			set_description: 'Monthly payment',
			tags: ['trip', 'home'],
			counterparty_id: 'lender',
			category_id: 'principal'
		});
		after.splits[0].to = { account: 'escrow', outside: '' };
		expect(rowUpdate(r, after, ref)).toMatchObject({ transfer_account_id: 'escrow' });
		// A transfer pair added as one: its other side is the pair's.
		const paired = row({
			status: 'transfer_pair',
			transfer_account_id: 'escrow',
			transfer_pair: {
				import_id: 'i',
				statement: 0,
				position: 1,
				account_id: 'escrow',
				date: '2026-10-01',
				description: 'x'
			}
		});
		expect(rowUpdate(paired, rowDraft(paired, bank, ref), ref)).toEqual({ tags: [] });
	});

	it('splits into parts that must add up to the bank amount', () => {
		const r = row();
		const before = rowDraft(r, bank, ref);
		const after = structuredClone(before);
		after.splits[0] = {
			...after.splits[0],
			to: { account: OUTSIDE, outside: 'lender' },
			quantity: '1,200.00',
			category: 'principal',
			purpose: 'home'
		};
		after.splits.push({ ...blankSplit('usd', after.splits[0]), quantity: '500.00' });
		after.splits.push({
			...blankSplit('usd', after.splits[0]),
			to: { account: 'escrow', outside: '' },
			quantity: '100.00'
		});
		expect(rowProblems(r, after, ref)).toEqual([
			"The splits add up to 1800.00; the bank's amount is 1900.00."
		]);
		after.splits[2].quantity = '200.00';
		expect(rowProblems(r, after, ref)).toEqual([]);
		expect(rowUpdate(r, after, ref)).toEqual({
			tags: [],
			splits: [
				{
					amount: '1200.00',
					counterparty_id: 'lender',
					category_id: 'principal',
					purpose_id: 'home',
					recurring_id: null,
					description: null
				},
				{
					amount: '500.00',
					counterparty_id: 'lender',
					category_id: 'principal',
					purpose_id: 'home',
					recurring_id: null,
					description: null
				},
				{
					// A transfer: what it copied from the line above isn't sent.
					amount: '200.00',
					transfer_account_id: 'escrow',
					category_id: null,
					purpose_id: null,
					recurring_id: null,
					description: null
				}
			]
		});
		after.splits[1].to = { account: '', outside: '' };
		after.splits[1].category = UNSET;
		expect(rowProblems(r, after, ref)).toEqual(['Split 2: choose the other side.']);
	});

	it('unsplits into the row with every label yours', () => {
		const r = row({
			splits: [
				{
					amount: '1000.00',
					counterparty_id: 'lender',
					category_id: 'principal',
					purpose_id: 'home'
				},
				{ amount: '900.00', transfer_account_id: 'escrow' }
			]
		});
		const before = rowDraft(r, bank, ref);
		expect(before.splits.map((s) => [s.quantity, s.to.account, s.category])).toEqual([
			['1000.00', OUTSIDE, 'principal'],
			['900.00', 'escrow', UNSET]
		]);
		const after = structuredClone(before);
		after.splits.pop();
		expect(rowUpdate(r, after, ref)).toEqual({
			tags: [],
			splits: null,
			counterparty_id: 'lender',
			category_id: 'principal',
			purpose_id: 'home'
		});
	});
	it('answers what it pays once something is recurring', () => {
		const r = row({ suggestions: [suggestion('recurring', 'loan', true)], recurring_id: 'loan' });
		const d = rowDraft(r, bank, ref);
		expect(d.splits[0].recurring).toBe('loan');
		d.splits[0].to = { account: OUTSIDE, outside: 'Lender' };
		expect(rowUpdate(r, d, ref)).not.toHaveProperty('recurring_id');
		const some = {
			...ref,
			recurring: new Map([['loan', { id: 'loan' } as Schemas['RecurringState']]])
		};
		expect(rowUpdate(r, d, some)).toMatchObject({ recurring_id: 'loan' });
		d.splits[0].recurring = '';
		expect(rowUpdate(r, d, some)).toMatchObject({ recurring_id: null });
	});
});
