// Whether backups work, asked while the app is open: failing ones show on
// every page (Shell).

import { api, ok } from './api/client';
import { ended, type BackupStatus, type Ended } from './views/backups';

const EVERY = 5 * 60 * 1000;
/** Under a proxy's usual minute; the server waits at most 50. */
const WAIT_SECS = 25;

export const backups: {
	status: BackupStatus | null;
	failure: unknown;
	/** How the backup last followed ended. */
	ended: Ended | null;
} = $state({ status: null, failure: null, ended: null });

export async function refresh() {
	try {
		backups.status = ok(await api.GET('/api/v1/backups'));
		backups.failure = null;
	} catch (e) {
		backups.failure = e;
	}
}

let following = false;

/** Waits for the backup being made, if there's one, and notes how it ended. */
export async function follow(before = backups.status) {
	if (following || !before) return;
	following = true;
	backups.ended = null;
	try {
		while (backups.status?.running)
			backups.status = ok(
				await api.GET('/api/v1/backups', { params: { query: { wait: WAIT_SECS } } })
			);
		if (backups.status) backups.ended = ended(before, backups.status);
	} finally {
		following = false;
	}
}

/** Backs up now, and waits for it. */
export async function backUp() {
	const before = backups.status;
	backups.ended = null;
	backups.status = ok(await api.POST('/api/v1/backups'));
	await follow(before);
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
