<script lang="ts">
	// Rows by state: every state, then all of them, always all
	// five and in the same order, wherever rows are counted. With `pick`, each
	// is also the filter that shows those rows. One row of equal cells, or a
	// list, by the section's look.
	import type { Schemas } from '../api/client';
	import { allRows, stateOrder, states } from '../views/staging';
	import Mark from './Mark.svelte';
	import { look } from './Section.svelte';

	type State = Schemas['ReviewState'];

	let {
		rows,
		shown = '',
		pick
	}: {
		rows: Schemas['StateCounts'];
		/** The filter picked: a state, or all (''). */
		shown?: State | '';
		/** Makes the cells the filter. */
		pick?: (s: State | '') => void;
	} = $props();

	const section = look();
	const cells = $derived([
		...stateOrder.map((s) => ({ key: s, n: rows[s], label: states[s].label })),
		{ key: '' as const, n: allRows(rows), label: 'All' }
	]);
</script>

<div
	class="counts"
	class:narrow={section.look === 'narrow'}
	role={pick ? 'group' : undefined}
	aria-label={pick ? 'Rows to show' : undefined}
>
	{#each cells as c (c.key)}
		{#snippet inner()}
			{#if c.key}<Mark tone={states[c.key].tone} label={c.label} quiet />{/if}
			<span class="name" class:all={!c.key}>{c.label}</span>
			<span class="n">{c.n}</span>
		{/snippet}
		{#if pick}
			<button
				class="cell"
				class:zero={!c.n}
				aria-pressed={shown === c.key}
				onclick={() => pick(shown === c.key ? '' : c.key)}
			>
				{@render inner()}
			</button>
		{:else}
			<span class="cell" class:zero={!c.n}>{@render inner()}</span>
		{/if}
	{/each}
</div>

<style>
	.counts {
		display: grid;
		grid-auto-flow: column;
		grid-auto-columns: minmax(max-content, 1fr);
		gap: var(--space-2);
	}
	.counts.narrow {
		grid-auto-flow: row;
		grid-auto-columns: auto;
		gap: 0;
	}
	/* A count and a filter take the same room, so they line up. */
	.cell {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		padding: var(--space-1) var(--space-3);
		border: var(--border-width) solid transparent;
		border-radius: var(--radius-sm);
		white-space: nowrap;
		background: transparent;
		color: var(--color-text);
		text-align: left;
	}
	/* Nothing in that state: still there, out of the way. */
	.zero,
	.cell.zero :global(.mark) {
		color: var(--color-text-muted);
	}
	button.cell {
		border-color: var(--color-button-border);
		background: var(--color-button-bg);
	}
	button.cell,
	button.cell :global(.mark) {
		color: var(--color-button-text);
	}
	button.cell.zero {
		opacity: 0.6;
	}
	.narrow button.cell {
		border-color: transparent;
	}
	button.cell:hover {
		background: var(--color-button-active);
	}
	button.cell[aria-pressed='true'] {
		border-color: var(--color-button-text);
		background: var(--color-button-active);
	}
	.name {
		flex: 1;
	}
	/* All has no mark: its word lines up with the others'. */
	.name.all {
		padding-left: calc(1ch + var(--space-2));
	}
	.n {
		text-align: right;
		font-variant-numeric: var(--numeric);
	}
</style>
