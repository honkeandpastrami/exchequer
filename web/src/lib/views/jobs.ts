// What a job is doing, in words.
import type { Schemas } from '#lib/api/client.ts';

type Job = Schemas['Job'];

const kinds: Record<Job['kind'], string> = {
	commit: 'Committing',
	commit_ready: 'Committing',
	undo: 'Undoing',
	upload: 'Uploading',
	refresh: 'Refreshing',
	account: 'Changing the account',
	evaluation: 'Evaluating',
	prices: 'Fetching prices'
};

const phases: Record<NonNullable<Job['phase']>, string> = {
	checking: 'Checking',
	rows: 'Adding rows',
	changes: 'Making changes',
	payments: 'Matching past payments',
	staged: 'Updating other staged files',
	suggesting: 'Suggesting labels',
	asking: 'Asking remote AI',
	undoing: 'Undoing',
	months: 'Evaluating months',
	prices: 'Fetching prices'
};

const count = (n: number) => n.toLocaleString('en-US');

export function jobWords(j: Job): string {
	const what = j.phase ? phases[j.phase] : kinds[j.kind];
	const far = j.total ? `: ${count(j.done)} of ${count(j.total)}` : '';
	const set = j.parts && j.parts > 1 ? `Set ${j.part} of ${j.parts}. ` : '';
	return `${set}${what}${far}`;
}
