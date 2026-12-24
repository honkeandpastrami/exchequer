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
			return { tone: 'off', words: 'Not set up' };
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
		case 'over_limit':
			return { tone: 'warning', words: 'Newest backup is over the size limit' };
	}
}

/** Whether to warn on every page. */
export const alarming = (s: BackupStatus | null) => !!s && s.state !== 'ok' && s.state !== 'off';

const UNITS = ['B', 'kB', 'MB', 'GB', 'TB'];

/** `1234567` → `1.2 MB`. */
export function size(bytes: number): string {
	let [n, u] = [bytes, 0];
	while (n >= 999.5 && u < UNITS.length - 1) [n, u] = [n / 1000, u + 1];
	return `${n < 10 && u > 0 ? n.toFixed(1).replace(/\.0$/, '') : Math.round(n)} ${UNITS[u]}`;
}
