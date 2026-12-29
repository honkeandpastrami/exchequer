// Staging: what matching found for each staged row
// (its label), what committing does with it (its choice), and what it needs
// (its state, shown as its colour).

import type { Schemas } from '../api/client';
import type { Tone } from '../components/Mark.svelte';

type Status = Schemas['RowStatus'];
type Decision = Schemas['Decision'];
type State = Schemas['ReviewState'];

/** A row's label in words. */
export const statuses: Record<Status, string> = {
	new: 'New',
	duplicate: 'Duplicate',
	possible_duplicate: 'Possible duplicate',
	transfer_pair: 'Transfer pair',
	no_account: 'No account'
};

/** A row's status as the start of its sentence, when it's about something:
 * "Duplicate of" a transaction, "Transfer pair with" an account. */
export function statusWords(row: Schemas['StagedRow']): string {
	const words = statuses[row.status];
	const duplicate = row.status === 'duplicate' || row.status === 'possible_duplicate';
	if (duplicate && row.match_transaction_id) return `${words} of`;
	if (row.status === 'transfer_pair' && row.transfer_pair) return `${words} with`;
	return words;
}

/** A choice in words: a transfer pair's `add` is one transfer. */
export function choiceName(status: Status, d: Decision): string {
	if (d === 'add') return status === 'transfer_pair' ? 'Add as one transfer' : 'Add';
	return d === 'add_separately' ? 'Add separately' : 'Omit';
}

/** A state's mark and word. */
export const states: Record<State, { tone: Tone; label: string }> = {
	incomplete: { tone: 'error', label: 'Incomplete' },
	unconfirmed: { tone: 'warning', label: 'Unconfirmed' },
	ready: { tone: 'ok', label: 'Ready' },
	omitted: { tone: 'off', label: 'Omitted' }
};

/** The states in display order. */
export const stateOrder: State[] = ['incomplete', 'unconfirmed', 'ready', 'omitted'];

/** Every row, whatever its state. */
export const allRows = (rows: Schemas['StateCounts']) =>
	stateOrder.reduce((n, s) => n + rows[s], 0);

/** Two counts as one: a set's bank rows and its other changes. */
export const together = (
	a: Schemas['StateCounts'],
	b: Schemas['StateCounts']
): Schemas['StateCounts'] => ({
	incomplete: a.incomplete + b.incomplete,
	unconfirmed: a.unconfirmed + b.unconfirmed,
	ready: a.ready + b.ready,
	omitted: a.omitted + b.omitted
});

/** What a set is called: its title, or its file's name. */
export const setName = (s: {
	title?: string | null;
	file_name?: string | null;
	format?: string | null;
}): string => s.title ?? s.file_name ?? (s.format ? `${s.format.toUpperCase()} file` : 'A file');

/** `…6789`, or what to call a statement without a number. */
export function statementName(s: Schemas['StagedStatement']): string {
	return s.number_last4 ? `…${s.number_last4}` : 'No account number';
}

const several = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;

/** What Commit says it will do, or why it can't yet. */
export function commitLine(r: Schemas['Readiness']): { blocked: boolean; text: string } {
	if (r.no_account)
		return {
			blocked: true,
			text: several(r.no_account, 'statement has no account', 'statements have no account')
		};
	const incomplete = r.rows.incomplete + r.changes.incomplete;
	if (incomplete)
		return { blocked: true, text: several(incomplete, 'row', 'rows') + ' incomplete' };
	const made = allRows(r.changes) - r.changes.omitted;
	const adds = `adds ${several(r.adds, 'transaction', 'transactions')}`;
	const makes = `makes ${several(made, 'change', 'changes')}`;
	if (r.state === 'incomplete') return { blocked: true, text: 'nothing staged' };
	if (!made) return { blocked: false, text: adds };
	if (!allRows(r.rows)) return { blocked: false, text: makes };
	return { blocked: false, text: `${adds}, ${makes.replace('change', 'other change')}` };
}

/** What committing with anything unconfirmed asks first; nothing if there's
 * none. */
