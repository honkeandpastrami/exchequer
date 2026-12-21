import { afterEach, describe, expect, it, vi } from 'vitest';
import { idempotentFetch, keyed } from './idempotent';

const base = 'https://host/prefix/api/v1';
const post = (path: string, headers: Record<string, string> = {}) =>
	new Request(`${base}${path}`, { method: 'POST', body: '{}', headers });
const noPause = () => Promise.resolve();

afterEach(() => vi.unstubAllGlobals());

/** Stubs `fetch` with these outcomes in turn; returns the keys it was sent. */
function stub(...outcomes: (number | Error)[]): (string | null)[] {
	const keys: (string | null)[] = [];
	vi.stubGlobal('fetch', async (r: Request) => {
		keys.push(r.headers.get('Idempotency-Key'));
		const next = outcomes.shift()!;
		if (next instanceof Error) throw next;
		return new Response(null, { status: next });
	});
	return keys;
}

describe('keyed', () => {
	it('keys POSTs that change something', () => {
		expect(keyed(`${base}/transactions`)).toBe(true);
		expect(keyed(`${base}/imports/abc/commit`)).toBe(true);
	});
	it('leaves out reads, secrets and sign-in', () => {
		expect(keyed(`${base}/query`)).toBe(false);
		expect(keyed(`${base}/rules/dry-run`)).toBe(false);
		expect(keyed(`${base}/tokens`)).toBe(false);
		expect(keyed(`${base}/auth/sign-in`)).toBe(false);
	});
});

describe('idempotentFetch', () => {
	it('retries a failed POST with the same key', async () => {
		const keys = stub(new TypeError('network'), 503, 201);
		const r = await idempotentFetch(post('/transactions'), noPause);
		expect(r.status).toBe(201);
		expect(keys).toHaveLength(3);
		expect(keys[0]).toMatch(/^[0-9a-f-]{36}$/);
		expect(new Set(keys).size).toBe(1);
	});
	it('keeps a key the caller chose', async () => {
		const keys = stub(201);
		await idempotentFetch(post('/transactions', { 'Idempotency-Key': 'mine' }), noPause);
		expect(keys).toEqual(['mine']);
	});
	it('gives up after three tries', async () => {
		stub(new TypeError('network'), new TypeError('network'), new TypeError('network'));
		await expect(idempotentFetch(post('/transactions'), noPause)).rejects.toThrow('network');
	});
	it("doesn't retry an answer from the server", async () => {
		const keys = stub(422);
		expect((await idempotentFetch(post('/transactions'), noPause)).status).toBe(422);
		expect(keys).toHaveLength(1);
	});
	it('leaves other requests alone', async () => {
		const keys = stub(503, 503);
		expect((await idempotentFetch(post('/query'), noPause)).status).toBe(503);
		expect((await idempotentFetch(new Request(`${base}/transactions`), noPause)).status).toBe(503);
		expect(keys).toEqual([null, null]);
	});
});
