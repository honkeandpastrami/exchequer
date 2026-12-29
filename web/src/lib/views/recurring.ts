// Recurring expenses and income: how each one is said, what's next, what its
// form starts from and sends, and the report's figures.

import type { Schemas } from '../api/client';
import type { Tone } from '../components/Mark.svelte';
import { addDays, addMonths } from '../dates';
import { minus, negate, sign, sum } from '../money';
import type { Reference } from '../reference';
import { cleanQuantity } from './editor';
import { ruleOf, textOf } from './repeats';
import { bucketEnd } from './reports';

export type Item = Schemas['RecurringState'];
type Due = Schemas['RecurringDue'];
type Payment = Schemas['RecurringPayment'];

export const recurringKinds: Record<Schemas['RecurringKind'], string> = {
	expense: 'Expense',
	income: 'Income'
};

/** The due date to pay next: the first that's late, not imported yet or
 * upcoming after the last one paid. */
export const nextDue = (r: Pick<Item, 'dues'>): Due | undefined =>
	r.dues.find((d) => d.status !== 'paid' && d.status !== 'skipped');

/** Its last amount. One that's only staged has a single one. */
const latest = (r: Item): string =>
	r.amounts?.at(-1)?.amount ?? (r as unknown as Schemas['NewRecurring']).amount;

/** What's expected from now on: its last due date listed is the one ahead. */
export const expected = (r: Item): string => r.dues.at(-1)?.expected ?? latest(r);

const days = (a: string, b: string) => Math.abs(Date.parse(a) - Date.parse(b));

/** What was expected of the due date closest to `date`. One that's only
 * staged has no due dates yet. */
export function expectedAt(r: Item, date: string): string {
	const near = [...(r.dues ?? [])].sort((a, b) => days(a.date, date) - days(b.date, date))[0];
	return near?.expected ?? latest(r);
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

/** What its row is marked as, when it isn't simply due next. */
export function markOf(r: Item): { tone: Tone; label: string } | undefined {
	if (r.standing === 'ended') return { tone: 'off', label: 'Ended' };
	return r.standing === 'current' ? undefined : { tone: 'error', label: 'Late' };
}

const rank = (r: Item) => ({ late: 0, looks_ended: 0, current: 1, ended: 2 })[r.standing];

/** Late ones first, then by what's due next; ended ones last. */
export const byDue = (items: Item[]): Item[] =>
	[...items].sort(
		(a, b) =>
			rank(a) - rank(b) ||
			(nextDue(a)?.date ?? '').localeCompare(nextDue(b)?.date ?? '') ||
			a.name.localeCompare(b.name)
	);

// ------------------------------------------------------------- Its form ----

export type RecurringDraft = {
	name: string;
	kind: Schemas['RecurringKind'];
	/** A new one's. */
	amount: string;
	/** An existing one's, newest first. */
	amounts?: Schemas['RecurringAmount'][];
	commodity: string;
	firstDue: string;
	/** As `ruleOf` reads it. */
	repeats: string;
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
		...(Array.isArray(s.amounts)
			? { amounts: (s.amounts as Schemas['RecurringAmount'][]).map((a) => ({ ...a })).reverse() }
			: {}),
		firstDue: str(s.first_due),
		repeats: textOf(str(s.rule) || 'FREQ=MONTHLY'),
		ends: str(s.ends),
		counterparty: str(s.counterparty_id),
		category: str(s.category_id),
		purpose: str(s.purpose_id),
		matchPast: s.match_past !== false
	};
}

/** What `Repeats` says when it can't be read. */
export const UNREAD = 'Repeats is not clear: try “every 2 months on the first Friday”.';

const positive = (v: string) => {
	const amount = cleanQuantity(v);
	return /^\d+(\.\d+)?$/.test(amount) && !/^[0.]+$/.test(amount);
};

