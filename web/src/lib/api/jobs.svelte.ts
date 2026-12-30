// Operations that can take a while (server/crates/api/src/jobs.rs). The
// server answers 202 with a job if one isn't done in a moment; the API client
// follows it here and hands on its answer as the request's own, so pages only
// show how far it is ([`about`]). A job goes on without the page: [`resume`]
// picks up those a page finds running.
import type { components } from './schema';

export type Job = components['schemas']['Job'];

/** Answered at once if it's done this soon. */
const PREFER = 'respond-async, wait=1';
const EVERY = 500;
/** Between tries while the server can't be reached. */
const AGAIN = 2000;

type Ask = (id: string) => Promise<Response>;

const running: Record<string, Job> = $state({});
// Not shown, so not reactive.
// eslint-disable-next-line svelte/prefer-svelte-reactivity
const followed = new Map<string, Promise<Response>>();

/** The jobs being followed, of these kinds or about this. */
export const about = (of: { kinds?: Job['kind'][]; subject?: string }): Job[] =>
	Object.values(running).filter(
		(j) => (!of.kinds || of.kinds.includes(j.kind)) && (!of.subject || j.subject === of.subject)
	);

/** Says that a change can be answered with a job. */
export function prefer(request: Request): void {
	if (request.method !== 'GET') request.headers.set('Prefer', PREFER);
}

/** A job's answer, as the request's own. */
export function answerOf(job: Job): Response | undefined {
	const a = job.answer;
	if (!a) return undefined;
	const headers = new Headers({ 'Content-Type': 'application/json' });
	if (a.etag) headers.set('ETag', a.etag);
	const body = a.body === undefined || a.body === null ? null : JSON.stringify(a.body);
	if (!body) headers.set('Content-Length', '0');
	return new Response(body, { status: a.status, headers });
}

/** Follows a job to its answer, however long the connection is gone. */
export async function follow(
	job: Job,
	ask: Ask,
	pause = (ms: number) => new Promise((r) => setTimeout(r, ms))
): Promise<Response> {
	let going = followed.get(job.id);
	if (!going) {
		going = toTheEnd(job, ask, pause).finally(() => {
			delete running[job.id];
			followed.delete(job.id);
		});
		followed.set(job.id, going);
	}
	return (await going).clone();
}

async function toTheEnd(
	job: Job,
	ask: Ask,
	pause: (ms: number) => Promise<unknown>
): Promise<Response> {
	running[job.id] = job;
	for (let now = job; ;) {
		const answer = answerOf(now);
		if (answer) return answer;
		await pause(EVERY);
		const r = await ask(job.id).catch(() => null);
		if (r?.ok) running[job.id] = now = await r.json();
		// Signed out, or no longer known.
		else if (r && r.status < 500) return r;
		else await pause(AGAIN);
	}
}

/** The response to a request: the job's answer, if it became one. */
export async function settled(response: Response, ask: Ask): Promise<Response> {
	return response.status === 202 ? follow(await response.json(), ask) : response;
}
