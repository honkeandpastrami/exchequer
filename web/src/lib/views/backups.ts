// What the backups' status says (docs/design.md §14.2).

import type { Schemas } from '../api/client';
import type { Tone } from '../components/Mark.svelte';
import { stampName } from '../dates';

export type BackupStatus = Schemas['BackupStatus'];

/** The status in words, and its mark. */
export function said(s: BackupStatus): { tone: Tone; words: string } {
	switch (s.state) {
		case 'ok':
			return { tone: 'ok', words: 'Working' };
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

/** Whether backups fail, which shows on every page. */
export const alarming = (s: BackupStatus | null) => !!s && s.state !== 'ok' && !unmoved(s);

/** Whether the host has yet to finish moving to the backup manager. */
export const unmoved = (s: BackupStatus) => s.state === 'off' || s.state === 'old_container';

/** How to. */
export const MOVING =
	'https://github.com/honkeandpastrami/exchequer/blob/main/deploy/README.md#moving-from-the-backup-timer';

/** Whether the last failure still stands: no backup has worked since. */
export const current = (s: BackupStatus): boolean =>
	!!s.last_failure && (!s.last_backup || new Date(s.last_backup.at) < new Date(s.last_failure.at));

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
