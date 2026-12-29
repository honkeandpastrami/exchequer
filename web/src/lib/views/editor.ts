// The transaction editor: a draft the form binds to, converted to and from
// the API's shape. The server checks every ledger rule; the preview here only
// decides which fields to show, mirroring `ledger::transaction`.

import type { Schemas } from '../api/client';
import { sum } from '../money';
import { accountsByOwner, accountLabel } from '../names';
import type { Reference } from '../reference';

/** The select value meaning "someone outside the household". */
export const OUTSIDE = 'outside';
/** A category or purpose not chosen yet (a bank row's, while no one has). */
export const UNSET = '?';

/**
 * One side: an account ID, or `OUTSIDE` with one of your counterparties by
 * name, or the built-in Cash by ID (`builtin`), never by name; with neither,
 * someone outside, unknown who.
 */
export type LegDraft = { account: string; outside: string; builtin?: string };

export type SplitDraft = {
	from: LegDraft;
	to: LegDraft;
	commodity: string;
	quantity: string;
	/** The `to` side receives another commodity (a conversion). */
	converted: boolean;
	toCommodity: string;
	toQuantity: string;
	category: string;
	purpose: string;
	/** The recurring expense or income it pays; blank for none. */
	recurring: string;
	description: string;
	/** `YYYY-MM`, settlement payments only. */
	settles: string;
};

export type Draft = {
	date: string;
	description: string;
	notes: string;
	/** By name. */
	tags: string[];
	splits: SplitDraft[];
	/** Kept as they are: the editor doesn't change them. */
	externalRefs: Schemas['ExternalRef'][];
};

export type Preview = {
	kind: Schemas['Kind'] | null;
	/** Whether it takes a category, which must then be chosen if it takes a
	 * purpose too. */
	category: boolean;
	/** Whether it takes a purpose, which must then be chosen, and can pay
	 * something recurring. */
	purpose: boolean;
	settles: boolean;
};

const leg = (): LegDraft => ({ account: '', outside: '' });

const key = (name: string) => name.trim().toLowerCase();

/** Your own counterparties: the only ones known by name. */
export const ordinary = (ref: Reference) =>
	[...ref.counterparties.values()].filter((c) => !c.system);

/** The built-in Cash's ID. */
export const cashId = (ref: Reference) =>
	[...ref.counterparties.values()].find((c) => c.system === 'cash')?.id;

/** Your counterparties' IDs by name. */
const ordinaryIds = (ref: Reference) => new Map(ordinary(ref).map((c) => [key(c.name), c.id]));

/** A side for a counterparty by ID: a built-in one by ID, yours by name. */
export function outsideLeg(id: string | null | undefined, ref: Reference): LegDraft {
	const c = id ? ref.counterparties.get(id) : undefined;
	if (c?.system) return { account: OUTSIDE, outside: '', builtin: c.id };
	return { account: OUTSIDE, outside: c?.name ?? '' };
}

/** What `s`, of this kind, can pay: those of its direction and commodity,
 * and what it pays already, ended or not. */
export function recurringChoices(
	s: SplitDraft,
	kind: Preview['kind'],
	ref: Reference
): Schemas['RecurringState'][] {
	const commodity = kind === 'income' && s.converted ? s.toCommodity : s.commodity;
	return [...ref.recurring.values()]
		.filter(
			(r) =>
				r.id === s.recurring ||
				(r.kind === kind && r.commodity_id === commodity && r.standing !== 'ended')
		)
		.sort((a, b) => a.name.localeCompare(b.name));
}

/** What to send for an outside side: a counterparty's ID, or none for unknown. */
export function outsideId(l: LegDraft, ref: Reference): string | null {
	if (l.builtin) return l.builtin;
	return l.outside.trim() ? (ordinaryIds(ref).get(key(l.outside)) ?? null) : null;
}

export function blankSplit(commodity: string, like?: SplitDraft): SplitDraft {
	return {
		from: like ? { ...like.from } : leg(),
		to: like ? { ...like.to } : leg(),
		commodity: like?.commodity ?? commodity,
		quantity: '',
		converted: false,
		toCommodity: like?.commodity ?? commodity,
		toQuantity: '',
		category: like?.category ?? '',
		purpose: like?.purpose ?? '',
		recurring: '',
		description: '',
		settles: ''
	};
}

