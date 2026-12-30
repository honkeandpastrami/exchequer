import { describe, expect, it } from 'vitest';
import { about, follow, prefer, settled, type Job } from './jobs.svelte';

const job = (more: Partial<Job> = {}): Job => ({
	id: 'j1',
	kind: 'commit',
	subject: 's1',
	created_at: '2026-01-01T00:00:00Z',
	done: 0,
	total: 0,
	stops: false,
	...more
});
const json = (j: unknown, status = 200) => new Response(JSON.stringify(j), { status });
const noPause = () => Promise.resolve();

describe('follow', () => {
	it('gives the answer as the request’s own, whatever fails on the way', async () => {
		const seen: number[] = [];
		const answers: (() => Response)[] = [
			() => json(job({ done: 3, total: 9 })),
			() => {
				throw new TypeError('network');
			},
			() => json({}, 503),
			() => json(job({ answer: { status: 200, etag: '"4"', body: { added: 9 } as never } }))
		];
		const r = await follow(
			job(),
			async () => {
				seen.push(about({ subject: 's1' })[0]?.done);
				return answers.shift()!();
			},
			noPause
		);
		expect([r.status, r.headers.get('etag'), await r.json()]).toEqual([200, '"4"', { added: 9 }]);
		expect(seen).toEqual([0, 3, 3, 3]);
		expect(about({})).toEqual([]);
	});
	it('gives an answer without a body', async () => {
		const r = await follow(job({ answer: { status: 204 } }), () => Promise.reject(), noPause);
		expect([r.status, await r.text()]).toEqual([204, '']);
	});
	it('stops when it isn’t known, or you are signed out', async () => {
		const r = await follow(job(), async () => json({}, 401), noPause);
		expect(r.status).toBe(401);
	});
	it('follows a job once', async () => {
		let asked = 0;
		const ask = async () => {
			asked++;
			return json(job({ answer: { status: 200, body: {} } }));
		};
		const all = await Promise.all([follow(job(), ask, noPause), follow(job(), ask, noPause)]);
		expect(await Promise.all(all.map((r) => r.json()))).toEqual([{}, {}]);
		expect(asked).toBe(1);
	});
});

describe('settled', () => {
	it('passes on what isn’t a job', async () => {
		const r = json({}, 409);
		expect(await settled(r, () => Promise.reject())).toBe(r);
	});
});

describe('prefer', () => {
	it('says so on changes only', () => {
		const post = new Request('https://host/x', { method: 'POST' });
		prefer(post);
		expect(post.headers.get('prefer')).toContain('respond-async');
		const get = new Request('https://host/x');
		prefer(get);
		expect(get.headers.get('prefer')).toBeNull();
	});
});
