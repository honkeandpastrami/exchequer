import { expect, it } from 'vitest';
import { jobWords } from './jobs';

const job = {
	id: 'j',
	kind: 'commit_ready',
	created_at: '',
	done: 0,
	total: 0,
	stops: false
} as const;

it('says what a job is doing and how far it is', () => {
	expect(jobWords(job)).toBe('Committing');
	expect(jobWords({ ...job, phase: 'rows', done: 1200, total: 5000, part: 2, parts: 3 })).toBe(
		'Set 2 of 3. Adding rows: 1,200 of 5,000'
	);
	expect(jobWords({ ...job, phase: 'checking', part: 1, parts: 1 })).toBe('Checking');
});