export function blankDraft(commodity: string, date: string): Draft {
	return {
		date,
		description: '',
		notes: '',
		tags: [],
		splits: [blankSplit(commodity)],
		externalRefs: []
	};
}

function legDraft(l: Schemas['Leg'], ref: Reference): LegDraft {
	if (l.account_id) return { account: l.account_id, outside: '' };
	return outsideLeg(l.counterparty_id, ref);
}

export function fromTransaction(tx: Schemas['Transaction'], ref: Reference): Draft {
	return {
		date: tx.date,
		description: tx.description,
		notes: tx.notes ?? '',
		tags: [...tx.tags],
		externalRefs: tx.external_refs,
		splits: tx.splits.map((s) => ({
			from: legDraft(s.from, ref),
			to: legDraft(s.to, ref),
			commodity: s.from.commodity_id,
			quantity: s.from.quantity,
			converted: s.from.commodity_id !== s.to.commodity_id,
			toCommodity: s.to.commodity_id,
			toQuantity: s.to.quantity,
			category: s.category_id ?? '',
			purpose: s.purpose_id ?? '',
			recurring: s.recurring_id ?? '',
			description: s.description ?? '',
			settles: s.settles ?? ''
		}))
	};
}

/** What the split would be, and which optional fields it can have. */
export function preview(s: SplitDraft, ref: Reference): Preview {
	const none: Preview = {
		kind: null,
		category: false,
		purpose: false,
		settles: false
	};
	const account = (l: LegDraft) =>
		l.account === OUTSIDE ? undefined : ref.accounts.get(l.account);
	// Outside with no name: outside the household, unknown who.
	const set = (l: LegDraft) => l.account === OUTSIDE || !!account(l);
	if (!set(s.from) || !set(s.to)) return none;
	const a = account(s.from);
	const b = account(s.to);
	const same = !s.converted || s.commodity === s.toCommodity;
	let kind: Schemas['Kind'];
	if (a && b) {
		if (same && a.id === b.id) return none;
		// Into or out of an investment or a loan: an expense or income.
		if (a.liquid !== b.liquid) kind = a.liquid ? 'expense' : 'income';
		else kind = same ? 'transfer' : 'conversion';
	} else if (a || b) kind = a ? 'expense' : 'income';
	else return none;
	const flow = kind === 'expense' || kind === 'income';
	return {
		kind,
		category: flow,
		purpose: flow && (!!a?.liquid || !!b?.liquid),
		settles: kind === 'transfer' && !!a && !!b && a.liquid && b.liquid && a.owner_id !== b.owner_id
	};
}

/** `1,234.50 ` → `1234.50`. */
export function cleanQuantity(q: string): string {
	return q.replace(/[,\s]/g, '');
}

/** What the splits send, per commodity, counting only the amounts already typed. */
export function splitTotals(splits: SplitDraft[]): { commodity: string; value: string }[] {
	const by = new Map<string, string[]>();
	for (const s of splits) {
		const q = cleanQuantity(s.quantity);
		if (/^\d+(\.\d+)?$/.test(q)) by.set(s.commodity, [...(by.get(s.commodity) ?? []), q]);
	}
	return [...by].map(([commodity, qs]) => ({ commodity, value: sum(qs) }));
}

function quantityProblem(q: string, commodity: string, ref: Reference): string | null {
	const c = ref.commodities.get(commodity);
	if (!c) return 'pick a commodity';
	const v = cleanQuantity(q);
	if (!/^\d+(\.\d+)?$/.test(v)) return `"${q}" isn't an amount`;
	if (/^[0.]+$/.test(v)) return 'the amount must be more than zero';
	const decimals = v.split('.')[1]?.length ?? 0;
	if (decimals > c.precision) return `${c.code} has ${c.precision} decimal places`;
	return null;
}

/** A quantity as a number reads it: `1,234.50` and `1234.5` are the same. */
const amount = (q: string) => {
	const v = cleanQuantity(q);
	return v.includes('.') ? v.replace(/0+$/, '').replace(/\.$/, '') : v;
};

