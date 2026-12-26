// What the backups' status says.

import type { Schemas } from '../api/client';
import type { Tone } from '../components/Mark.svelte';
import { stampName } from '../dates';

export type BackupStatus = Schemas['BackupStatus'];

/** The status in words, and its mark. */
export function said(s: BackupStatus): { tone: Tone; words: string } {
	const link = s.copies?.link_expires;
	switch (s.state) {
		case 'copies_link_expired':
		case 'copies_link_expiring':
			if (current(s) || !link) return said({ ...s, state: 'ok' });
			return s.state === 'copies_link_expired'
				? { tone: 'error', words: `Not copied to Azure: the link expired on ${stampName(link)}` }
				: { tone: 'warning', words: `The Azure link expires on ${stampName(link)}` };
		case 'ok':
			if (current(s)) return { tone: 'error', words: 'Last backup failed' };
			return s.last_backup
				? { tone: 'ok', words: 'Last backup succeeded' }
				: { tone: 'open', words: 'No backups yet' };
		case 'off':
			return {
				tone: 'warning',
				words: 'Backup manager not set up'
			};
		case 'unreachable':
			return { tone: 'error', words: 'Backup manager doesn’t answer' };
		case 'upgrade_blocked':
			return { tone: 'error', words: 'Upgrade didn’t run: its backup failed' };
		case 'overdue':
			return {
				tone: 'error',
				words: s.unsaved_since
					? `Not backed up since ${stampName(s.unsaved_since)}`
					: 'Not backed up'
			};
		case 'old_container':
			return { tone: 'error', words: 'Old backup container still running: it deletes backups' };
		case 'over_limit':
			return { tone: 'warning', words: 'Newest backup is over the size limit' };
		case 'copies_need_passkey':
			return { tone: 'warning', words: 'Not copied to Azure: needs a passkey' };
		case 'copy_overdue':
			return {
				tone: 'error',
				words: s.copies?.waiting_since
					? `Not copied to Azure since ${stampName(s.copies.waiting_since)}`
					: 'Not copied to Azure'
			};
		case 'copies_kept':
			return { tone: 'warning', words: 'Azure keeps deleted copies: blob versioning is on' };
	}
}

/** Why, if the status is a failure that has a reason. */
export function reason(s: BackupStatus): string | null {
	if (s.state === 'copy_overdue') return s.copies?.failure?.error ?? null;
	return current(s) ? s.last_failure!.error : null;
}

/** Whether backups fail, which shows on every page. */
export const alarming = (s: BackupStatus | null) => !!s && s.state !== 'ok' && !quiet(s);

/** What only the Backups page says. */
const quiet = (s: BackupStatus) => s.state === 'off' || s.state === 'old_container' || linkEnds(s);

/** Whether the link to Azure has expired, or soon will. */
const linkEnds = (s: BackupStatus) =>
	s.state === 'copies_link_expired' || s.state === 'copies_link_expiring';

export const START =
	'https://github.com/honkeandpastrami/exchequer/blob/main/deploy/README.md#backup-manager-not-set-up';

/**
 * Whether the last failure still stands: no backup has worked since. A
 * backup's time is in whole seconds: one in the failure's own came after it.
 */
export const current = (s: BackupStatus): boolean =>
	!!s.last_failure && (!s.last_backup || second(s.last_backup.at) < second(s.last_failure.at));

const second = (at: string) => Math.floor(new Date(at).getTime() / 1000);

/** A backup on the timeline: one mark, wherever it's stored. */
export interface Mark {
	at: string;
	bytes: number;
	/** Where it is, if some are in the cloud. */
	where: string | null;
}

/** One mark for a backup and its copy. */
export function marks(s: BackupStatus): Mark[] {
	const byTime = new Map<string, Schemas['AvailableBackup'][]>();
	for (const b of s.backups) byTime.set(b.at, [...(byTime.get(b.at) ?? []), b]);
	return [...byTime.values()].map((same) => {
		const local = same.find((b) => b.location === 'local');
		const where = local ? (same.length > 1 ? 'local and Azure' : 'local') : 'Azure';
		return { at: same[0].at, bytes: (local ?? same[0]).bytes, where: s.copies ? where : null };
	});
}

const DAY = 86_400_000;

/**
 * The timeline's ages in days, oldest first: the age limit and today, and
 * between them where backups start to thin out (the manager's retention.rs).
 */
export const stretches = (maxAge: number): number[] => [
	maxAge,
	...[90, 7].filter((d) => d < maxAge),
	0
];

/** Where a backup goes on the timeline, in percent; every stretch is as wide. */
export function place(at: string, stops: number[], now: Date): number {
	const age = Math.min(Math.max((now.getTime() - new Date(at).getTime()) / DAY, 0), stops[0]);
	const i = stops.findIndex((_, i) => age >= stops[i + 1]);
	const along = (stops[i] - age) / (stops[i] - stops[i + 1]);
	return ((i + along) / (stops.length - 1)) * 100;
}

const UNITS = ['B', 'kB', 'MB', 'GB', 'TB'];

/** `1234567` → `1.2 MB`. */
export function size(bytes: number): string {
	let [n, u] = [bytes, 0];
	while (n >= 999.5 && u < UNITS.length - 1) [n, u] = [n / 1000, u + 1];
	return `${n < 10 && u > 0 ? n.toFixed(1).replace(/\.0$/, '') : Math.round(n)} ${UNITS[u]}`;
}
