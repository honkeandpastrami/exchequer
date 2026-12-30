import { beforeEach, expect, it, vi } from 'vitest';
import type { Job } from './api/jobs.svelte';
import { Tasks, type Answer } from './tasks.svelte';

const found = vi.hoisted(() => ({ jobs: [] as unknown[], leave: () => {} }));
vi.mock('svelte', () => ({ onDestroy: (f: () => void) => (found.leave = f) }));
vi.mock('./api/client', () => ({
	jobs: async () => found.jobs,
	resume: async (j: Job) => answer(j.id)
}));

const answer = (data: unknown, status = 200): Answer => ({
	data,
	response: new Response(null, { status })
});
const job = (more: Partial<Job>) => ({ id: 'j', kind: 'commit', subject: 's1', ...more }) as Job;

beforeEach(() => (found.jobs = []));

it('hands on the answer, and does the same thing once at a time', async () => {
	const seen: unknown[] = [];
	const tasks = new Tasks({ commit: (r, t) => seen.push([r.data, t.subject]) });
	const ask = vi.fn(async () => answer('a'));
	const task = { kind: 'commit', subject: 's1' } as const;
	const both = [tasks.run(task, ask), tasks.run(task, ask)];
	expect([tasks.busy(), tasks.busy({ subject: 's2' })]).toEqual([true, false]);
	await Promise.all(both);
	expect(ask).toHaveBeenCalledOnce();
	expect(seen).toEqual([['a', 's1']]);
	expect(tasks.busy()).toBe(false);
});

it('keeps why one failed until it’s tried again; stopped isn’t a failure', async () => {
	const tasks = new Tasks({
		evaluation: (r) => {
			throw r.data;
		}
	});
	await tasks.run({ kind: 'evaluation' }, async () => answer('why'));
	expect(tasks.failed().map((f) => f.error)).toEqual(['why']);
	const error = { type: 'urn:exchequer:problem:stopped', title: 'Stopped', status: 409 };
	await tasks.run({ kind: 'evaluation' }, async () => ({ ...answer(undefined, 409), error }));
	expect(tasks.failed()).toEqual([]);
});

it('goes on with what runs, only for its own kinds and subject', async () => {
	const seen: unknown[] = [];
	const ended = { commit: (r: Answer) => seen.push(r.data) };
	found.jobs = [job({ id: 'mine' }), job({ id: 'other', kind: 'undo' }), job({ subject: 's2' })];
	expect(await new Tasks(ended, () => 's1').resume()).toBeUndefined();
	await vi.waitFor(() => expect(seen).toEqual(['mine']));
	const over = job({ answer: { status: 200 } });
	found.jobs = [over];
	expect(await new Tasks(ended, () => 's1').resume()).toBe(over);
	expect(seen).toEqual(['mine']);
});

it('leaves a page that’s gone alone', async () => {
	const commit = vi.fn();
	const tasks = new Tasks({ commit });
	const running = tasks.run({ kind: 'commit' }, async () => answer('a'));
	found.leave();
	await running;
	expect(commit).not.toHaveBeenCalled();
});
