<script lang="ts">
	// What an account held when tracking it started, in its form: a line per
	// commodity, as the bank shows it. A line with no amount is none.
	import type { Schemas } from '../api/client';
	import type { OpeningDraft } from '../views/opening-balances';
	import DateField from './dates/DateField.svelte';

	let {
		drafts = $bindable(),
		commodities,
		owed
	}: {
		drafts: OpeningDraft[];
		commodities: Schemas['Commodity'][];
		/** The account's bank shows what's owed as positive. */
		owed: boolean;
	} = $props();

	const unused = $derived(
		commodities.find((c) => !drafts.some((d) => d.commodity === c.id)) ?? null
	);
</script>

<fieldset>
	<legend>Opening balance ({owed ? 'owed, as' : 'as'} the bank shows it)</legend>
	{#each drafts as d, i (i)}
		<div class="line">
			<input
				class="qty"
				inputmode="decimal"
				bind:value={d.amount}
				placeholder="None"
				aria-label="Opening balance"
			/>
			<select bind:value={d.commodity} aria-label="Opening balance commodity">
				{#each commodities as c (c.id)}<option value={c.id}>{c.code}</option>{/each}
			</select>
			<span class="on">on <DateField bind:value={d.date} label="Opening date" /></span>
		</div>
	{/each}
	{#if unused}
		{@const next = unused}
		<button
			type="button"
			class="link"
			onclick={() =>
				drafts.push({ amount: '', commodity: next.id, date: drafts.at(-1)?.date ?? '' })}
		>
			Add another commodity
		</button>
	{/if}
</fieldset>

<style>
	fieldset {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: var(--space-2);
		margin: 0;
		padding: 0;
		border: none;
	}
	legend {
		padding: 0 0 var(--space-1);
		font-size: var(--text-sm);
		color: var(--color-text-muted);
	}
	.line {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-1);
	}
	.on {
		display: flex;
		align-items: center;
		gap: var(--space-2);
		color: var(--color-text-muted);
	}
	.qty {
		width: 8rem;
		text-align: right;
	}
</style>
