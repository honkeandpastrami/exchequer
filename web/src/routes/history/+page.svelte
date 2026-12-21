<script lang="ts">
	// History (design §3.1): recent deletes of any kind and edits of
	// transactions, newest first, each with Undo. What's older than the undo
	// window is gone. `?entity=<id>` shows only what changed one thing.
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { api, ok, type Schemas } from '#lib/api/client.ts';
	import Failure from '#lib/components/Failure.svelte';
	import PageHeading from '#lib/components/PageHeading.svelte';
	import Quantities from '#lib/components/Quantities.svelte';
	import RowStatus from '#lib/components/RowStatus.svelte';
	import Section from '#lib/components/Section.svelte';
	import TransactionRow from '#lib/components/TransactionRow.svelte';
	import Values from '#lib/components/Values.svelte';
	import { hashQuery } from '#lib/query.ts';
	import { reference, type Reference } from '#lib/reference.ts';
	import { rowOf } from '#lib/views/history.ts';

	type Operation = Schemas['Operation'];

	let entity = $derived(hashQuery(page.url).get('entity') ?? undefined);
	let ref: Reference | null = $state(null);
	let items: Operation[] = $state([]);
	let days: number | null = $state(null);
	let next: string | null = $state(null);
	let loading = $state(false);
	let failure: unknown = $state(null);
	/** Per operation: undoing it, or why that failed. */
	let busy: Record<number, boolean> = $state({});
	let failed: Record<number, unknown> = $state({});

	async function load(cursor: string | null, only: string | undefined) {
		loading = true;
		failure = null;
		try {
			const [r, res] = await Promise.all([
				reference(),
				api.GET('/api/v1/history', {
					params: { query: { entity_id: only, cursor: cursor ?? undefined } }
				})
			]);
			ref = r;
			const p = ok(res);
			items = cursor ? [...items, ...p.items] : p.items;
			days = p.undo_days;
			next = p.next_cursor ?? null;
		} catch (e) {
			failure = e;
		} finally {
			loading = false;
		}
	}
	$effect(() => {
		load(null, entity);
	});

	async function undo(op: Operation) {
		busy[op.id] = true;
		delete failed[op.id];
		try {
			const r = await api.POST('/api/v1/history/{id}/undo', {
				params: { path: { id: op.id } }
			});
			if (r.error) ok(r);
			await load(null, entity);
		} catch (e) {
			failed[op.id] = e;
		} finally {
			busy[op.id] = false;
		}
	}
</script>

<PageHeading>
	<h1>History</h1>
	{#if days}<span class="muted">Undo works for {days} days</span>{/if}
</PageHeading>

{#if entity}
	<p class="showing">
		One transaction’s history
		<button type="button" class="quiet" onclick={() => goto(resolve('/history'))}>Show all</button>
	</p>
{/if}

<Section label="History" tag="section">
	<div class="table">
		{#if ref}
			{@const r = ref}
			{#each items as op (op.id)}
				{@render entry(op, r)}
			{:else}
				{#if !loading && !failure}<p class="muted none">Nothing to undo.</p>{/if}
			{/each}
		{/if}
		{#if failure}
			<div class="foot"><Failure error={failure} /></div>
		{:else if loading}
			<p class="muted foot">Loading…</p>
		{:else if next}
			{@const cursor = next}
			<p class="foot">
				<button class="quiet" onclick={() => load(cursor, entity)}>Load more</button>
			</p>
		{/if}
	</div>
</Section>

{#snippet entry(op: Operation, r: Reference)}
	{@const row = rowOf(op, r)}
	{#snippet description()}
		{#if row.noun}<span class="tag">{row.noun}</span>{/if}{row.title}
	{/snippet}
	{#snippet amount()}<Quantities items={row.amount} />{/snippet}
	{#snippet status()}
		<RowStatus tone={row.tone} state={row.words} words={row.words}>{row.by}</RowStatus>
		{#if !op.undoable && !op.undone && op.not_undoable}
			<p class="muted why">Can’t be undone: {op.not_undoable}</p>
		{/if}
	{/snippet}
	{#snippet values()}
		<Values>
			{#each row.values as v, i (i)}
				<dt>{v.name}</dt>
				<dd>
					{#if v.from !== undefined}<span><s class="muted">{v.from}</s> →</span>{/if}
					{v.value}
				</dd>
				<dd class="aside"></dd>
			{/each}
		</Values>
	{/snippet}
	{#snippet actions()}
		<div class="tools">
			{#if op.undoable}
				<button class="box" disabled={busy[op.id]} onclick={() => undo(op)}>
					{busy[op.id] ? 'Undoing…' : 'Undo'}
				</button>
			{/if}
			{#if row.transaction && !entity}
				<a class="box" href={resolve(`/history?entity=${row.transaction}`)}>History</a>
			{/if}
		</div>
	{/snippet}
	{#snippet failedForm()}<Failure error={failed[op.id]} />{/snippet}
	<TransactionRow
		label="{row.words}: {row.title}, {row.by}"
		date={row.date}
		tone={row.tone}
		muted={!!op.undone}
		{description}
		{amount}
		{status}
		values={row.values.length ? values : undefined}
		{actions}
		form={failed[op.id] ? failedForm : undefined}
	/>
{/snippet}

<style>
	.table {
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	.showing,
	.why {
		margin: 0;
	}
	.showing {
		margin-bottom: var(--space-3);
	}
	.none,
	.foot {
		margin: 0;
		padding: var(--space-3);
	}
	.foot {
		border-top: var(--border-width) solid var(--color-border);
	}
	.tag {
		margin-right: var(--space-2);
		padding: 0 var(--space-2);
		border-radius: var(--radius-sm);
		background: var(--color-surface-alt);
		color: var(--color-text-muted);
		font-size: var(--text-xs);
	}
	a.box {
		text-decoration: none;
	}
</style>
