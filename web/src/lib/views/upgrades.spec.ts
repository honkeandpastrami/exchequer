import { describe as group, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import { changedRow, summary, upgradeRow, upgradesSince } from './upgrades';

const named = (id: string, name: string) => [id, { id, name }] as const;
const ref = {
	parties: new Map([named('sam', 'Sam')]),
	commodities: new Map([['usd', { id: 'usd', code: 'USD' }]]),
	accounts: new Map([['card', { id: 'card', name: 'Card', owner_id: 'sam' }]]),
	counterparties: new Map([named('grocer', 'Grocer')]),
	categories: new Map(),
	tags: new Map(),
	recurring: new Map()
} as unknown as Reference;

const upgrade = (over: Partial<Schemas['Upgrade']> = {}): Schemas['Upgrade'] => ({
	id: 1,
	at: '2026-03-14T12:00:00Z',
	release: '2.0.0',
	failed: false,
	attempts: 1,
	migrations: [],
	has_rows: false,
	...over
});

/** The spec types a row's values as `Object`. */
const row = (over: object) => over as Schemas['UpgradeRow'];

group('upgrades', () => {
	it('sums up each migration', () => {
		const rows: Schemas['RowCount'][] = [
			{ table: 'balance_check', action: 'add', count: 3 },
			{ table: 'split', action: 'change', count: 1 },
			{ table: 'category', action: 'delete', count: 2 }
		];
		expect(summary({ version: 1, description: 'x', rows })).toBe(
			'3 balance checks added, 1 split changed, 2 categories deleted'
		);
		expect(summary({ version: 1, description: 'x', rows: [] })).toBe('No data changed');
		expect(summary({ version: 1, description: 'x' })).toBe('Not recorded');
	});

	it('shows a failed upgrade with why, and that nothing changed', () => {
		const view = upgradeRow(upgrade({ failed: true, error: 'disk full', attempts: 3 }));
		expect(view).toMatchObject({ title: 'Upgrade to 2.0.0', tone: 'error', words: 'Failed' });
		expect(view.when).toMatch(/, tried 3 times$/);
		expect(view.values).toEqual([
			{ name: 'Data', value: 'Left as it was' },
			{ name: 'Why', value: 'disk full' }
		]);
	});

	it('shows only upgrades as old as the operations loaded', () => {
		const all = [upgrade(), upgrade({ id: 2, at: '2026-01-01T00:00:00Z' })];
		expect(upgradesSince(all, '2026-03-01T00:00:00Z').map((u) => u.id)).toEqual([1]);
		expect(upgradesSince(all, null)).toHaveLength(2);
	});

	it('names what a changed row holds', () => {
		const changed = changedRow(
			row({
				id: 1,
				version: 35,
				table: 'split',
				action: 'change',
				key: { transaction_id: 't1', position: 0 },
				before: { adjustment: 'opening_balance', to_counterparty_id: null },
				after: { adjustment: 'reconciliation', to_counterparty_id: 'grocer' },
				transaction: { id: 't1', date: '2026-02-01', description: 'Start' }
			}),
			'2026-03-14T12:00:00Z',
			ref
		);
		expect(changed).toMatchObject({ date: '2026-02-01', title: 'Start', noun: 'Split' });
		expect(changed.values).toEqual([
			{ name: 'Adjustment', from: 'Opening balance', value: 'Reconciliation' },
			{ name: 'To counterparty', from: 'none', value: 'Grocer' }
		]);
		const added = changedRow(
			row({
				id: 2,
				version: 35,
				table: 'balance_check',
				action: 'add',
				key: { id: 'b1' },
				after: { id: 'b1', account_id: 'card', date: '2026-02-01', balance: '100.50', note: null }
			}),
			'2026-03-14T12:00:00Z',
			ref
		);
		expect(added).toMatchObject({ title: '', noun: 'Balance check', words: 'Added' });
		expect(added.values).toEqual([
			{ name: 'Account', value: 'Sam · Card' },
			{ name: 'Date', value: 'Feb 1, 2026' },
			{ name: 'Balance', value: '100.50' }
		]);
	});
});
