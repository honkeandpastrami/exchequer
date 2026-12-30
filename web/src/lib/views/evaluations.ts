// How an evaluation of AI versions reads, on the page and copied as text.

import type { Schemas } from '../api/client';
import { rangeName } from '../dates';

export type Evaluation = Schemas['Evaluation'];
type Version = Schemas['EvaluatedVersion'];

const labels: Record<string, string> = {
	account: 'Account',
	counterparty: 'Counterparty',
	category: 'Category',
	purpose: 'Purpose',
	recurring: 'Recurring'
};

/** A version's figures for one label, or for whole transactions. */
export interface Figures {
	version: string;
	inUse: boolean;
	right: string;
	confident: string;
	/** Of the confident ones. */
	wrong: string;
	/** Right where what's in use isn't, and the reverse; none for itself. */
	gained: number | null;
	lost: number | null;
}

/** One thing suggested, with a line per version. */
export interface Compared {
	label: string;
	asked: number;
	lines: Figures[];
}

export const columns = ['Right', 'Confident', 'Wrong when confident', 'Gained', 'Lost'] as const;

/** A line's figures, in the columns' order. */
export const cells = (f: Figures): string[] => [
	f.right,
	f.confident,
	f.wrong,
	f.gained === null ? '' : String(f.gained),
	f.lost === null ? '' : String(f.lost)
];

/** `1 of 8` → `12.5%`. */
export const share = (n: number, of: number): string =>
	of ? `${((n / of) * 100).toFixed(1)}%` : '–';

/** A version's name: its local AI, and the questions if remote AI was asked. */
export function versionName(v: Pick<Version, 'local' | 'questions'>): string {
	const local = v.local ?? 'No local AI';
	return v.questions == null ? local : `${local} + questions v${v.questions}`;
}

/** The results by what's suggested; what no transaction had is left out. */
export function compared(e: Evaluation): Compared[] {
	const r = e.result;
	if (!r?.versions.length) return [];
	const byLabel = r.versions[0].labels
		.filter((l) => l.asked)
		.map((l) => ({
			label: labels[l.label] ?? l.label,
			asked: l.asked,
			lines: r.versions.flatMap((v) => {
				const f = v.labels.find((x) => x.label === l.label);
				return f
					? [
							{
								version: versionName(v),
								inUse: v.in_use,
								right: share(f.right, f.asked),
								confident: share(f.sure, f.asked),
								wrong: share(f.sure - f.sure_right, f.sure),
								gained: v.in_use ? null : f.gained,
								lost: v.in_use ? null : f.lost
							}
						]
					: [];
			})
		}));
	if (!r.transactions) return byLabel;
	const whole = {
		label: 'Whole transaction',
		asked: r.transactions,
		lines: r.versions.map((v) => ({
			version: versionName(v),
			inUse: v.in_use,
			right: share(v.all_right, r.transactions),
			confident: share(v.all_sure, r.transactions),
			wrong: share(v.all_sure - v.all_sure_right, v.all_sure),
			gained: null,
			lost: null
		}))
	};
	return [whole, ...byLabel];
}

/** What it was run on. */
export const title = (e: Evaluation): string =>
	e.from === e.to ? rangeName(e.from, e.to).split(' – ')[0] : rangeName(e.from, e.to);

/** Whether remote AI took part, and what it cost or would. */
export function remoteSaid(e: Evaluation): string {
	const n = e.result?.requests;
	const paid = n == null ? '' : `${n} paid ${n === 1 ? 'request' : 'requests'}`;
	if (!e.remote) return n ? `Local AI only; with remote AI, ${paid}` : 'Local AI only';
	const refused = e.result?.refused ? `, ${e.result.refused} refused` : '';
	return paid ? `With remote AI: ${paid}${refused}` : 'With remote AI';
}

/** The results as a Markdown table, to paste elsewhere. */
export function asText(e: Evaluation): string {
	const row = (c: string[]) => `| ${c.join(' | ')} |`;
	const head = ['Suggested', 'Times', 'Version', ...columns];
	const bins = (e.result?.versions ?? []).map((v) =>
		row([versionName(v), ...v.bins.map((b) => (b.guesses ? `${b.right}/${b.guesses}` : ''))])
	);
	const from = (e.result?.versions[0]?.bins ?? []).map((b) => `${b.from / 10}%+`);
	return [
		`${title(e)}. ${remoteSaid(e)}.`,
		'',
		row(head),
		row(head.map(() => '---')),
		...compared(e).flatMap((c) =>
			c.lines.map((f) =>
				row([c.label, String(c.asked), f.version + (f.inUse ? ' (in use)' : ''), ...cells(f)])
			)
		),
		'',
		'Right suggestions of those made, by confidence:',
		'',
		row(['Version', ...from]),
		row(['---', ...from.map(() => '---')]),
		...bins
	].join('\n');
}