export function recurringProblems(d: RecurringDraft): string[] {
	const out: string[] = [];
	if (!d.name.trim()) out.push('Add a name.');
	const amounts = d.amounts ? d.amounts.map((a) => a.amount) : [d.amount];
	if (!amounts.length || !amounts.every(positive)) out.push('Add an amount.');
	if (d.amounts?.some((a) => !a.from)) out.push('Pick when each amount starts.');
	if (!d.firstDue) out.push('Pick when it is first due.');
	if (!ruleOf(d.repeats)) out.push(UNREAD);
	if (d.firstDue && d.ends && d.ends < d.firstDue) out.push('It ends before it is first due.');
	return out;
}

/** What the form sends for a new one. */
export const newRecurring = (d: RecurringDraft): Schemas['NewRecurring'] => ({
	kind: d.kind,
	commodity_id: d.commodity,
	match_past: d.matchPast,
	amount: cleanQuantity(d.amount),
	...fields(d)
});

const fields = (d: RecurringDraft) => ({
	name: d.name.trim(),
	rule: ruleOf(d.repeats) ?? '',
	first_due: d.firstDue,
	ends: d.ends || null,
	counterparty_id: d.counterparty || null,
	category_id: d.category || null,
	purpose_id: d.purpose || null
});

const amountsOf = (d: RecurringDraft) =>
	d.amounts?.map((a) => ({ ...a, amount: cleanQuantity(a.amount) })).reverse();

/** Only what changed. Amounts go all together: one a payment changed is that
 * payment's no more once it's edited. */
export function recurringEdit(before: RecurringDraft, d: RecurringDraft): Schemas['RecurringEdit'] {
	const was = fields(before);
	const old = amountsOf(before) ?? [];
	const same = (a: Schemas['RecurringAmount'], b: Schemas['RecurringAmount']) =>
		a.from === b.from && a.amount === b.amount;
	const amounts = amountsOf(d)?.map(
		(a) => old.find((b) => same(a, b)) ?? { from: a.from, amount: a.amount }
	);
	return {
		...Object.fromEntries(
			Object.entries(fields(d)).filter(([k, v]) => v !== was[k as keyof typeof was])
		),
		...(amounts && JSON.stringify(amounts) !== JSON.stringify(old) ? { amounts } : {})
	};
}

// ------------------------------------------------------------- Report ----

/** One period's recurring income or expenses. */
export type Flow = {
	paid: string;
	expected: string;
	/** Paid, and what's still due. */
	all: string;
	/** Whether what was paid is known: it's over, and nothing due by then waits
	 * for an import. */
	known: boolean;
};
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

/** The report by period, oldest first, in one commodity. What's left is the
 * income less the expenses, counting what's still due. */
export function periodsOf(
	report: Schemas['RecurringReport'],
	commodity: string,
	bucket: 'month' | 'week',
	ref: Reference,
	today: string
): Period[] {
	const none = `0.${'0'.repeat(ref.commodities.get(commodity)?.precision ?? 2)}`.replace(/\.$/, '');
	const starts = [...new Set(report.periods.map((p) => p.start))].sort();
	return everyPeriod(starts, bucket).map((start) => {
		const flow = (kind: Schemas['RecurringKind']): Flow => {
			const p = report.periods.find(
				(p) => p.start === start && p.kind === kind && p.commodity_id === commodity
			);
			const unpaid = report.dues.filter((d) => {
				const item = ref.recurring.get(d.recurring_id);
				return open(d) && item?.kind === kind && item.commodity_id === commodity;
			});
			const due = unpaid.filter((d) => d.start === start);
			const waits = unpaid.some((d) => d.status === 'unknown' && d.start <= start);
			const paid = p?.paid ?? none;
			return {
				paid,
				expected: p?.expected ?? none,
				all: sum([paid, ...due.map((d) => d.expected)]),
				known: bucketEnd(start, bucket, today) < today && !waits
			};
		};
		const [income, expense] = [flow('income'), flow('expense')];
		return { start, income, expense, left: minus(income.all, expense.all) };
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
	unknown: { tone: 'open', label: 'Expected' },
	late: { tone: 'error', label: 'Late' },
	skipped: { tone: 'off', label: 'Skipped' }
};
