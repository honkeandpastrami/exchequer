<script lang="ts">
	// The form of a staged change to anything but a transaction: a name, an
	// account, a price, a balance check, a month's stipends and funders.
	import { monthName } from '../dates';
	import { accountKinds, commodityKinds, partyKinds } from '../labels';
	import { accountLabel, accountsByOwner } from '../names';
	import { sorted, type Reference } from '../reference';
	import { usd } from '../settlement-currency';
	import {
		changeDraft,
		changeProblems,
		changeSet,
		changeView,
		monthOf,
		type StagedChange
	} from '../views/changes';
	import DateField from './dates/DateField.svelte';
	import Field from './Field.svelte';
	import OpeningBalances from './OpeningBalances.svelte';
	import RowForm from './RowForm.svelte';

	let {
		change: c,
		ref,
		save,
		oncancel
	}: {
		change: StagedChange;
		/** With the names the set creates. */
		ref: Reference;
		save: (set: object) => Promise<void>;
		oncancel: () => void;
	} = $props();

	const uid = $props.id();
	// As it was when the form opened.
	// svelte-ignore state_referenced_locally
	let d = $state(changeDraft(c, usd(ref)?.id ?? ''));
	let tried = $state(false);
	let busy = $state(false);
	let failure: unknown = $state(null);

	const creates = $derived(c.action === 'create');
	const issues = $derived(tried ? changeProblems(c, d, ref) : []);
	const commodities = $derived(
		[...ref.commodities.values()].sort((a, b) => a.code.localeCompare(b.code))
	);
	const code = (id: string) => ref.commodities.get(id)?.code ?? '?';
	const party = (id: string) => ref.parties.get(id)?.name ?? '?';
	const named = $derived(!['price', 'balance_check', 'settlement'].includes(c.entity));

	async function onsave() {
		tried = true;
		if (changeProblems(c, d, ref).length) return;
		busy = true;
		failure = null;
		try {
			await save(changeSet(c, $state.snapshot(d)));
		} catch (e) {
			failure = e;
		}
		busy = false;
	}
</script>

