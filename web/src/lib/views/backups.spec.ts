import { describe, expect, it } from 'vitest';
import {
	alarming,
	current,
	marks,
	place,
	said,
	size,
	stretches,
	type BackupStatus
} from './backups';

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
		for (const s of [
			'unreachable',
			'upgrade_blocked',
			'overdue',
			'over_limit',
			'copy_overdue',
			'copies_kept'
		] as const)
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

	it('marks a backup and its copy once', () => {
		const b = (day: number, location: string, bytes: number) => ({
			file: `${day}`,
			at: `2026-08-${day}T12:00:00Z`,
			bytes,
			release: null,
			location
		});
		const backups = [
			b(14, 'local', 1),
			b(13, 'azure:a/b', 3),
			b(13, 'local', 2),
			b(12, 'azure:a/b', 4)
		];
		const where = (copies: object | null) =>
			marks({ backups, copies } as BackupStatus).map((m) => [m.bytes, m.where]);
		expect(where({})).toEqual([
			[1, 'local'],
			[2, 'local and Azure'],
			[4, 'Azure']
		]);
		expect(
			marks({ backups: backups.slice(0, 1), copies: null } as unknown as BackupStatus)[0].where
		).toBe(null);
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
