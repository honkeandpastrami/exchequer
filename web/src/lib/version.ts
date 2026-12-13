// The server's version, from git tags (deploy/version). The web app ships in
// the same image, so it's the app's too; the image sets it when it's
// released, after the app is built, so it's asked for, once.

import { api } from './api/client';

let cached: Promise<string> | undefined;

export function version(): Promise<string> {
	cached ??= api
		.GET('/version')
		.then((r) => r.data?.version ?? '')
		.catch(() => '');
	return cached;
}
