// Display names for API enums, in display order.

import type { Schemas } from './api/client';

export const accountKinds: Record<Schemas['AccountKind'], string> = {
	checking: 'Checking',
	savings: 'Savings',
	credit_card: 'Credit card',
	mortgage: 'Mortgage',
	brokerage: 'Brokerage',
	other: 'Other'
};

export const partyKinds: Record<Schemas['PartyKind'], string> = {
	household: 'Household',
	person: 'Person',
	business: 'Business'
};

export const commodityKinds: Record<Schemas['CommodityKind'], string> = {
	fiat: 'Currency',
	security: 'Security',
	fund: 'Fund',
	crypto: 'Crypto',
	other: 'Other'
};

/** Position of `key` in `labels`' order, for sorting. */
export function rank<K extends string>(labels: Record<K, string>, key: K): number {
	return Object.keys(labels).indexOf(key);
}

export const kinds: Record<Schemas['KindName'], string> = {
	expense: 'Expense',
	income: 'Income',
	transfer: 'Transfer',
	conversion: 'Conversion',
	adjustment: 'Adjustment'
};

export const adjustments: Record<Schemas['AdjustmentType'], string> = {
	opening_balance: 'Opening balance',
	reconciliation: 'Reconciliation'
};

export const lineKinds: Record<Schemas['LineKind'], string> = {
	claim: 'Claim',
	payment: 'Payment'
};

/** Why the discrepancy finder suggests a transaction. */
export const candidateReasons: Record<Schemas['CandidateReason'], string> = {
	duplicate_pair: 'Recorded twice',
	equals_difference: 'Equal to the difference',
	date_boundary: 'Dated next to the check date',
	sign_flipped: 'Recorded with the wrong sign',
	subset: 'Together equal to the difference',
	transposition: 'Two digits swapped',
	multiple_of_nine: 'The difference is a multiple of 9, the mark of swapped digits'
};

/**
 * How balances are added up: what's spendable, what's
 * invested, and loans, which are large and move slowly. Mixed only in Net.
 */
export type Holding = 'liquid' | 'investments' | 'loans';

export const holdings: Record<Holding, string> = {
	liquid: 'Liquid',
	investments: 'Investments',
	loans: 'Loans'
};

/** The one place an account's holding is decided. */
export function holding(a: Pick<Schemas['Account'], 'kind' | 'liquid'>): Holding {
	if (a.kind === 'mortgage') return 'loans';
	return a.liquid ? 'liquid' : 'investments';
}
