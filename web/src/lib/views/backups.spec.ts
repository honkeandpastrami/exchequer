import { describe, expect, it } from 'vitest';
import { alarming, current, place, said, size, stretches, type BackupStatus } from './backups';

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
		expect(alarming(status('old_container'))).toBe(false);
		for (const s of ['unreachable', 'upgrade_blocked', 'overdue', 'over_limit'] as const)
			expect(alarming(status(s))).toBe(true);
	});

	it('drops a failure once a retry in the same second works', () => {
		const s = { last_backup: { at: '2026-08-10T12:00:05Z', bytes: 1 } } as BackupStatus;
		const failed = (at: string) => current({ ...s, last_failure: { at, error: 'full' } });
		expect(failed('2026-08-10T12:00:05.7Z')).toBe(false);
		expect(failed('2026-08-10T12:00:06Z')).toBe(true);
	});

	it('says how the last backup went', () => {
		const at = (at: string) => ({ at, bytes: 1, error: 'full' });
		const s = { ...status('ok'), last_backup: at('2026-08-10T12:00:00Z') };
		expect(said({ ...s, last_backup: null })).toEqual({ tone: 'open', words: 'No backups yet' });
		expect(said(s)).toEqual({ tone: 'ok', words: 'Last backup succeeded' });
		const failed = { ...s, last_failure: at('2026-08-11T12:00:00Z') };
		expect(said(failed)).toEqual({ tone: 'error', words: 'Last backup failed' });
		// Only the page says so: it isn't a warning everywhere yet.
		expect(alarming(failed)).toBe(false);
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

	it('places backups on the timeline', () => {
		expect([365, 90, 30, 7, 1].map(stretches)).toEqual([
			[365, 90, 7, 0],
			[90, 7, 0],
			[30, 7, 0],
			[7, 0],
			[1, 0]
		]);
		const now = new Date('2026-08-14T12:00:00Z');
		const x = (days: number, maxAge = 365) =>
			Math.round(
				place(new Date(now.getTime() - days * 86_400_000).toISOString(), stretches(maxAge), now)
			);
		expect([365, 90, 7, 3.5, 0].map((d) => x(d))).toEqual([0, 33, 67, 83, 100]);
		// Older than the limit (the newest stays), or a clock set back.
		expect([x(500), x(-1), x(3.5, 7)]).toEqual([0, 100, 50]);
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
