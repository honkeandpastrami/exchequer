import { describe as group, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import { describe, differences, splitLine } from './history';

const ref: Reference = {
	parties: new Map([['sam', { id: 'sam', name: 'Sam', kind: 'person' }]]),
	commodities: new Map([['usd', { id: 'usd', code: 'USD', kind: 'fiat', precision: 2 }]]),
	accounts: new Map([
		[
			'card',
			{
				id: 'card',
				name: 'Card',
				owner_id: 'sam',
				kind: 'credit_card',
				liquid: true,
				archived: false,
				numbers: []
			}
		]
	]),
	counterparties: new Map([['grocer', { id: 'grocer', name: 'Grocer' }]]),
	categories: new Map(),
	tags: new Map()
};

const split = (quantity: string, kind: Schemas['Kind'] = 'expense') => ({
	from: { account_id: 'card', commodity_id: 'usd', quantity },
	to: { counterparty_id: 'grocer', commodity_id: 'usd', quantity },
	kind
});

const tx = (over: Record<string, unknown> = {}) => ({
	id: 't1',
	date: '2026-03-14',
	description: 'Weekly shop',
	tags: [],
	splits: [split('80.00')],
	...over
});

const op = (changes: Schemas['Change'][], over: Partial<Schemas['Operation']> = {}) =>
	({ id: 1, at: '2026-03-14T12:00:00Z', undoable: true, changes, ...over }) as Schemas['Operation'];

const change = (
	action: Schemas['ChangeAction'],
	entity: string,
	before?: object,
	after?: object
): Schemas['Change'] =>
	({ action, entity, entity_id: 'x', before, after }) as unknown as Schemas['Change'];

group('history', () => {
	it('writes a split on one line', () => {
		expect(splitLine(split('1234.50'), ref)).toBe('1,234.50 USD, Sam · Card → Grocer');
	});

	it('lists only what an edit changed, ignoring derived kinds', () => {
		expect(differences(tx(), tx({ splits: [split('80.00', 'transfer')] }), ref)).toEqual([]);
		expect(
			differences(
				tx(),
				tx({ date: '2026-03-20', description: 'Hardware', notes: 'Nails', tags: ['home'] }),
				ref
			)
		).toEqual([
			'Date: Mar 14, 2026 → Mar 20, 2026',
			'Description: “Weekly shop” → “Hardware”',
			'Notes: none → “Nails”',
			'Tags: none → home'
		]);
		expect(differences(tx(), tx({ splits: [split('12.50')] }), ref)).toEqual([
			'Splits: were 80.00 USD, Sam · Card → Grocer; now 12.50 USD, Sam · Card → Grocer'
		]);
	});

	it('names an edit, and its undo', () => {
		const edit = change('update', 'transaction', tx(), tx({ description: 'Hardware' }));
		expect(describe(op([edit]), ref)).toEqual({
			title: 'Edited transaction',
			lines: ['Mar 14, 2026 “Weekly shop”', 'Description: “Weekly shop” → “Hardware”']
		});
		expect(describe(op([edit], { undoes: 7 }), ref).title).toBe('Undid an edit of transaction');
	});

	it('names deletes of any kind', () => {
		expect(describe(op([change('delete', 'transaction', tx())]), ref)).toEqual({
			title: 'Deleted transaction',
			lines: ['Mar 14, 2026 “Weekly shop”', '80.00 USD, Sam · Card → Grocer']
		});
		expect(describe(op([change('delete', 'category', { name: 'Food' })]), ref).title).toBe(
			'Deleted category “Food”'
		);
		expect(
			describe(op([change('delete', 'account', { name: 'Card', owner_id: 'sam' })]), ref).title
		).toBe('Deleted account Sam · Card');
		expect(
			describe(
				op([change('delete', 'transaction', tx()), change('delete', 'transaction', tx())]),
				ref
			).title
		).toBe('Deleted 2 transactions');
	});

	it('names an undone import batch with its transactions', () => {
		const d = describe(
			op([
				change('delete', 'transaction', tx()),
				change('delete', 'import_batch', { label: 'March card' })
			]),
			ref
		);
		expect(d).toEqual({
			title: 'Removed import batch March card and its 1 transaction',
			lines: ['Mar 14, 2026 “Weekly shop”']
		});
	});
});
