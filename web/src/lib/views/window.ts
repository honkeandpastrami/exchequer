// The month window shared by the report pages, kept in the URL.

import { addMonths, thisMonth } from '../dates';

export type Window = { end: string; span: number; start: string };

/** From `end` and `span` in `query`; the last 12 months by default. With
 * `ahead`, it reaches that many months from now, and by default it's this
 * month, the two before and the three after. */
export function readWindow(query: URLSearchParams, ahead = 0): Window {
	const last = addMonths(thisMonth(), ahead);
	const [now, usual] = ahead ? [addMonths(thisMonth(), 3), 6] : [last, 12];
	const end = query.get('end')?.match(/^\d{4}-\d{2}$/) ? query.get('end')! : now;
	const span = parseInt(query.get('span') ?? String(usual), 10);
	const s = span > 0 && span <= 120 ? span : usual;
	const e = end > last ? last : end;
	return { end: e, span: s, start: addMonths(e, 1 - s) };
}
