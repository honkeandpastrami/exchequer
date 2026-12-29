import { describe, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import {
	changeDraft,
	changeSet,
	changeView,
	monthOf,
	named,
	withStaged,
	type StagedChange
} from './changes';

const map = <T extends { id: string }>(...items: T[]) => new Map(items.map((i) => [i.id, i]));
const ref = {
	parties: map({ id: 'sam', name: 'Sam', kind: 'person' }),
	commodities: map({ id: 'usd', code: 'USD', kind: 'fiat', precision: 2 }),
	accounts: map({ id: 'card', name: 'Card', owner_id: 'sam', kind: 'credit_card', liquid: true }),
	counterparties: map({ id: 'shop', name: 'Shop' }),
	categories: map({ id: 'food', name: 'Food' }),
	tags: new Map(),
	recurring: new Map()
} as unknown as Reference;

const change = (more: Partial<StagedChange>): StagedChange => ({
	entity: 'category',
	id: 'c1',
	action: 'create',
	omitted: false,
	confirmed: false,
	state: 'unconfirmed',
	...more
});

const split = (category_id: string, extra = {}) => ({
	from: { account_id: 'card', commodity_id: 'usd', quantity: '12.00' },
	to: { counterparty_id: 'shop', commodity_id: 'usd', quantity: '12.00' },
	category_id,
	purpose_id: 'sam',
	...extra
});
const tx = (category: string, extra = {}) => ({
	date: '2026-03-02',
	description: 'Tent',
	tags: [],
	external_refs: [],
	splits: [split(category, extra)]
});

describe('staged changes', () => {
	it('names what a set creates wherever it is used', () => {
		const camping = change({ after: { id: 'c1', name: 'Camping' }, set: { name: 'Camping' } });
		const edit = change({
			entity: 'transaction',
			id: 't',
			action: 'update',
			before: tx('food', { kind: 'expense' }),
			after: tx('c1', { kind: 'expense' })
		});
		expect(named(edit.after, ref)).toBe(false);
		const r = withStaged(ref, [camping, edit]);
		expect(named(edit.after, r)).toBe(true);
		expect(changeView(edit, r)).toMatchObject({
			date: '2026-03-02',
			title: 'Tent',
			values: [{ name: 'Category', from: 'Food', value: 'Camping' }]
		});
	});

	it('shows one that can’t be made as it was asked for', () => {
		const c = change({ entity: 'transaction', set: tx('food'), problem: 'the month is closed' });
		const v = changeView(c, ref);
		expect(v.title).toBe('Tent');
		expect(v.amount[0].quantity).toBe('-12.00');
	});

	it('shows only what an edit changes, or all a new one has', () => {
		const card = { name: 'Card', owner_id: 'sam', kind: 'credit_card', liquid: true };
		const edit = change({
			entity: 'account',
			action: 'update',
			before: card,
			after: { ...card, name: 'Visa', archived: true }
		});
		expect(changeView(edit, ref)).toMatchObject({
			title: 'Sam · Visa',
			noun: 'Account',
			values: [
				{ name: 'Name', from: 'Card', value: 'Visa' },
				{ name: 'Archived', from: 'none', value: 'Yes' }
			]
		});
		const fresh = changeView(change({ entity: 'account', after: card }), ref);
		expect(fresh.values.map((v) => v.name)).toEqual(['Kind', 'Liquid']);
	});

	it('shows a balance check and its reconciliation as one account’s amounts', () => {
		const c = change({
			entity: 'balance_check',
			after: {
				account_id: 'card',
				commodity_id: 'usd',
				date: '2026-03-31',
				amount: '100.00',
				ledger: '100.00',
				reconciliation: '-5.00'
			}
		});
		expect(changeView(c, ref)).toMatchObject({
			title: 'Sam · Card',
			noun: 'Balance check',
			values: [
				{ name: 'Date', value: 'Mar 31, 2026' },
				{ name: 'Reconciliation', value: '−5.00 USD' }
			]
		});
	});

	it('names a settlement by its month', () => {
		const id = '00000000-0000-0000-0000-000000202606';
		expect(monthOf(id)).toBe('2026-06');
		const stipends = (amount: string) => ({ stipends: [{ party_id: 'sam', amount }] });
		const c = change({
			entity: 'settlement',
			id,
			action: 'update',
			before: stipends('500.00'),
			after: stipends('650.00')
		});
		expect(changeView(c, ref)).toMatchObject({
			title: 'Jun 2026',
			values: [{ name: 'Stipend for Sam', from: '500.00 USD', value: '650.00 USD' }]
		});
	});

	it('sends an account’s opening balances only when they change', () => {
		const opening = { amount: '10.00', commodity_id: 'usd', date: '2026-01-01' };
		const before = {
			name: 'Card',
			owner_id: 'sam',
			kind: 'credit_card',
			liquid: true,
			opening_balances: [opening] as Schemas['OpeningBalance'][]
		};
		const c = change({
			entity: 'account',
			action: 'update',
			before,
			after: before,
			set: { name: 'V' }
		});
		const d = changeDraft(c, 'usd');
		expect(changeSet(c, d)).toMatchObject({ name: 'V', kind: 'credit_card' });
		expect(changeSet(c, d)).not.toHaveProperty('opening_balances');
		d.openings[0].amount = '1,200';
		expect(changeSet(c, d)).toMatchObject({
			opening_balances: [{ ...opening, amount: '1200' }]
		});
	});
	it('shows and edits something recurring', () => {
		const gym = {
			name: 'Gym',
			kind: 'expense',
			amount: '40.00',
			commodity_id: 'usd',
			rule: 'FREQ=MONTHLY',
			first_due: '2026-01-05'
		};
		const added = change({
			entity: 'recurring',
			action: 'create',
			set: gym as StagedChange['set'],
			after: gym
		});
		expect(changeView(added, ref)).toMatchObject({
			title: 'Gym',
			noun: 'Recurring',
			values: [
				{ name: 'Kind', value: 'Expense' },
				{ name: 'Amount', value: '40.00 USD' },
				{ name: 'Repeats', value: 'Every month on the 5th' },
				{ name: 'First due', value: 'Jan 5, 2026' }
			]
		});
		// Not asked to match the past: the form doesn't ask for it either.
		expect(changeSet(added, changeDraft(added, 'usd'))).toMatchObject({ match_past: false });
		const { amount, ...rest } = gym;
		const now = { ...rest, amounts: [{ from: '2026-01-05', amount }] };
		const edited = change({ entity: 'recurring', action: 'update', before: now, after: now });
		const d = changeDraft(edited, 'usd');
		d.recurring.amounts?.unshift({ from: '2026-03-01', amount: '45' });
		expect(changeSet(edited, d)).toEqual({
			amounts: [...now.amounts, { from: '2026-03-01', amount: '45' }]
		});
	});
});
