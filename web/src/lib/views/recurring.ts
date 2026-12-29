// Recurring expenses and income: how each one is said, what's next, what its
// form starts from and sends, and the report's figures.

import type { Schemas } from '../api/client';
import type { Tone } from '../components/Mark.svelte';
import { addDays, addMonths, dayName } from '../dates';
import { minus, negate, sign, sum } from '../money';
import type { Reference } from '../reference';
import { cleanQuantity } from './editor';

export type Item = Schemas['RecurringState'];
type Due = Schemas['RecurringDue'];
type Payment = Schemas['RecurringPayment'];
type Schedule = Pick<Schemas['Recurring'], 'every' | 'unit' | 'first_due'>;

export const recurringKinds: Record<Schemas['RecurringKind'], string> = {
	expense: 'Expense',
	income: 'Income'
};

const WEEKDAYS = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday'];

const nth = (n: number) => {
	const teen = n % 100 >= 11 && n % 100 <= 13;
	return `${n}${teen ? 'th' : (['th', 'st', 'nd', 'rd'][n % 10] ?? 'th')}`;
};

/** `Every month on the 1st`, `Every 2 weeks on Friday`. */
export function scheduleName({ every, unit, first_due }: Schedule): string {
	const each = every === 1 ? `Every ${unit}` : `Every ${every} ${unit}s`;
	const [y, m, d] = first_due.split('-').map((x) => parseInt(x, 10));
	if (unit === 'week') return `${each} on ${WEEKDAYS[new Date(Date.UTC(y, m - 1, d)).getUTCDay()]}`;
	if (unit === 'month') return `${each} on the ${nth(d)}`;
	if (unit === 'year') return `${each} on ${dayName(first_due).split(',')[0]}`;
	return each;
}

/** The due date to pay next: the first that's late, not imported yet or
 * upcoming after the last one paid. */
export const nextDue = (r: Pick<Item, 'dues'>): Due | undefined =>
	r.dues.find((d) => d.status !== 'paid' && d.status !== 'skipped');

/** What's expected from now on: its last due date listed is the one ahead. */
export const expected = (r: Item): string => r.dues.at(-1)?.expected ?? r.amount;

const days = (a: string, b: string) => Math.abs(Date.parse(a) - Date.parse(b));

/** What was expected of the due date closest to `date`. One that's only
 * staged has no due dates yet. */
export function expectedAt(r: Item, date: string): string {
	const near = [...(r.dues ?? [])].sort((a, b) => days(a.date, date) - days(b.date, date))[0];
	return near?.expected ?? r.amount;
}

/** What was expected of a row's amount when it isn't that, unsigned. */
export function otherThanExpected(
	r: Item | undefined,
	date: string,
	amount: string
): string | undefined {
	if (!r) return undefined;
	const was = expectedAt(r, date);
	const paid = sign(amount) < 0 ? negate(amount) : amount;
	return sign(minus(was, paid)) === 0 ? undefined : was;
}

export const payments = (r: Item): Payment[] =>
	r.dues.flatMap((d) => (d.payment ? [d.payment] : []));

/** The last time its price changed, of the payments listed. */
export function priceChange(r: Item): { from: string; to: string; date: string } | undefined {
	const paid = payments(r);
	for (let i = paid.length - 1; i > 0; i--)
		if (sign(minus(paid[i].amount, paid[i - 1].amount)) !== 0)
			return { from: paid[i - 1].amount, to: paid[i].amount, date: paid[i].date };
	return undefined;
}

/** Its state as a row's status says it. */
export function standingOf(r: Item): { tone: Tone; state: string; words: string } {
	const next = nextDue(r);
	const on = next ? dayName(next.date) : '';
	if (r.standing === 'ended')
		return {
			tone: 'off',
			state: 'Ended',
			words: r.ends ? `Ended ${dayName(r.ends)}` : 'Ended'
		};
	if (r.standing === 'looks_ended') {
		const last = payments(r).at(-1);
		const since = last ? `last paid ${dayName(last.date)}` : 'never paid';
		return { tone: 'warning', state: 'Looks ended', words: `Looks ended, ${since}` };
	}
	if (r.standing === 'late') return { tone: 'error', state: 'Late', words: `Late, due ${on}` };
	if (next?.status === 'unknown')
		return { tone: 'open', state: 'Not imported yet', words: `Due ${on}, not imported yet` };
	return { tone: 'ok', state: 'On time', words: next ? `Next due ${on}` : 'Nothing due' };
}

const order: Schemas['RecurringStanding'][] = ['late', 'current', 'looks_ended', 'ended'];

/** Late ones first, then by what's due next; those over last. */
export const byDue = (items: Item[]): Item[] =>
	[...items].sort(
		(a, b) =>
			order.indexOf(a.standing) - order.indexOf(b.standing) ||
			(nextDue(a)?.date ?? '').localeCompare(nextDue(b)?.date ?? '') ||
			a.name.localeCompare(b.name)
	);

// ------------------------------------------------------------- Its form ----

export type RecurringDraft = {
	name: string;
	kind: Schemas['RecurringKind'];
	amount: string;
	commodity: string;
	every: string;
	unit: Schemas['RecurringUnit'];
	firstDue: string;
	ends: string;
	counterparty: string;
	category: string;
	purpose: string;
	/** A new one: also match what paid it before. */
	matchPast: boolean;
};

const str = (v: unknown) => (typeof v === 'string' ? v : '');

/** The form of one as stored, drafted from a transaction or staged; blank
 * without. */
