import { describe, expect, it } from 'vitest';
import { alarming, current, said, size, type BackupStatus } from './backups';

const status = (state: BackupStatus['state'], unsaved_since: string | null = null) =>
	({ state, unsaved_since }) as BackupStatus;

describe('backups', () => {
	it('says since when changes aren’t backed up', () => {
		expect(said(status('overdue', '2026-08-14T12:00:00Z')).words).toBe(
			'Not backed up since Aug 14, 2026'
		);
	});

	it('warns on every page about what needs attention only', () => {
		expect(alarming(null)).toBe(false);
		expect(alarming(status('ok'))).toBe(false);
		expect(alarming(status('off'))).toBe(false);
		for (const s of ['unreachable', 'upgrade_blocked', 'overdue', 'over_limit'] as const)
			expect(alarming(status(s))).toBe(true);
	});

	it('shows a failure until a backup works', () => {
		const at = (day: number) => ({ at: `2026-08-${day}T12:00:00Z`, bytes: 1, error: 'full' });
		const both = (backup: number | null, failure: number | null) =>
			current({
				last_backup: backup && at(backup),
				last_failure: failure && at(failure)
			} as BackupStatus);
		expect([both(10, 11), both(null, 11)]).toEqual([true, true]);
		expect([both(12, 11), both(12, null)]).toEqual([false, false]);
	});

	it('shows sizes', () => {
		expect([0, 999, 1000, 1234567, 45_600_000, 999_999_999, 10_000_000_000].map(size)).toEqual([
			'0 B',
			'999 B',
			'1 kB',
			'1.2 MB',
			'46 MB',
			'1 GB',
			'10 GB'
		]);
	});
});
