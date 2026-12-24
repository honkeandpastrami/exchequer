// An account's opening balances as its form edits them (docs/ux.md §7): one
// line per commodity, and a line with no amount is none.

import type { Schemas } from '../api/client';
import type { Reference } from '../reference';
import { cleanQuantity } from './editor';

export type OpeningDraft = { amount: string; commodity: string; date: string };

/** The form's lines: the account's, or an empty one to fill in. */
export function openingDrafts(
	list: Schemas['OpeningBalance'][],
	commodity: string
): OpeningDraft[] {
	if (!list.length) return [{ amount: '', commodity, date: '' }];
	return list.map((o) => ({ amount: o.amount, commodity: o.commodity_id, date: o.date }));
}

const filled = (drafts: OpeningDraft[]) => drafts.filter((d) => cleanQuantity(d.amount));

/** What to fix before saving, in words. */
export function openingIssues(drafts: OpeningDraft[], ref: Reference): string[] {
	const lines = filled(drafts);
	const out = lines.flatMap((d, i) => {
		const c = ref.commodities.get(d.commodity);
		const v = cleanQuantity(d.amount);
		if (!c) return ['Opening balance: pick a commodity'];
		if (!/^-?\d+(\.\d+)?$/.test(v)) return [`Opening balance: "${d.amount}" isn't an amount`];
		if (/^-?[0.]+$/.test(v)) return ['Opening balance: leave the amount empty for none'];
		if ((v.split('.')[1]?.length ?? 0) > c.precision)
			return [`Opening balance: ${c.code} has ${c.precision} decimal places`];
		if (lines.findIndex((x) => x.commodity === d.commodity) < i)
			return [`Opening balance: one per commodity, and ${c.code} has two`];
		if (!d.date) return ['Opening balance: pick its date'];
		return [];
	});
	return [...new Set(out)];
}

/** The lines as the API takes them. */
export const openingBalances = (drafts: OpeningDraft[]): Schemas['OpeningBalance'][] =>
	filled(drafts).map((d) => ({
		amount: cleanQuantity(d.amount),
		commodity_id: d.commodity,
		date: d.date
	}));
