<script lang="ts">
	// The fields of a recurring expense or income: added, edited or staged.
	import { api, ok } from '../api/client';
	import { dayName, today } from '../dates';
	import { recurringKinds, UNREAD, type RecurringDraft } from '../views/recurring';
	import { ruleOf } from '../views/repeats';
	import Button from './Button.svelte';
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
	const commodities = $derived(
		[...ref.commodities.values()].sort((a, b) => a.code.localeCompare(b.code))
	);

	const rule = $derived(ruleOf(d.repeats));
	/** The first dates it's due, or why there are none. */
	let dates: string[] = $state([]);
	let wrong: string | null = $state(null);
	$effect(() => {
		const query = { rule: rule ?? '', first_due: d.firstDue };
		let stale = false;
		const timer = setTimeout(async () => {
			let [due, error]: [string[], string | null] = [[], null];
			if (!query.rule) error = UNREAD;
			else if (query.first_due)
				try {
					due = ok(await api.GET('/api/v1/recurring/dates', { params: { query } })).dates;
				} catch (e) {
					error = e instanceof Error ? e.message : String(e);
				}
			if (!stale) [dates, wrong] = [due, error];
		}, 300);
		return () => {
			stale = true;
			clearTimeout(timer);
		};
	});

	/** `Jan 1, Mar 5, May 7…`: with the year where it's a new one. */
	const listed = $derived(
		dates
			.map((x, i) =>
				x.slice(0, 4) === (dates[i - 1] ?? today()).slice(0, 4)
					? dayName(x).split(',')[0]
					: dayName(x)
			)
			.join(', ')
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
{#if d.amounts}
	{@const code = ref.commodities.get(d.commodity)?.code}
	<Field label="Amount" top>
		<div class="amounts">
			{#each d.amounts as a, i (a)}
				<div class="amount">
					<input
						class="qty"
						inputmode="decimal"
						placeholder="0.00"
						bind:value={a.amount}
						aria-label="Amount"
					/>
					<span class="from">
						{code} from <DateField bind:value={a.from} required label="Amount from" />
						<Button
							onclick={() => d.amounts?.splice(i, 1)}
							disabled={d.amounts.length === 1}
							aria-label="Remove amount"
						>
							✕
						</Button>
					</span>
				</div>
			{/each}
		</div>
		<Button onclick={() => d.amounts?.unshift({ from: today(), amount: '' })}>Add amount</Button>
	</Field>
{:else}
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
{/if}
<Field label="First due" id="{uid}-first">
	<DateField id="{uid}-first" bind:value={d.firstDue} required />
</Field>
<Field label="Repeats" id="{uid}-repeats">
	<input
		id="{uid}-repeats"
		bind:value={d.repeats}
		aria-invalid={wrong !== null}
		aria-describedby="{uid}-dates"
	/>
	{#snippet status()}
		<span id="{uid}-dates" class:error={wrong !== null}>{wrong ?? (listed && `${listed}…`)}</span>
	{/snippet}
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
	.amounts {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		max-height: 24rem;
		margin-bottom: var(--space-1);
		overflow-y: auto;
	}
	.amount {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1) var(--space-2);
	}
	.amount .qty {
		flex: 1 1 6rem;
	}
	.from {
		display: flex;
		align-items: center;
		gap: var(--space-2);
	}
	.error {
		color: var(--color-negative);
	}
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
