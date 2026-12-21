// Idempotency keys on POSTs (design §5): each POST that creates or changes
// something carries a key, and is retried with that same key when the network
// or a proxy fails it, so the server never does the work twice.

/** POSTs that only read, or answer with a secret the server mustn't keep. */
const UNKEYED = [/^\/query$/, /^\/rules\/dry-run$/, /^\/tokens$/, /^\/auth\//];

/** Proxy answers that mean the request may not have reached the server. */
const RETRY_STATUS = new Set([502, 503, 504]);
const TRIES = 3;

/** Whether a POST to `url` gets a key. */
export function keyed(url: string): boolean {
	const path = new URL(url).pathname.match(/\/api\/v1(\/.*)$/)?.[1];
	return path !== undefined && !UNKEYED.some((p) => p.test(path));
}

/** `fetch` for the API client: keys and retries POSTs, passes the rest on. */
export async function idempotentFetch(
	request: Request,
	pause = (ms: number) => new Promise((r) => setTimeout(r, ms))
): Promise<Response> {
	if (request.method !== 'POST' || !keyed(request.url)) return fetch(request);
	if (!request.headers.has('Idempotency-Key'))
		request.headers.set('Idempotency-Key', crypto.randomUUID());
	for (let attempt = 1; ; attempt++) {
		const last = attempt === TRIES || request.signal.aborted;
		try {
			const response = await fetch(request.clone());
			if (last || !RETRY_STATUS.has(response.status)) return response;
		} catch (e) {
			if (last) throw e;
		}
		await pause(500 * 2 ** (attempt - 1));
	}
}