export function unconfirmedQuestion(r: Schemas['Readiness']): string {
	const rows = r.rows.unconfirmed + r.changes.unconfirmed;
	const accounts = r.accounts_unconfirmed;
	if (!rows && !accounts) return '';
	const what = [
		rows && several(rows, 'row', 'rows'),
		accounts && several(accounts, 'statement', 'statements')
	]
		.filter(Boolean)
		.join(' and ');
	const one = rows + accounts === 1;
	return `${what} ${one ? 'is' : 'are'} unconfirmed. ${one ? "It'll" : "They'll"} be committed as shown.`;
}

/** A row's key, unique in its import. */
export const rowKey = (r: { statement: number; position: number }) =>
	`${r.statement}/${r.position}`;

// ------------------------------------------------------- Suggestions ----
// A label is yours, a suggestion's (committed as
// shown; its badge says how sure), or missing.

type Label = Schemas['Label'];
type Suggestion = Schemas['LabelSuggestion'];

/** In display order. */
export const labelNames: Record<Label, string> = {
	counterparty: 'To',
	category: 'Category',
	purpose: 'For',
	recurring: 'Recurring'
};

export const sourceNames: Record<Schemas['SuggesterKind'], string> = {
	rule: 'Rule',
	local: 'Local AI',
	remote: 'Remote AI',
	match: 'Matching',
	agent: 'MCP'
};

export type LabelState =
	{ kind: 'yours' } | { kind: 'suggested'; suggestion: Suggestion } | { kind: 'missing' };

export function labelState(row: Schemas['StagedRow'], label: Label): LabelState {
	if (row.chosen.includes(label)) return { kind: 'yours' };
	if (row.missing.includes(label)) return { kind: 'missing' };
	const suggestion = row.suggestions.find((s) => s.label === label);
	return suggestion ? { kind: 'suggested', suggestion } : { kind: 'missing' };
}

/** A per-mille confidence as a whole percentage. */
export const percent = (perMille: number) => `${Math.round(perMille / 10)}%`;

/** Who made a suggestion, exactly: an agent goes by its own name. */
export const suggesterName = (s: Schemas['Suggester']) =>
	s.kind === 'agent' ? s.name : `${sourceNames[s.kind]}: ${s.name} ${s.version}`;

/**
 * The other side of a row, as shown: one of your accounts (a transfer), a
 * counterparty, none, or `undefined` while missing. Yours, else a
 * suggestion's.
 */
export type Side = { account: string } | { counterparty: string | null } | undefined;

export function sideOf(row: Schemas['StagedRow']): Side {
	if (row.transfer_account_id) return { account: row.transfer_account_id };
	const st = labelState(row, 'counterparty');
	if (st.kind === 'yours') return { counterparty: row.counterparty_id ?? null };
	if (st.kind === 'missing') return undefined;
	return suggestedSide(st.suggestion);
}

export function suggestedSide(s: Suggestion): Side {
	return s.transfer_account_id
		? { account: s.transfer_account_id }
		: { counterparty: s.value ?? null };
}

/** The mark on a field an agent set, that no person has set since. */
export function agentMark(
	row: Schemas['StagedRow'],
	field: Schemas['RowField']
): Schemas['AccountSuggestion'] | undefined {
	const by = row.agent_edits;
	if (!by?.fields.includes(field)) return undefined;
	return {
		account_id: '',
		suggester: by.agent,
		confidence: 0,
		confident: true,
		reason: 'set this'
	};
}

// ------------------------------------------------------------- Live ----

export const same = (a: unknown, b: unknown) => JSON.stringify(a) === JSON.stringify(b);

/**
 * The rows as just read, keeping each one on screen that didn't change, so
 * only what did is drawn again. The row being edited (`open`) stays as it was;
 * `held` is what it became.
 */
export function mergeRows<R>(
	before: R[],
	fresh: R[],
	open: string | null,
	key: (r: R) => string
): { rows: R[]; held: R | null } {
	const old = new Map(before.map((r) => [key(r), r]));
	let held: R | null = null;
	const rows = fresh.map((r) => {
		const was = old.get(key(r));
		if (!was || same(was, r)) return was ?? r;
		if (key(r) !== open) return r;
		held = r;
		return was;
	});
	return { rows, held };
}
