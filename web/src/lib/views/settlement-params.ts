// A month's settlement parameters: each person's
// stipend, pre-filled from what's in force.

import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import { cleanQuantity } from './editor';
import { SETTLEMENT_CODE, usd } from '../settlement-currency';

export type ParamsDraft = {
	/** Person ID → stipend as typed. */
	stipends: Record<string, string>;
};

const byName = (a: Schemas['Party'], b: Schemas['Party']) => a.name.localeCompare(b.name);

export const people = (ref: Reference) =>
	[...ref.parties.values()].filter((p) => p.kind === 'person').sort(byName);

/** Stipends are in USD. */
export const currency = usd;

/** The parameters in force for the month. */
export function draftFrom(s: Schemas['Settlement'], ref: Reference): ParamsDraft {
	const stipends = new Map(s.stipends.map((x) => [x.party_id, x.amount]));
	return {
		stipends: Object.fromEntries(people(ref).map((p) => [p.id, stipends.get(p.id) ?? '']))
	};
}

/** Problems the form can point out before asking the server. */
export function paramProblems(d: ParamsDraft, ref: Reference): string[] {
	const c = currency(ref);
	if (!c)
		return [
			`Settlement is in ${SETTLEMENT_CODE}: add the ${SETTLEMENT_CODE} commodity first (Setup → Commodities).`
		];
	const out: string[] = [];
	for (const p of people(ref)) {
		const typed = d.stipends[p.id] ?? '';
		const v = cleanQuantity(typed);
		if (!v) out.push(`Stipend for ${p.name} is missing (0 is fine).`);
		else if (!/^\d+(\.\d+)?$/.test(v))
			out.push(`Stipend for ${p.name}: "${typed}" isn't an amount.`);
		else if ((v.split('.')[1]?.length ?? 0) > c.precision)
			out.push(`Stipend for ${p.name}: ${c.code} has ${c.precision} decimal places.`);
	}
	return out;
}

export function toParams(d: ParamsDraft, ref: Reference): Schemas['SettlementParams'] {
	return {
		stipends: people(ref).map((p) => ({
			party_id: p.id,
			amount: cleanQuantity(d.stipends[p.id] ?? '')
		}))
	};
}

/**
 * Whether the draft differs from what's stored for the month itself.
 * Parameters carried forward from an earlier month count as not stored:
 * closing needs them set for the month.
 */
export function unsaved(d: ParamsDraft, s: Schemas['Settlement'], ref: Reference): boolean {
	if (s.params_from !== s.month) return true;
	const stored = draftFrom(s, ref).stipends;
	return Object.entries(d.stipends).some(([id, v]) => !sameAmount(v, stored[id] ?? ''));
}

/** "650", "650.0" and "650.00" are the same stipend. */
function sameAmount(a: string, b: string): boolean {
	const norm = (s: string) => {
		const v = cleanQuantity(s);
		if (!/^\d+(\.\d+)?$/.test(v)) return v;
		const [i = '', f = ''] = v.split('.');
		return `${i.replace(/^0+(?=\d)/, '')}.${f.replace(/0+$/, '')}`;
	};
	return norm(a) === norm(b);
}
