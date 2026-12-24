import { describe, expect, it } from 'vitest';
import type { Reference } from '../reference';
import { openingBalances, openingDrafts, openingIssues } from './opening-balances';

const ref = {
	commodities: new Map([
		['usd', { id: 'usd', code: 'USD', precision: 2 }],
		['eur', { id: 'eur', code: 'EUR', precision: 2 }]
	])
} as unknown as Reference;
const line = (amount: string, commodity = 'usd', date = '2026-01-01') => ({
	amount,
	commodity,
	date
});

describe('opening balances', () => {
	it('starts with an empty line, which is none', () => {
		const drafts = openingDrafts([], 'usd');
		expect(drafts).toEqual([{ amount: '', commodity: 'usd', date: '' }]);
		expect(openingIssues(drafts, ref)).toEqual([]);
		expect(openingBalances(drafts)).toEqual([]);
	});

	it('sends what was typed, cleaned, and round-trips', () => {
		const sent = openingBalances([line('1,234.50'), line('-3', 'eur'), line(' ')]);
		expect(sent).toEqual([
			{ amount: '1234.50', commodity_id: 'usd', date: '2026-01-01' },
			{ amount: '-3', commodity_id: 'eur', date: '2026-01-01' }
		]);
		expect(openingBalances(openingDrafts(sent, 'usd'))).toEqual(sent);
	});

	it.each([
		[[line('abc')], `"abc" isn't an amount`],
		[[line('0.00')], 'leave the amount empty for none'],
		[[line('1.234')], 'USD has 2 decimal places'],
		[[line('1'), line('2')], 'USD has two'],
		[[line('1', 'usd', '')], 'pick its date']
	])('points out %j', (drafts, why) => {
		const [issue, ...more] = openingIssues(drafts, ref);
		expect(issue).toContain(why);
		expect(more).toEqual([]);
	});
});
