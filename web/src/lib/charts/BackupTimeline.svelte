<script lang="ts">
	// Which backups exist: a mark for each, on a line from the age limit to
	// today. The stretches between its labels are equally wide, so recent
	// backups, the most frequent, get room.
	import type { Schemas } from '../api/client';
	import { stampName } from '../dates';
	import { place, size, stretches } from '../views/backups';

	let { backups, maxAge }: { backups: Schemas['AvailableBackup'][]; maxAge: number } = $props();

	const stops = $derived(stretches(maxAge));
	const marks = $derived.by(() => {
		const now = new Date();
		return backups.map((b) => ({ ...b, x: place(b.at, stops, now) }));
	});
	/** The backup pointed at. */
	let near: (typeof marks)[number] | null = $state(null);

	const label = (days: number) =>
		({ 0: 'Today', 1: '1 day', 365: '1 year' })[days] ?? `${days} days`;

	function point(e: PointerEvent) {
		const box = (e.currentTarget as HTMLElement).getBoundingClientRect();
		const at = ((e.clientX - box.left) / box.width) * 100;
		const gap = (m: { x: number }) => Math.abs(m.x - at);
		near = marks.reduce<typeof near>((a, m) => (a && gap(a) <= gap(m) ? a : m), null);
	}
</script>

<div class="timeline">
	<div
		class="line"
		role="img"
		aria-label={marks.map((m) => stampName(m.at)).join('; ') || 'No backups'}
		onpointermove={point}
		onpointerdown={point}
		onpointerleave={() => (near = null)}
	>
		{#each stops.slice(1, -1) as days, i (days)}
			<span class="stop" style:left="{((i + 1) / (stops.length - 1)) * 100}%"></span>
		{/each}
		{#each marks as m (m.location + m.file)}
			<span class="mark" class:near={near?.file === m.file} style:left="{m.x}%"></span>
		{/each}
		{#if near}
			<span class="tip" style:left="{near.x}%" style:transform="translateX(-{near.x}%)">
				{stampName(near.at)} · {size(near.bytes)}
			</span>
		{/if}
	</div>
	<div class="labels" aria-hidden="true">
		{#each stops as days, i (days)}
			{@const x = (i / (stops.length - 1)) * 100}
			<span style:left="{x}%" style:transform="translateX(-{i === 0 ? 0 : days ? 50 : 100}%)">
				{label(days)}
			</span>
		{/each}
	</div>
</div>

<style>
	.line,
	.labels {
		position: relative;
		height: 1.25rem;
	}
	.line::before {
		content: '';
		position: absolute;
		inset: calc(50% - 1px) 0 auto;
		border-top: 2px solid var(--color-border);
	}
	.stop,
	.mark {
		position: absolute;
		top: 50%;
		width: 2px;
		transform: translate(-50%, -50%);
		pointer-events: none;
	}
	.stop {
		height: 60%;
		background: var(--color-border);
	}
	.mark {
		height: 85%;
		background: var(--color-accent);
	}
	.mark.near {
		width: 4px;
	}
	.tip {
		position: absolute;
		bottom: 100%;
		z-index: 1;
		padding: var(--space-1) var(--space-2);
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-sm);
		box-shadow: var(--shadow-1);
		font-size: var(--text-sm);
		white-space: nowrap;
		pointer-events: none;
	}
	.labels {
		font-size: var(--text-xs);
		color: var(--color-text-muted);
	}
	.labels span {
		position: absolute;
		white-space: nowrap;
	}
</style>
