<script lang="ts">
	// The fields of a recurring expense or income: added, edited or staged.
	import { recurringKinds, type RecurringDraft } from '../views/recurring';
	import { sorted, type Reference } from '../reference';
	import DateField from './dates/DateField.svelte';
	import Field from './Field.svelte';

	let {
		draft: d = $bindable(),
		ref,
		creates,
		found
	}: {
		draft: RecurringDraft;
		ref: Reference;
		/** A new one: its kind and commodity can be chosen, and its past matched. */
		creates: boolean;
		/** How many past payments a transaction's draft goes by. */
		found?: number;
	} = $props();

	const uid = $props.id();
	const units = { day: 'days', week: 'weeks', month: 'months', year: 'years' };
	const commodities = $derived(
		[...ref.commodities.values()].sort((a, b) => a.code.localeCompare(b.code))
	);
</script>

{#snippet named(
	id: string,
	items: { id: string; name: string }[],
	get: () => string,
	set: (v: string) => void
)}
	<select {id} bind:value={get, set}>
		<option value="">Any</option>
		{#each items as i (i.id)}<option value={i.id}>{i.name}</option>{/each}
	</select>
{/snippet}

<Field label="Name" id="{uid}-name">
	<input id="{uid}-name" bind:value={d.name} maxlength="100" />
</Field>
<Field label="Kind" id="{uid}-kind">
	<select id="{uid}-kind" bind:value={d.kind} disabled={!creates}>
		{#each Object.entries(recurringKinds) as [k, name] (k)}<option value={k}>{name}</option>{/each}
	</select>
</Field>
<Field label="Amount" id="{uid}-amount">
	<span class="together">
		<input
			id="{uid}-amount"
			class="qty"
			inputmode="decimal"
			placeholder="0.00"
			bind:value={d.amount}
		/>
		<select bind:value={d.commodity} disabled={!creates} aria-label="Commodity">
			{#each commodities as c (c.id)}<option value={c.id}>{c.code}</option>{/each}
		</select>
	</span>
</Field>
<Field label="Every" id="{uid}-every">
	<span class="together">
		<input id="{uid}-every" class="qty" inputmode="numeric" bind:value={d.every} />
		<select bind:value={d.unit} aria-label="Unit">
			{#each Object.entries(units) as [u, name] (u)}
				<option value={u}>{d.every.trim() === '1' ? u : name}</option>
			{/each}
		</select>
	</span>
</Field>
<Field label="First due" id="{uid}-first">
	<DateField id="{uid}-first" bind:value={d.firstDue} required />
</Field>
<Field label="Ends" id="{uid}-ends">
	<DateField id="{uid}-ends" bind:value={d.ends} />
</Field>
<Field label={d.kind === 'income' ? 'From' : 'To'} id="{uid}-counterparty">
	{@render named(
		`${uid}-counterparty`,
		sorted(ref.counterparties),
		() => d.counterparty,
		(v) => (d.counterparty = v)
	)}
</Field>
<Field label="Category" id="{uid}-category">
	{@render named(
		`${uid}-category`,
		sorted(ref.categories),
		() => d.category,
		(v) => (d.category = v)
	)}
</Field>
<Field label="For" id="{uid}-purpose">
	{@render named(
		`${uid}-purpose`,
		sorted(ref.parties),
		() => d.purpose,
		(v) => (d.purpose = v)
	)}
</Field>
{#if creates}
	<Field label="Past payments">
		<label class="choice">
			<input type="checkbox" bind:checked={d.matchPast} />
			Match{#if found !== undefined}, {found} found{/if}
		</label>
	</Field>
{/if}

<style>
	.together {
		display: flex;
		gap: var(--space-1);
	}
	.qty {
		flex: 1;
		min-width: 0;
		text-align: right;
		font-variant-numeric: var(--numeric);
	}
</style>