/**
 * Whether a copy is another transaction than the one it was copied from: a
 * different date, description, sides, amount, currency, category, who it's
 * for, or number of splits. Notes and tags alone don't make it one.
 */
export function differsFrom(copy: Draft, original: Draft): boolean {
	if (copy.date !== original.date) return true;
	if (copy.description.trim() !== original.description.trim()) return true;
	if (copy.splits.length !== original.splits.length) return true;
	const side = (l: LegDraft) =>
		l.account === OUTSIDE ? `${OUTSIDE}:${l.builtin ?? ''}:${key(l.outside)}` : l.account;
	return copy.splits.some((s, i) => {
		const o = original.splits[i];
		return (
			side(s.from) !== side(o.from) ||
			side(s.to) !== side(o.to) ||
			s.commodity !== o.commodity ||
			amount(s.quantity) !== amount(o.quantity) ||
			s.converted !== o.converted ||
			(s.converted &&
				(s.toCommodity !== o.toCommodity || amount(s.toQuantity) !== amount(o.toQuantity))) ||
			s.category !== o.category ||
			s.purpose !== o.purpose
		);
	});
}

/**
 * Problems the form can point out before asking the server. `original`: the
 * transaction a new one was copied from, which it must differ from.
 */
export function problems(d: Draft, ref: Reference, original?: Draft): string[] {
	const out: string[] = [];
	if (original && !differsFrom(d, original))
		out.push('Change something first: this is the same as the original.');
	if (!/^\d{4}-\d{2}-\d{2}$/.test(d.date)) out.push('Pick a date.');
	if (!d.description.trim()) out.push('Add a description.');
	if (!d.splits.length) out.push('Add a split.');
	d.splits.forEach((s, i) => {
		const several = d.splits.length > 1;
		const n = several ? `Split ${i + 1}: ` : '';
		const p = preview(s, ref);
		const say = (m: string) => out.push(several ? n + m : m[0].toUpperCase() + m.slice(1));
		if (!p.kind) say('choose both sides, at least one of them your account.');
		const q = quantityProblem(s.quantity, s.commodity, ref);
		if (q) say(`${q}.`);
		if (s.converted) {
			const t = quantityProblem(s.toQuantity, s.toCommodity, ref);
			if (t) say(`received: ${t}.`);
		}
		if (p.purpose && (!s.category || s.category === UNSET)) say('choose a category.');
		if (p.purpose && (!s.purpose || s.purpose === UNSET)) say("choose who it's for.");
		if (p.settles && s.settles && !/^\d{4}-\d{2}$/.test(s.settles))
			say('the settled month is YYYY-MM.');
	});
	return out;
}

/** What an unknown outside side is called, as a tag. */
export const UNKNOWN = 'unknown';

/** Someone outside, unknown who. */
export const unknownLeg = (): LegDraft => ({ account: OUTSIDE, outside: '' });

/**
 * What a side shows that isn't a value, as a tag: a
 * built-in counterparty's name, or `UNKNOWN`; else nothing.
 */
export function legTag(l: LegDraft, ref: Reference): string | undefined {
	if (l.account !== OUTSIDE) return undefined;
	if (l.builtin) return ref.counterparties.get(l.builtin)?.name ?? UNKNOWN;
	return l.outside.trim() ? undefined : UNKNOWN;
}

/** A side as text to edit: an account's label or your counterparty's name;
 * blank if unchosen or a tag. */
export function legText(l: LegDraft, ref: Reference): string {
	if (l.account === OUTSIDE) return l.builtin ? '' : l.outside.trim();
	const a = ref.accounts.get(l.account);
	return a ? accountLabel(a, ref) : '';
}

/**
 * The side typed `text` means: an account by its label, else one of your
 * counterparties by name (a new one if none has it), blank for unchosen.
 * Text never means a built-in counterparty or unknown: those are chosen.
 */
export function legOf(text: string, ref: Reference): LegDraft {
	const t = key(text);
	if (!t) return { account: '', outside: '' };
	const a = [...ref.accounts.values()].find((a) => key(accountLabel(a, ref)) === t);
	if (a) return { account: a.id, outside: '' };
	return { account: OUTSIDE, outside: text.trim() };
}

