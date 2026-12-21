import { describe, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import { changeLines, changeTitle, differences, restoreLabel, splitLine } from './history';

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

const split = (quantity: string): Schemas['VersionSplit'] => ({
	from: { account_id: 'card', commodity_id: 'usd', quantity },
	to: { counterparty_id: 'grocer', commodity_id: 'usd', quantity },
	kind: 'expense'
});

const version = (over: Partial<Schemas['TransactionVersion']> = {}) => ({
	date: '2026-03-14',
	description: 'Weekly shop',
	tags: [],
	external_refs: [],
	splits: [split('80.00')],
	...over
});

describe('transaction history', () => {
	it('names each change and who made it', () => {
		expect(changeTitle({ action: 'update', by: 'Sam' })).toBe('Edited by Sam');
		expect(changeTitle({ action: 'delete', by: 'Sam' })).toBe('Deleted by Sam');
		expect(changeTitle({ action: 'create' })).toBe('Created');
	});

	it('offers to restore what came before an edit or a delete, never a create', () => {
		expect(restoreLabel({ action: 'update' })).toBe('Restore as before this edit');
		expect(restoreLabel({ action: 'delete' })).toBe('Restore as deleted');
		expect(restoreLabel({ action: 'create' })).toBeNull();
	});

	it('writes a split on one line', () => {
		expect(splitLine(split('1234.50'), ref)).toBe('1,234.50 USD, Sam · Card → Grocer');
	});

	it('lists only what an edit changed', () => {
		expect(differences(version(), version(), ref)).toEqual([]);
		expect(
			differences(
				version(),
				version({
					date: '2026-03-20',
					description: 'Hardware',
					notes: 'Nails',
					tags: ['home'],
					splits: [split('12.50')]
				}),
				ref
			)
		).toEqual([
			'Date: Mar 14, 2026 → Mar 20, 2026',
			'Description: “Weekly shop” → “Hardware”',
			'Notes: none → “Nails”',
			'Tags: none → home',
			'Splits: were 80.00 USD, Sam · Card → Grocer; now 12.50 USD, Sam · Card → Grocer'
		]);
	});

	it('ignores a kind that changed only because something else did', () => {
		const before = version();
		const after = version({ splits: [{ ...split('80.00'), kind: 'transfer' }] });
		expect(differences(before, after, ref)).toEqual([]);
	});

	it('shows the whole transaction for a create or a delete', () => {
		const change: Schemas['TransactionChange'] = {
			id: 'c1',
			at: '2026-03-14T12:00:00Z',
			action: 'delete',
			before: version()
		};
		expect(changeLines(change, ref)).toEqual([
			'Mar 14, 2026 “Weekly shop”',
			'80.00 USD, Sam · Card → Grocer'
		]);
	});
});
