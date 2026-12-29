// The settlement pages: what each party settles with the household, month by
// month. Positive amounts go from the party to the household.

import type { Schemas } from '../api/client';
import { partyKinds, rank } from '../labels';
import Big from 'big.js';

type PartyStatement = Schemas['PartyStatement'];

/**
 * Where a month stands for one party.
 * - `open`: not closed yet.
 * - `settled`: closed, nothing outstanding.
 * - `paying-down`: closed, owing less than was carried in (a past
 *   difference being paid down).
 * - `difference`: closed, with a new difference to look at.
 */
export type Status = 'open' | 'settled' | 'paying-down' | 'difference';

export function status(s: PartyStatement, closed: boolean): Status {
	if (!closed) return 'open';
	const outstanding = new Big(s.outstanding).abs();
	if (outstanding.eq(0)) return 'settled';
	return outstanding.lt(new Big(s.carried).abs()) ? 'paying-down' : 'difference';
}

export type PartyHistory = {
	id: string;
	party: Schemas['Party'] | undefined;
	months: { month: string; closed: boolean; statement: PartyStatement; status: Status }[];
};

/** One history per party (people first, then businesses), months in order. */
export function byParty(
	history: Schemas['History'],
	parties: Map<string, Schemas['Party']>
): PartyHistory[] {
	const out = new Map<string, PartyHistory>();
	for (const { month, closed, parties: statements } of [...history.months].sort((a, b) =>
		a.month.localeCompare(b.month)
	)) {
		for (const statement of statements) {
			const id = statement.party_id;
			let h = out.get(id);
			if (!h) {
				h = { id, party: parties.get(id), months: [] };
				out.set(id, h);
			}
			h.months.push({ month, closed, statement, status: status(statement, closed) });
		}
	}
	const kind = (p: Schemas['Party'] | undefined) => (p ? rank(partyKinds, p.kind) : 99);
	return [...out.values()].sort(
		(a, b) =>
			kind(a.party) - kind(b.party) || (a.party?.name ?? '').localeCompare(b.party?.name ?? '')
	);
}
