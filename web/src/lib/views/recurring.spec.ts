import { describe, expect, it } from 'vitest';
import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import {
	byDue,
	cellOf,
	expected,
	markOf,
	newRecurring,
	otherThanExpected,
	periodsOf,
	priceChange,
	recurringDraft,
	recurringEdit,
	recurringProblems,
	type Item
} from './recurring';

type Due = Schemas['RecurringDue'];
const paid = (date: string, amount: string, was = amount): Due => ({
	date,
	expected: was,
	status: 'paid',
	payment: { transaction_id: `t-${date}`, date, amount }
});
const due = (date: string, amount: string, status: Due['status']): Due => ({
	date,
	expected: amount,
	status
});

const item = (more: Partial<Item> = {}): Item => ({
	id: 'gym',
	name: 'Gym',
	kind: 'expense',
	commodity_id: 'usd',
	amounts: [
		{ from: '2026-01-05', amount: '40.00' },
		{ from: '2026-02-05', amount: '45.00', paid: true }
	],
	rule: 'FREQ=MONTHLY',
	first_due: '2026-01-05',
	standing: 'current',
	dues: [
		paid('2026-01-05', '40.00'),
		paid('2026-02-05', '45.00', '40.00'),
		due('2026-03-05', '45.00', 'upcoming')
	],
	extra: [],
	...more
});

const ref = (items: Item[]): Reference => ({
	parties: new Map(),
	commodities: new Map([['usd', { id: 'usd', code: 'USD', kind: 'fiat', precision: 2 }]]),
	accounts: new Map(),
	counterparties: new Map(),
	categories: new Map(),
	tags: new Map(),
	recurring: new Map(items.map((i) => [i.id, i]))
});

describe('a recurring expense or income', () => {
	it('expects what is due next, and says when the price changed', () => {
		expect(expected(item())).toBe('45.00');
		// One that's late was expected at the price before.
		const late = [due('2026-03-05', '45.00', 'late'), due('2026-04-05', '50.00', 'upcoming')];
		expect(expected(item({ dues: late }))).toBe('50.00');
		expect(priceChange(item())).toEqual({ from: '40.00', to: '45.00', date: '2026-02-05' });
		expect(priceChange(item({ dues: [paid('2026-01-05', '40.00')] }))).toBeUndefined();
	});

	it('compares a row with the closest due date, whatever its sign or scale', () => {
		expect(otherThanExpected(item(), '2026-03-06', '-45')).toBeUndefined();
		expect(otherThanExpected(item(), '2026-03-06', '-47.50')).toBe('45.00');
		expect(otherThanExpected(item(), '2026-01-04', '-45.00')).toBe('40.00');
	});

	it('is marked only when it is late or over', () => {
		const said = (standing: Item['standing']) => markOf(item({ standing }))?.label;
		expect(said('current')).toBeUndefined();
		expect(said('late')).toBe('Late');
		expect(said('looks_ended')).toBe('Late');
		expect(said('ended')).toBe('Ended');
	});

	it('lists late ones first and ended ones last', () => {
		const at = (id: string, standing: Item['standing'], date: string) =>
			item({ id, standing, dues: [due(date, '1.00', 'upcoming')] });
		expect(
			byDue([
				at('over', 'ended', '2026-01-01'),
				at('next', 'current', '2026-03-09'),
				at('sooner', 'current', '2026-03-02'),
				at('late', 'late', '2026-02-01'),
				at('later', 'looks_ended', '2026-01-15')
			]).map((i) => i.id)
		).toEqual(['later', 'late', 'sooner', 'next', 'over']);
	});
});

