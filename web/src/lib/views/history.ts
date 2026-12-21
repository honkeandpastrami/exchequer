// A transaction's history (design §3.1): each change in words, and what an
// edit changed, so the version to restore can be picked.

import type { Schemas } from '../api/client';
import { dayName, localDate } from '../dates';
import { formatAmount } from '../money';
import type { Reference } from '../reference';
import { legName } from './transactions';

type Version = Schemas['TransactionVersion'];
type Change = Schemas['TransactionChange'];

const actionNames: Record<Schemas['ChangeAction'], string> = {
	create: 'Created',
	update: 'Edited',
	delete: 'Deleted'
};

/** `Edited by Sam`; `Created` when the server made it. */
export function changeTitle(c: Pick<Change, 'action' | 'by'>): string {
	return c.by ? `${actionNames[c.action]} by ${c.by}` : actionNames[c.action];
}

/** `Aug 14, 2026, 9:05 AM`: when a change was made, in local time. */
export function changeTime(at: string): string {
	const time = new Date(at).toLocaleTimeString('en-US', { hour: 'numeric', minute: '2-digit' });
	return `${dayName(localDate(at))}, ${time}`;
}

/** What restoring the version before a change is called; `null` for a create. */
export function restoreLabel(c: Pick<Change, 'action'>): string | null {
	if (c.action === 'update') return 'Restore as before this edit';
	if (c.action === 'delete') return 'Restore as deleted';
	return null;
}

/** `80.00 USD, Alex Credit → Grocer`: one split on one line. */
export function splitLine(s: Schemas['VersionSplit'], ref: Reference): string {
	const amount = (l: Schemas['Leg']) =>
		`${formatAmount(l.quantity)} ${ref.commodities.get(l.commodity_id)?.code ?? '?'}`;
	const converted = s.from.commodity_id !== s.to.commodity_id;
	const what = converted ? `${amount(s.from)} → ${amount(s.to)}` : amount(s.from);
	return `${what}, ${legName(s.from, ref)} → ${legName(s.to, ref)}`;
}

/** The splits as they'd be written: kinds left out, since they're derived. */
function written(splits: Schemas['VersionSplit'][]): string {
	return JSON.stringify(splits.map((s) => ({ ...s, kind: undefined })));
}

/** What an edit changed, one line per field. */
export function differences(before: Version, after: Version, ref: Reference): string[] {
	const out: string[] = [];
	const quoted = (s: string | null | undefined) => (s ? `“${s}”` : 'none');
	if (before.date !== after.date)
		out.push(`Date: ${dayName(before.date)} → ${dayName(after.date)}`);
	if (before.description !== after.description)
		out.push(`Description: ${quoted(before.description)} → ${quoted(after.description)}`);
	if ((before.notes ?? '') !== (after.notes ?? ''))
		out.push(`Notes: ${quoted(before.notes)} → ${quoted(after.notes)}`);
	const tags = (v: Version) => (v.tags ?? []).join(', ') || 'none';
	if (tags(before) !== tags(after)) out.push(`Tags: ${tags(before)} → ${tags(after)}`);
	if (written(before.splits) !== written(after.splits)) {
		const lines = (v: Version) => v.splits.map((s) => splitLine(s, ref)).join('; ');
		out.push(`Splits: were ${lines(before)}; now ${lines(after)}`);
	}
	return out;
}

/** What a change did, in lines: the fields an edit changed; for a create or delete, the transaction. */
export function changeLines(c: Change, ref: Reference): string[] {
	if (c.before && c.after) return differences(c.before, c.after, ref);
	const v = c.after ?? c.before;
	if (!v) return [];
	return [`${dayName(v.date)} “${v.description}”`, ...v.splits.map((s) => splitLine(s, ref))];
}
