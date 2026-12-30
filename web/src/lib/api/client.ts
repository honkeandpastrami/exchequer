// The typed API client. Types come from api/openapi.json (`npm run gen`).

import createClient, { type Middleware } from 'openapi-fetch';
import type { components, paths } from './schema';
import { session, signOut } from '../session.svelte';
import { idempotentFetch } from './idempotent';
import { follow, prefer, settled, type Job } from './jobs.svelte';

export type Schemas = components['schemas'];
export type Problem = Schemas['Problem'];

/** Where the app is served, e.g. `https://host/prefix`: the API sits next to it. */
function baseUrl(): string {
	return new URL('.', document.baseURI).href.replace(/\/$/, '');
}

const auth: Middleware = {
	onRequest({ request }) {
		if (session.token) request.headers.set('Authorization', `Bearer ${session.token}`);
		return request;
	},
	onResponse({ response }) {
		// The token was revoked or mistyped: ask for another.
		if (response.status === 401) signOut();
		return response;
	}
};

/** What the server answers until its database is ready (server/crates/server/src/gate.rs). */
const CLOSED = new Set(
	['updating', 'update-failed', 'version-too-old', 'database-unavailable'].map(
		(t) => `urn:exchequer:problem:${t}`
	)
);

/** A reload shows the server's own page, and then the app, maybe a newer one. */
const updating: Middleware = {
	async onResponse({ response }) {
		if (response.status !== 503) return;
		const problem = await response
			.clone()
			.json()
			.catch(() => undefined);
		if (CLOSED.has(problem?.type)) location.reload();
	}
};

/** How far a job is, asked without the middleware: a failure is only a wait. */
const job = (id: string) =>
	fetch(`${baseUrl()}/api/v1/jobs/${id}`, {
		headers: { Authorization: `Bearer ${session.token}` }
	});

export const api = createClient<paths>({
	baseUrl: baseUrl(),
	async fetch(request) {
		prefer(request);
		return settled(await idempotentFetch(request), job);
	}
});
api.use(auth, updating);

export class ApiError extends Error {
	constructor(
		readonly status: number,
		readonly problem: Problem | undefined
	) {
		super(
			problem ? `${problem.title}${problem.detail ? `: ${problem.detail}` : ''}` : `HTTP ${status}`
		);
	}
}

/** The data of a response, or an `ApiError`. */
export function ok<T>(r: { data?: T; error?: unknown; response: Response }): T {
	if (r.data === undefined) throw new ApiError(r.response.status, r.error as Problem | undefined);
	return r.data;
}

/** The jobs running, or the last ones about something; none if that can't be
 * asked: pages show what's there either way. */
export async function jobs(query: { running: true } | { subject: string }): Promise<Job[]> {
	return api
		.GET('/api/v1/jobs', { params: { query } })
		.then(ok)
		.catch(() => []);
}

/** The answer of a job found running or done, as if this page had asked. */
export async function resume<T>(
	j: Job
): Promise<{ data?: T; error?: Problem; response: Response }> {
	const response = await follow(j, job);
	const body = await response
		.clone()
		.json()
		.catch(() => undefined);
	return response.ok ? { data: body, response } : { error: body, response };
}

const PAGE = 500;

type Paged = { data?: { items: unknown[]; next_cursor?: string | null }; response: Response };

/** Every item of a paginated list. */
export async function all<R extends Paged>(
	page: (q: { limit: number; cursor?: string }) => Promise<R>
): Promise<NonNullable<R['data']>['items']> {
	const out: NonNullable<R['data']>['items'] = [];
	let cursor: string | undefined;
	do {
		const p = ok(await page({ limit: PAGE, cursor })) as NonNullable<R['data']>;
		out.push(...p.items);
		cursor = p.next_cursor ?? undefined;
	} while (cursor);
	return out;
}

/** For responses without a body (a delete): an `ApiError` unless it succeeded. */
export function done(r: { error?: unknown; response: Response }): void {
	if (!r.response.ok) throw new ApiError(r.response.status, r.error as Problem | undefined);
}
