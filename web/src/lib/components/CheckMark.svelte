<script lang="ts" module>
	import type { Schemas } from '../api/client';

	export type CheckStatus = Schemas['CheckStatus'];

	/** Matching on the day, or with postings near it the bank counted on the other side. */
	export const verified = (s: CheckStatus) => s === 'matches' || s === 'resolved';
</script>

<script lang="ts">
	// A balance check's status, the same everywhere (docs/ux.md §5): a check
	// that matches only through a reconciliation says so.
	import Mark, { type Tone } from './Mark.svelte';

	let {
		check,
		quiet = false
	}: { check: Pick<Schemas['BalanceCheck'], 'status' | 'reconciled'>; quiet?: boolean } = $props();

	const marks: Record<CheckStatus, { tone: Tone; label: string }> = {
		matches: { tone: 'ok', label: 'Matches' },
		resolved: { tone: 'ok', label: 'Resolved' },
		open: { tone: 'warning', label: 'Open' },
		ambiguous: { tone: 'warning', label: 'Open' },
		too_busy: { tone: 'warning', label: 'Open' }
	};
</script>

<Mark
	{...check.status === 'matches' && check.reconciled.length
		? { tone: 'ok' as Tone, label: 'Reconciled' }
		: marks[check.status]}
	{quiet}
/>
