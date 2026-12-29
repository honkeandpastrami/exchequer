import { describe as group, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import { actsText, differences, rowOf } from './history';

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
				numbers: [],
				opening_balances: []
			}
		]
	]),
	counterparties: new Map([['grocer', { id: 'grocer', name: 'Grocer' }]]),
	categories: new Map(),
	tags: new Map(),
	recurring: new Map()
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
	it('lists only what an edit changed, ignoring derived kinds', () => {
		expect(differences(tx(), tx({ splits: [split('80.00', 'transfer')] }), ref)).toEqual([]);
		expect(
			differences(
				tx(),
				tx({ date: '2026-03-20', description: 'Hardware', notes: 'Nails', tags: ['home'] }),
				ref
			)
		).toEqual([
			{ name: 'Date', from: 'Mar 14, 2026', value: 'Mar 20, 2026' },
			{ name: 'Description', from: 'Weekly shop', value: 'Hardware' },
			{ name: 'Notes', from: 'none', value: 'Nails' },
			{ name: 'Tags', from: 'none', value: 'home' }
		]);
		expect(differences(tx(), tx({ splits: [split('12.50')] }), ref)).toEqual([
			{ name: 'Amount', from: '80.00 USD', value: '12.50 USD' }
		]);
	});

	it('shows an edit like its transaction, with what changed', () => {
		const edit = change('update', 'transaction', tx(), tx({ description: 'Hardware' }));
		const row = rowOf(op([edit], { by: 'Sam' }), ref);
		expect(row).toMatchObject({
			title: 'Hardware',
			amount: [{ commodity: { code: 'USD' }, quantity: '-80.00' }],
			tone: 'open',
			values: [{ name: 'Description', from: 'Weekly shop', value: 'Hardware' }],
			transaction: 'x'
		});
		expect(row.words).toBe('Edited');
		expect(actsText(row)).toMatch(/^by Sam, /);
		expect(rowOf(op([edit], { undoes: 7 }), ref)).toMatchObject({
			words: 'Edit undone',
			done: { who: { by: undefined } }
		});
	});

	it('shows what changed in an opening balance', () => {
		const card = (amount: string) => ({
			name: 'Card',
			opening_balances: [{ commodity_id: 'usd', date: '2026-01-01', amount }]
		});
		const edit = change('update', 'account', card('90.00'), card('100.00'));
		expect(rowOf(op([edit]), ref)).toMatchObject({
			noun: 'Account',
			words: 'Edited',
			values: [
				{
					name: 'Opening balance',
					from: '90.00 USD on Jan 1, 2026',
					value: '100.00 USD on Jan 1, 2026'
				}
			]
		});
	});

	it('mutes what was undone', () => {
		const edit = change('update', 'transaction', tx(), tx());
		const row = rowOf(op([edit], { undone: { at: '2026-03-14T13:00:00Z', by: 'Ana' } }), ref);
		expect(row.tone).toBe('off');
		expect(actsText(row)).toMatch(/; undone by Ana, /);
	});

	it('shows deletes of any kind', () => {
		expect(rowOf(op([change('delete', 'transaction', tx())]), ref)).toMatchObject({
			title: 'Weekly shop',
			tone: 'error',
			values: [
				{ name: 'Dated', value: 'Mar 14, 2026' },
				{ name: 'From', value: 'Sam · Card' },
				{ name: 'To', value: 'Grocer' }
			]
		});
		expect(rowOf(op([change('delete', 'category', { name: 'Food' })]), ref)).toMatchObject({
			title: 'Food',
			noun: 'Category'
		});
		expect(
			rowOf(op([change('delete', 'account', { name: 'Card', owner_id: 'sam' })]), ref).title
		).toBe('Sam · Card');
		expect(
			rowOf(op([change('delete', 'transaction', tx()), change('delete', 'transaction', tx())]), ref)
				.title
		).toBe('2 changes');
	});

	it('shows a deleted balance check with its reconciliation', () => {
		const check = change('delete', 'balance_check', {
			account_id: 'card',
			commodity_id: 'usd',
			date: '2026-03-14',
			amount: '1240.00'
		});
		const adjustment = change(
			'delete',
			'transaction',
			tx({
				description: 'Reconciliation',
				splits: [],
				adjustment: {
					type: 'reconciliation',
					account_id: 'card',
					commodity_id: 'usd',
					amount: '-0.05'
				}
			})
		);
		expect(rowOf(op([adjustment]), ref)).toMatchObject({
			amount: [{ commodity: { code: 'USD' }, quantity: '-0.05' }],
			values: [
				{ name: 'Dated', value: 'Mar 14, 2026' },
				{ name: 'Reconciliation', value: 'Sam · Card' }
			]
		});
		expect(rowOf(op([adjustment, check]), ref)).toMatchObject({
			title: 'Sam · Card',
			noun: 'Balance check',
			words: 'Deleted',
			amount: [{ commodity: { code: 'USD' }, quantity: '-0.05' }],
			values: [
				{ name: 'Dated', value: 'Mar 14, 2026' },
				{ name: 'Bank', value: '1,240.00 USD' },
				{ name: 'With', value: 'its reconciliation' }
			]
		});
		expect(rowOf(op([check]), ref)).toMatchObject({ title: 'Sam · Card', amount: [] });
	});

	it('shows a committed set and who started it', () => {
		const file = change(
			'delete',
			'staged_import',
			{ file_name: 'march.csv', committed: true },
			{ import_batch_id: 'b', added: 12 }
		);
		const uploaded = { by: 'Ana', via: 'Claude Code' };
		const row = rowOf(op([file], { by: 'Sam', uploaded }), ref);
		expect(row).toMatchObject({
			title: 'march.csv',
			noun: 'Staging',
			words: 'Committed',
			values: [
				{ name: 'Uploaded by', value: 'Claude Code for Ana', who: uploaded },
				{ name: 'Transactions', value: '12' }
			],
			batch: 'b'
		});
		expect(actsText(row)).toMatch(/^by Sam, /);
	});

	it("lists a committed set's other changes", () => {
		const set = change(
			'delete',
			'staged_import',
			{ title: 'Camping', committed: true },
			{ added: 0, changes: 1 }
		);
		const tag = change('create', 'tag', undefined, { name: 'camping' });
		expect(rowOf(op([tag, set], { uploaded: { by: 'Ana' } }), ref)).toMatchObject({
			title: 'Camping',
			values: [
				{ name: 'Started by', value: 'Ana' },
				{ name: 'Added', value: 'Tag camping' }
			],
			batch: undefined
		});
		const undid = change('update', 'staged_import', undefined, { title: 'Camping', undone: true });
		expect(rowOf(op([change('delete', 'tag', { name: 'camping' }), undid]), ref)).toMatchObject({
			title: 'Camping',
			words: 'Undone',
			values: []
		});
	});

	it('shows a removed import batch with its transactions', () => {
		const row = rowOf(
			op([
				change('delete', 'transaction', tx()),
				change('delete', 'import_batch', { label: 'March card' })
			]),
			ref
		);
		expect(row).toMatchObject({
			title: 'March card',
			noun: 'Import batch',
			values: [
				{ name: 'Transactions', value: '1' },
				{ name: 'Dated', value: 'Mar 14, 2026' }
			]
		});
		expect(row.words).toBe('Removed');
	});
	it('says a recurring one was added or deleted, and what it was matched to', () => {
		const gym = { name: 'Gym', kind: 'expense' };
		const moved = change('update', 'transaction', tx(), tx());
		expect(
			rowOf(op([change('create', 'recurring', undefined, gym), moved, moved]), ref)
		).toMatchObject({
			title: 'Gym',
			noun: 'Recurring',
			words: 'Added',
			values: [{ name: 'Matched', value: '2 transactions' }]
		});
		expect(rowOf(op([moved, change('delete', 'recurring', gym)]), ref)).toMatchObject({
			words: 'Deleted',
			values: [{ name: 'No longer matched', value: '1 transaction' }]
		});
	});
});
