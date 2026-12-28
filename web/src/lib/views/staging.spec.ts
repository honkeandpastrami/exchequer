import { describe, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import {
	agentMark,
	allRows,
	choiceName,
	commitLine,
	labelState,
	mergeRows,
	percent,
	rowKey,
	setName,
	sideOf,
	statementName,
	statusWords,
	unconfirmedQuestion
} from './staging';

const statement = (number_last4: string | null): Schemas['StagedStatement'] => ({
	position: 0,
	commodity_id: 'usd',
	number_last4,
	rows: { incomplete: 0, unconfirmed: 0, ready: 0, omitted: 0 },
	skipped: [],
	account_suggested: false,
	confirmed: false,
	state: 'ready'
});

const row = (more: Partial<Schemas['StagedRow']> = {}): Schemas['StagedRow'] => ({
	statement: 0,
	position: 1,
	date: '2026-09-01',
	amount: '-1.00',
	description: 'x',
	status: 'new',
	options: ['add', 'omit'],
	decided: false,
	confirmed: false,
	state: 'ready',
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

const suggestion = (label: Schemas['Label'], confidence: number): Schemas['LabelSuggestion'] => ({
	label,
	value: null,
	confidence,
	confident: confidence >= 900,
	reason: 'like before',
	suggester: { id: 's', kind: 'local', name: 'lexical-knn', version: '1', details: {} }
});

const readiness = (more: Partial<Schemas['Readiness']>): Schemas['Readiness'] => ({
	state: 'ready',
	rows: { incomplete: 0, unconfirmed: 0, ready: 0, omitted: 0 },
	changes: { incomplete: 0, unconfirmed: 0, ready: 0, omitted: 0 },
	no_account: 0,
	accounts_unconfirmed: 0,
	adds: 0,
	...more
});

describe('import review', () => {
	it('says what each choice adds', () => {
		expect(choiceName('new', 'add')).toBe('Add');
		expect(choiceName('duplicate', 'omit')).toBe('Omit');
		expect(choiceName('transfer_pair', 'add')).toBe('Add as one transfer');
		expect(choiceName('transfer_pair', 'add_separately')).toBe('Add separately');
	});

	it('names statements by their number', () => {
		expect(statementName(statement('6789'))).toBe('…6789');
		expect(statementName(statement(null))).toBe('No account number');
	});

	it('counts all rows, whatever their state', () => {
		expect(allRows({ incomplete: 2, unconfirmed: 1, ready: 0, omitted: 3 })).toBe(6);
	});

	it('says what Commit does, or why it can’t', () => {
		expect(commitLine(readiness({ no_account: 1 }))).toEqual({
			blocked: true,
			text: '1 statement has no account'
		});
		expect(
			commitLine(readiness({ rows: { incomplete: 2, unconfirmed: 0, ready: 0, omitted: 0 } }))
		).toEqual({ blocked: true, text: '2 rows incomplete' });
		expect(commitLine(readiness({ adds: 39 }))).toEqual({
			blocked: false,
			text: 'adds 39 transactions'
		});
	});

	it('counts the other changes in what Commit does', () => {
		const some = (n: Partial<Schemas['StateCounts']>) => ({
			incomplete: 0,
			unconfirmed: 0,
			ready: 0,
			omitted: 0,
			...n
		});
		const changes = some({ unconfirmed: 1, ready: 2, omitted: 4 });
		expect(commitLine(readiness({ changes })).text).toBe('makes 3 changes');
		expect(commitLine(readiness({ changes, rows: some({ ready: 1 }), adds: 1 })).text).toBe(
			'adds 1 transaction, makes 3 other changes'
		);
		expect(commitLine(readiness({ changes: some({ incomplete: 1 }) })).blocked).toBe(true);
		expect(commitLine(readiness({ state: 'incomplete' }))).toEqual({
			blocked: true,
			text: 'nothing staged'
		});
		expect(unconfirmedQuestion(readiness({ changes }))).toMatch(/^1 row is unconfirmed/);
	});

	it('names a set by its title, else its file', () => {
		expect(setName({ title: 'Camping', file_name: 'a.csv' })).toBe('Camping');
		expect(setName({ file_name: 'a.csv', format: 'csv' })).toBe('a.csv');
		expect(setName({ format: 'csv' })).toBe('CSV file');
	});

	it('asks before committing what’s unconfirmed', () => {
		expect(unconfirmedQuestion(readiness({}))).toBe('');
		expect(
			unconfirmedQuestion(
				readiness({
					rows: { incomplete: 0, unconfirmed: 4, ready: 0, omitted: 0 },
					accounts_unconfirmed: 1
				})
			)
		).toBe("4 rows and 1 statement are unconfirmed. They'll be committed as shown.");
		expect(
			unconfirmedQuestion(
				readiness({ rows: { incomplete: 0, unconfirmed: 1, ready: 0, omitted: 0 } })
			)
		).toBe("1 row is unconfirmed. It'll be committed as shown.");
	});

	it('tells your labels from suggested and missing ones', () => {
		const r = row({
			chosen: ['purpose'],
			suggestions: [suggestion('counterparty', 930), suggestion('category', 610)],
			missing: []
		});
		expect(labelState(r, 'purpose').kind).toBe('yours');
		expect(labelState(r, 'counterparty').kind).toBe('suggested');
		expect(labelState(r, 'category').kind).toBe('suggested');
		expect(labelState({ ...r, suggestions: [] }, 'counterparty').kind).toBe('missing');
		expect(labelState({ ...r, missing: ['category'] }, 'category').kind).toBe('missing');
		expect(percent(926)).toBe('93%');
	});
});

describe('the other side', () => {
	it('is an account for a transfer, else a counterparty, yours or suggested', () => {
		const r = row();
		expect(sideOf(r)).toBeUndefined();
		expect(sideOf({ ...r, transfer_account_id: 'card' })).toEqual({ account: 'card' });
		expect(sideOf({ ...r, chosen: ['counterparty'] })).toEqual({ counterparty: null });
		const suggested = (s: Partial<Schemas['LabelSuggestion']>) =>
			sideOf({
				...r,
				suggestions: [
					{
						label: 'counterparty',
						confidence: 950,
						confident: true,
						reason: 'x',
						suggester: { id: 's', kind: 'rule', name: 'rules', version: '1', details: {} },
						...s
					}
				]
			});
		expect(suggested({ value: 'store' })).toEqual({ counterparty: 'store' });
		expect(suggested({ transfer_account_id: 'card' })).toEqual({ account: 'card' });
	});
});

describe('statusWords', () => {
	it('says what a duplicate is of', () => {
		expect(statusWords(row({ status: 'duplicate', match_transaction_id: 't' }))).toBe(
			'Duplicate of'
		);
		expect(statusWords(row({ status: 'possible_duplicate', match_transaction_id: 't' }))).toBe(
			'Possible duplicate of'
		);
	});

	it('is the status alone when it is about nothing', () => {
		expect(statusWords(row({ status: 'new' }))).toBe('New');
		expect(statusWords(row({ status: 'duplicate' }))).toBe('Duplicate');
	});
});

describe('a row an agent works on', () => {
	const agent = { id: 'a', kind: 'agent' as const, name: 'Claude Code', version: '1', details: {} };

	it('marks only what the agent set', () => {
		const r = row({ chosen: ['category'], agent_edits: { agent, fields: ['category'] } });
		expect(agentMark(r, 'category')?.suggester.name).toBe('Claude Code');
		expect(agentMark(r, 'tags')).toBeUndefined();
		expect(agentMark(row(), 'category')).toBeUndefined();
	});

	it('replaces only the rows that changed, and holds the one being edited', () => {
		const before = [row({ position: 1 }), row({ position: 2 }), row({ position: 3 })];
		const fresh = [
			row({ position: 1 }),
			row({ position: 2, tags: ['a'] }),
			row({ position: 3, tags: ['b'] })
		];
		const { rows, held } = mergeRows(before, fresh, '0/3', rowKey);
		expect(rows[0]).toBe(before[0]);
		expect(rows[1]).toBe(fresh[1]);
		expect(rows[2]).toBe(before[2]);
		expect(held).toBe(fresh[2]);
		expect(mergeRows(before, fresh, null, rowKey)).toEqual({ rows: fresh, held: null });
	});
});