export type SideChoice = { text: string; kind: 'account' | 'counterparty' };

/**
 * What a side's box offers for `query`: accounts (by owner), then
 * counterparties, matching anywhere in their name; `skip` (the bank's
 * account) and archived accounts left out.
 */
export function sideChoices(query: string, ref: Reference, skip?: string): SideChoice[] {
	const q = key(query);
	const hit = (t: string) => !q || t.toLowerCase().includes(q);
	const accounts: SideChoice[] = accountsByOwner(ref)
		.filter((a) => !a.archived && a.id !== skip)
		.map((a) => ({ text: accountLabel(a, ref), kind: 'account' as const }))
		.filter((c) => hit(c.text));
	const counterparties: SideChoice[] = ordinary(ref)
		.sort((a, b) => a.name.localeCompare(b.name))
		.map((c) => ({ text: c.name, kind: 'counterparty' as const }))
		.filter((c) => hit(c.text));
	return [...accounts, ...counterparties];
}

/** Counterparty names in the draft that don't exist yet. */
export function newCounterparties(d: Pick<Draft, 'splits'>, ref: Reference): string[] {
	const known = new Set(ordinary(ref).map((c) => key(c.name)));
	const names = new Map<string, string>();
	for (const s of d.splits)
		for (const l of [s.from, s.to])
			if (l.account === OUTSIDE && !l.builtin && l.outside.trim() && !known.has(key(l.outside)))
				// The first spelling wins.
				if (!names.has(key(l.outside))) names.set(key(l.outside), l.outside.trim());
	return [...names.values()];
}

/**
 * The request for `d`. Fields the split can't have are left out; counterparty
 * names must all exist in `ref` (create them first).
 */
export function toRequest(d: Draft, ref: Reference): Schemas['NewTransaction'] {
	const side = (l: LegDraft) => {
		if (l.account !== OUTSIDE) return { account_id: l.account };
		const id = outsideId(l, ref);
		return id ? { counterparty_id: id } : {};
	};
	return {
		date: d.date,
		description: d.description.trim(),
		notes: d.notes.trim() || null,
		tags: d.tags.map((t) => t.trim()).filter(Boolean),
		external_refs: d.externalRefs,
		splits: d.splits.map((s) => {
			const p = preview(s, ref);
			const quantity = cleanQuantity(s.quantity);
			return {
				from: { ...side(s.from), commodity_id: s.commodity, quantity },
				to: {
					...side(s.to),
					commodity_id: s.converted ? s.toCommodity : s.commodity,
					quantity: s.converted ? cleanQuantity(s.toQuantity) : quantity
				},
				category_id: p.category && s.category ? s.category : null,
				purpose_id: p.purpose && s.purpose ? s.purpose : null,
				recurring_id: p.purpose && s.recurring ? s.recurring : null,
				settles: p.settles && s.settles ? s.settles : null,
				description: s.description.trim() || null
			};
		})
	};
}

/** Whether a split is cash redeposited into one of your accounts, with its
 * category or who it's for still to choose: the last cash withdrawal's fill
 * them in ([`cashLabels`]). */
export function redepositsCash(s: SplitDraft, ref: Reference): boolean {
	const cash = cashId(ref);
	const unset = (v: string) => !v || v === UNSET;
	return (
		!!cash &&
		s.from.account === OUTSIDE &&
		s.from.builtin === cash &&
		!!ref.accounts.get(s.to.account) &&
		(unset(s.category) || unset(s.purpose))
	);
}

/** Who and what the newest cash withdrawal among `txs` (newest first) was
 * for, so a redeposit goes back the same way. */
export function cashLabels(
	txs: Schemas['Transaction'][],
	ref: Reference
): { category: string; purpose: string } | undefined {
	const cash = cashId(ref);
	for (const t of txs)
		for (const s of t.splits)
			if (cash && s.to.counterparty_id === cash && s.category_id && s.purpose_id)
				return { category: s.category_id, purpose: s.purpose_id };
	return undefined;
}