{#snippet choose(
	id: string,
	options: [string, string][],
	get: () => string,
	set: (v: string) => void
)}
	<select {id} required bind:value={get, set}>
		<option value="" disabled>Choose…</option>
		{#each options as [value, text] (value)}<option {value}>{text}</option>{/each}
	</select>
{/snippet}

{#snippet amount(id: string, get: () => string, set: (v: string) => void, unit: string)}
	<span class="amount">
		<input {id} inputmode="decimal" required bind:value={get, set} />
		{unit}
	</span>
{/snippet}

<RowForm label="Edit {changeView(c, ref).title}" {busy} {issues} {failure} {onsave} {oncancel}>
	{#if named}
		<Field label={c.entity === 'commodity' ? 'Code' : 'Name'} id="{uid}-name">
			<input id="{uid}-name" bind:value={d.name} maxlength="100" required />
		</Field>
	{/if}
	{#if c.entity === 'party' && creates}
		<Field label="Kind" id="{uid}-kind">
			{@render choose(
				`${uid}-kind`,
				Object.entries(partyKinds),
				() => d.kind,
				(v) => (d.kind = v)
			)}
		</Field>
	{:else if c.entity === 'commodity'}
		<Field label="Kind" id="{uid}-kind">
			{@render choose(
				`${uid}-kind`,
				Object.entries(commodityKinds),
				() => d.kind,
				(v) => (d.kind = v)
			)}
		</Field>
		<Field label="Decimals" id="{uid}-decimals">
			<input id="{uid}-decimals" type="number" min="0" max="18" required bind:value={d.precision} />
		</Field>
	{:else if c.entity === 'account'}
		{#if creates}
			<Field label="Owner" id="{uid}-owner">
				{@render choose(
					`${uid}-owner`,
					sorted(ref.parties).map((p) => [p.id, p.name]),
					() => d.owner,
					(v) => (d.owner = v)
				)}
			</Field>
		{/if}
		<Field label="Kind" id="{uid}-kind">
			{@render choose(
				`${uid}-kind`,
				Object.entries(accountKinds),
				() => d.kind,
				(v) => (d.kind = v)
			)}
		</Field>
		{#if d.kind !== 'mortgage'}
			<Field label="Liquid" id="{uid}-liquid">
				<input id="{uid}-liquid" type="checkbox" bind:checked={d.liquid} />
			</Field>
		{/if}
		<Field label="Archived" id="{uid}-archived">
			<input id="{uid}-archived" type="checkbox" bind:checked={d.archived} />
		</Field>
		{#if d.kind === 'credit_card'}
			<Field label="Credit limit" id="{uid}-limit">
				<span class="amount">
					<input id="{uid}-limit" inputmode="decimal" placeholder="None" bind:value={d.limit} />
					{code(d.limitCommodity)}
				</span>
			</Field>
		{/if}
		<OpeningBalances
			bind:drafts={d.openings}
			{commodities}
			owed={d.kind === 'credit_card' || d.kind === 'mortgage'}
		/>
	{:else if c.entity === 'price'}
		{#if creates}
			<Field label="Commodity" id="{uid}-base">
				{@render choose(
					`${uid}-base`,
					commodities.map((x) => [x.id, x.code]),
					() => d.base,
					(v) => (d.base = v)
				)}
			</Field>
			<Field label="In" id="{uid}-quote">
				{@render choose(
					`${uid}-quote`,
					commodities.map((x) => [x.id, x.code]),
					() => d.quote,
					(v) => (d.quote = v)
				)}
			</Field>
			<Field label="Date" id="{uid}-date">
				<DateField id="{uid}-date" bind:value={d.date} required />
			</Field>
		{/if}
		<Field label="Price" id="{uid}-rate">
			{@render amount(
				`${uid}-rate`,
				() => d.rate,
				(v) => (d.rate = v),
				code(d.quote)
			)}
		</Field>
	{:else if c.entity === 'balance_check'}
		{#if creates}
			<Field label="Account" id="{uid}-account">
				{@render choose(
					`${uid}-account`,
					accountsByOwner(ref).map((a) => [a.id, accountLabel(a, ref)]),
					() => d.account,
					(v) => (d.account = v)
				)}
			</Field>
			<Field label="Date" id="{uid}-date">
				<DateField id="{uid}-date" bind:value={d.date} required />
			</Field>
			<Field label="Bank" id="{uid}-amount">
				{@render amount(
					`${uid}-amount`,
					() => d.amount,
					(v) => (d.amount = v),
					code(d.commodity)
				)}
			</Field>
		{/if}
		<Field label="Reconcile" id="{uid}-reconcile">
			<input id="{uid}-reconcile" type="checkbox" bind:checked={d.reconcile} />
		</Field>
	{:else if c.entity === 'settlement'}
		<p class="month">{monthName(monthOf(c.id))}</p>
		{#each d.stipends as s, i (s.party_id)}
			<Field label="Stipend for {party(s.party_id)}" id="{uid}-stipend-{i}">
				{@render amount(
					`${uid}-stipend-${i}`,
					() => s.amount,
					(v) => (s.amount = v),
					'USD'
				)}
			</Field>
		{/each}
		{#each d.funders as f, i (f.business_id)}
			<Field label="Funder of {party(f.business_id)}" id="{uid}-funder-{i}">
				{@render choose(
					`${uid}-funder-${i}`,
					sorted(ref.parties)
						.filter((p) => p.kind !== 'business')
						.map((p) => [p.id, p.name]),
					() => f.funder_id,
					(v) => (f.funder_id = v)
				)}
			</Field>
		{/each}
	{/if}
</RowForm>

<style>
	.amount {
		display: flex;
		align-items: center;
		gap: var(--space-2);
	}
	.amount input {
		min-width: 0;
		flex: 1;
	}
	.month {
		margin: 0;
	}
</style>