describe('its form', () => {
	it('sends a new one whole, and an edit as what changed', () => {
		const d = recurringDraft(item(), 'usd');
		expect(newRecurring({ ...d, amount: '1,200.00' })).toMatchObject({
			name: 'Gym',
			amount: '1200.00',
			rule: 'FREQ=MONTHLY',
			match_past: true,
			ends: null
		});
		expect(recurringEdit(d, { ...d })).toEqual({});
		expect(recurringEdit(d, { ...d, repeats: 'every 2 weeks', ends: '2026-12-31' })).toEqual({
			rule: expect.stringMatching(/WEEKLY/) as string,
			ends: '2026-12-31'
		});
	});

	it('lists its amounts newest first, and sends them all once one changes', () => {
		const d = recurringDraft(item(), 'usd');
		expect(d.amounts?.map((a) => a.amount)).toEqual(['45.00', '40.00']);
		const [paid, first] = d.amounts!;
		const set = { from: '2026-04-01', amount: '1,050' };
		expect(recurringEdit(d, { ...d, amounts: [set, paid, first] })).toEqual({
			amounts: [first, paid, { ...set, amount: '1050' }]
		});
		// Edited, it's no longer what a payment changed.
		expect(recurringEdit(d, { ...d, amounts: [{ ...paid, amount: '44' }, first] })).toEqual({
			amounts: [first, { from: paid.from, amount: '44' }]
		});
		expect(recurringEdit(d, { ...d, amounts: [first] })).toEqual({ amounts: [first] });
	});

	it('points out what is missing', () => {
		expect(recurringDraft({}, 'usd').repeats).toBe('every month');
		expect(recurringProblems(recurringDraft({}, 'usd'))).toHaveLength(3);
		const d = recurringDraft(item(), 'usd');
		expect(recurringProblems(d)).toEqual([]);
		expect(recurringProblems({ ...d, repeats: 'often', ends: '2025-01-01' })).toHaveLength(2);
		expect(recurringProblems({ ...d, amounts: [] })).toHaveLength(1);
		expect(recurringProblems({ ...d, amounts: [{ from: '', amount: '0' }] })).toHaveLength(2);
	});
});

describe('the report', () => {
	const pay = item({ id: 'pay', kind: 'income' });
	const at = (recurring_id: string, start: string, d: Due) => ({ ...d, recurring_id, start });
	const report: Schemas['RecurringReport'] = {
		periods: [
			{
				start: '2026-02-01',
				commodity_id: 'usd',
				kind: 'income',
				expected: '900.00',
				paid: '900.00'
			},
			{
				start: '2026-02-01',
				commodity_id: 'usd',
				kind: 'expense',
				expected: '85.00',
				paid: '45.00'
			}
		],
		dues: [
			at('pay', '2026-02-01', paid('2026-02-01', '900.00')),
			at('gym', '2026-02-01', paid('2026-02-05', '45.00')),
			at('gym', '2026-02-01', due('2026-02-20', '40.00', 'upcoming')),
			at('gym', '2026-02-01', due('2026-02-10', '99.00', 'skipped'))
		]
	};

	it('leaves the income less everything paid and still due', () => {
		const [p] = periodsOf(report, 'usd', 'month', ref([item(), pay]), '2026-02-10');
		expect(p.expense).toEqual({ paid: '45.00', expected: '85.00', all: '85.00', known: false });
		expect(p.left).toBe('815.00');
	});

	it('knows what was paid once a period is over and imported', () => {
		const known = (today: string, dues = report.dues.slice(0, 2)) =>
			periodsOf({ ...report, dues }, 'usd', 'month', ref([item(), pay]), today)[0].expense.known;
		expect(known('2026-02-28')).toBe(false);
		expect(known('2026-03-01')).toBe(true);
		const waits = at('gym', '2026-02-01', due('2026-02-20', '40.00', 'unknown'));
		expect(known('2026-03-01', [waits])).toBe(false);
	});

	it('keeps the periods with nothing between others', () => {
		const p = report.periods[0];
		const starts = (a: string, b: string, by: 'month' | 'week') =>
			periodsOf(
				{
					dues: [],
					periods: [
						{ ...p, start: b },
						{ ...p, start: a }
					]
				},
				'usd',
				by,
				ref([]),
				'2027-03-01'
			).map((x) => x.start);
		expect(starts('2026-12-01', '2027-02-01', 'month')).toEqual([
			'2026-12-01',
			'2027-01-01',
			'2027-02-01'
		]);
		expect(starts('2026-12-28', '2027-01-11', 'week')).toEqual([
			'2026-12-28',
			'2027-01-04',
			'2027-01-11'
		]);
		expect(periodsOf({ dues: [], periods: [] }, 'usd', 'week', ref([]), '2027-03-01')).toEqual([]);
	});

	it('shows an item in a period as paid and not paid', () => {
		expect(cellOf(report.dues, 'pay', '2026-02-01')).toEqual({ paid: '900.00' });
		expect(cellOf(report.dues, 'pay', '2026-03-01')).toBeUndefined();
		expect(cellOf(report.dues.slice(2, 3), 'gym', '2026-02-01')).toEqual({
			status: 'upcoming',
			expected: '40.00'
		});
	});
});
