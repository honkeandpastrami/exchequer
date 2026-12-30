import { describe, expect, it } from 'vitest';
import {
	asText,
	compared,
	remoteSaid,
	share,
	title,
	versionName,
	type Evaluation
} from './evaluations';

const label = (right: number, sure: number, sure_right: number, gained = 0, lost = 0) => ({
	label: 'category',
	asked: 40,
	right,
	sure,
	sure_right,
	gained,
	lost
});
const version = (local: string, in_use: boolean, l: ReturnType<typeof label>) => ({
	local,
	questions: null,
	in_use,
	labels: [l, { ...label(0, 0, 0), label: 'recurring', asked: 0 }],
	all_right: 20,
	all_sure: 10,
	all_sure_right: 9,
	bins: [
		{ from: 0, guesses: 0, right: 0 },
		{ from: 900, guesses: 20, right: 19 }
	]
});
const done: Evaluation = {
	id: 'e',
	created_at: '2026-03-14T12:00:00Z',
	from: '2025-09',
	to: '2026-02',
	remote: false,
	state: 'done',
	months: 6,
	months_done: 6,
	failure: null,
	result: {
		transactions: 40,
		versions: [
			version('lexical-knn-v3', true, label(30, 20, 19)),
			version('ranked-v1', false, label(33, 24, 24, 5, 2))
		],
		requests: 12,
		refused: 0
	}
};

describe('evaluations', () => {
	it('compares versions line by line, for what was asked', () => {
		const [whole, category, ...rest] = compared(done);
		expect(rest).toEqual([]);
		expect(whole.lines.map((l) => [l.right, l.wrong])).toEqual([
			['50.0%', '10.0%'],
			['50.0%', '10.0%']
		]);
		expect(category).toMatchObject({ label: 'Category', asked: 40 });
		expect(category.lines).toEqual([
			{
				version: 'lexical-knn-v3',
				inUse: true,
				right: '75.0%',
				confident: '50.0%',
				wrong: '5.0%',
				gained: null,
				lost: null
			},
			{
				version: 'ranked-v1',
				inUse: false,
				right: '82.5%',
				confident: '60.0%',
				wrong: '0.0%',
				gained: 5,
				lost: 2
			}
		]);
	});

	it('has nothing to compare before it ends', () => {
		expect(compared({ ...done, state: 'running', result: null })).toEqual([]);
	});

	it('names versions, months and what remote AI costs', () => {
		expect(share(0, 0)).toBe('–');
		expect(versionName({ local: null, questions: 4 })).toBe('No local AI + questions v4');
		expect(title(done)).toBe('Sep 2025 – Feb 2026');
		expect(title({ ...done, to: done.from })).toBe('Sep 2025');
		expect(remoteSaid(done)).toBe('Local AI only; with remote AI, 12 paid requests');
		const asked = { ...done, remote: true, result: { ...done.result!, requests: 1, refused: 1 } };
		expect(remoteSaid(asked)).toBe('With remote AI: 1 paid request, 1 refused');
	});

	it('copies as a table', () => {
		const text = asText(done).split('\n');
		expect(text[0]).toBe('Sep 2025 – Feb 2026. Local AI only; with remote AI, 12 paid requests.');
		expect(text).toContain('| Category | 40 | ranked-v1 | 82.5% | 60.0% | 0.0% | 5 | 2 |');
		expect(text).toContain(
			'| Category | 40 | lexical-knn-v3 (in use) | 75.0% | 50.0% | 5.0% |  |  |'
		);
		expect(text.at(-1)).toBe('| ranked-v1 |  | 19/20 |');
	});
});
