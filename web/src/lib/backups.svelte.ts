// Whether backups work, asked while the app is open: failing ones show on
// every page (Shell).

import { api, ok } from './api/client';
import type { BackupStatus } from './views/backups';

const EVERY = 5 * 60 * 1000;
/** Under a proxy's usual minute; the server waits at most 50. */
const WAIT_SECS = 25;

export const backups: { status: BackupStatus | null; failure: unknown } = $state({
	status: null,
	failure: null
});

export async function refresh() {
	try {
		backups.status = ok(await api.GET('/api/v1/backups'));
		backups.failure = null;
	} catch (e) {
		backups.failure = e;
	}
}

let following = false;

/** Waits for the backup being made, if there's one. */
export async function follow() {
	if (following) return;
	following = true;
	try {
		while (backups.status?.running)
			backups.status = ok(
				await api.GET('/api/v1/backups', { params: { query: { wait: WAIT_SECS } } })
			);
	} finally {
		following = false;
	}
}

/** Backs up now, and waits for it. */
export async function backUp() {
	backups.status = ok(await api.POST('/api/v1/backups'));
	await follow();
}

/** Asks now, every few minutes, and on coming back to the page; returns how to stop. */
export function watch(): () => void {
	const back = () => {
		if (document.visibilityState === 'visible') refresh();
	};
	refresh();
	const timer = setInterval(back, EVERY);
	document.addEventListener('visibilitychange', back);
	return () => {
		clearInterval(timer);
		document.removeEventListener('visibilitychange', back);
	};
}