export function recurringDraft(s: Record<string, unknown>, commodity: string): RecurringDraft {
	return {
		name: str(s.name),
		kind: s.kind === 'income' ? 'income' : 'expense',
		amount: str(s.amount),
		commodity: str(s.commodity_id) || commodity,
		every: String(s.every ?? 1),
		unit: (s.unit as Schemas['RecurringUnit'] | undefined) ?? 'month',
		firstDue: str(s.first_due),
		ends: str(s.ends),
		counterparty: str(s.counterparty_id),
		category: str(s.category_id),
		purpose: str(s.purpose_id),
		matchPast: s.match_past !== false
	};
}

export function recurringProblems(d: RecurringDraft): string[] {
	const out: string[] = [];
	if (!d.name.trim()) out.push('Add a name.');
	const amount = cleanQuantity(d.amount);
	if (!/^\d+(\.\d+)?$/.test(amount) || /^[0.]+$/.test(amount)) out.push('Add an amount.');
	if (!/^[1-9]\d*$/.test(d.every.trim())) out.push('Add how often it repeats.');
	if (!d.firstDue) out.push('Pick when it is first due.');
	if (d.firstDue && d.ends && d.ends < d.firstDue) out.push('It ends before it is first due.');
	return out;
}

/** What the form sends for a new one. */
export const newRecurring = (d: RecurringDraft): Schemas['NewRecurring'] => ({
	kind: d.kind,
	commodity_id: d.commodity,
	match_past: d.matchPast,
	...fields(d)
});

const fields = (d: RecurringDraft) => ({
	name: d.name.trim(),
	amount: cleanQuantity(d.amount),
	every: parseInt(d.every, 10),
	unit: d.unit,
	first_due: d.firstDue,
	ends: d.ends || null,
	counterparty_id: d.counterparty || null,
	category_id: d.category || null,
	purpose_id: d.purpose || null
});

/** Only what changed: an amount sent is what's expected from today on. */
export function recurringEdit(before: RecurringDraft, d: RecurringDraft): Schemas['RecurringEdit'] {
	const was = fields(before);
	return Object.fromEntries(
		Object.entries(fields(d)).filter(([k, v]) => v !== was[k as keyof typeof was])
	);
}

// ------------------------------------------------------------- Report ----

/** One period's income or expenses: paid for something recurring, still to
 * be, and all the other. */
export type Flow = { paid: string; due: string; expected: string; other: string };
export type Period = { start: string; income: Flow; expense: Flow; left: string };

const open = (d: Pick<Due, 'status'>) => d.status !== 'paid' && d.status !== 'skipped';

/** Every period from the first with anything to the last: `starts` with the
 * empty ones between them. */
function everyPeriod(starts: string[], bucket: 'month' | 'week'): string[] {
	const last = starts.at(-1) ?? '';
	const next = (s: string) =>
		bucket === 'week' ? addDays(s, 7) : `${addMonths(s.slice(0, 7), 1)}-01`;
	const out: string[] = [];
	for (let s = starts[0]; s && s <= last; s = next(s)) out.push(s);
	return out;
}

/** The report by period, oldest first, in one commodity. What's left is all
 * the income less all the expenses, counting what's still due. */
export function periodsOf(
	report: Schemas['RecurringReport'],
	commodity: string,
	bucket: 'month' | 'week',
	ref: Reference
): Period[] {
	const none = `0.${'0'.repeat(ref.commodities.get(commodity)?.precision ?? 2)}`.replace(/\.$/, '');
	const starts = [...new Set(report.periods.map((p) => p.start))].sort();
	return everyPeriod(starts, bucket).map((start) => {
		const flow = (kind: Schemas['RecurringKind']): Flow => {
			const p = report.periods.find(
				(p) => p.start === start && p.kind === kind && p.commodity_id === commodity
			);
			const due = report.dues.filter((d) => {
				const item = ref.recurring.get(d.recurring_id);
				return (
					d.start === start && open(d) && item?.kind === kind && item.commodity_id === commodity
				);
			});
			return {
				paid: p?.recurring ?? none,
				due: sum([none, ...due.map((d) => d.expected)]),
				expected: p?.expected ?? none,
				other: p?.other ?? none
			};
		};
		const [income, expense] = [flow('income'), flow('expense')];
		const all = (f: Flow) => sum([f.paid, f.due, f.other]);
		return { start, income, expense, left: minus(all(income), all(expense)) };
	});
}

export type Cell = { paid?: string; expected?: string; status?: Due['status'] };

/** An item's dues in a period as one figure: what was paid, and what wasn't
 * and why. */
export function cellOf(
	dues: Schemas['RecurringReportDue'][],
	item: string,
	start: string
): Cell | undefined {
	const mine = dues.filter((d) => d.recurring_id === item && d.start === start);
	if (!mine.length) return undefined;
	const paid = mine.flatMap((d) => (d.payment ? [d.payment.amount] : []));
	const unpaid = mine.filter((d) => !d.payment);
	const worst = (['late', 'unknown', 'upcoming', 'skipped'] as const).find((s) =>
		unpaid.some((d) => d.status === s)
	);
	return {
		...(paid.length ? { paid: sum(paid) } : {}),
		...(worst ? { status: worst, expected: sum(unpaid.map((d) => d.expected)) } : {})
	};
}

export const dueMarks: Record<Due['status'], { tone: Tone; label: string }> = {
	paid: { tone: 'ok', label: 'Paid' },
	upcoming: { tone: 'open', label: 'Expected' },
	unknown: { tone: 'open', label: 'Not imported yet' },
	late: { tone: 'error', label: 'Late' },
	skipped: { tone: 'off', label: 'Skipped' }
};
