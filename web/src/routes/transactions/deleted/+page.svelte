<script lang="ts">
	// Deleted transactions (design §3.1), most recently deleted first, each as
	// it was. Restore brings one back as it was, with its ID, batch and bank
	// rows; nothing else in the ledger changes.
	import { resolve } from '$app/paths';
	import { api, ok, type Schemas } from '#lib/api/client.ts';
	import Failure from '#lib/components/Failure.svelte';
	import PageHeading from '#lib/components/PageHeading.svelte';
	import Section from '#lib/components/Section.svelte';
	import { dayName } from '#lib/dates.ts';
	import { reference, type Reference } from '#lib/reference.ts';
	import { changeTime, changeTitle, splitLine } from '#lib/views/history.ts';

	type Deleted = Schemas['DeletedTransaction'];

	let ref: Reference | null = $state(null);
	let items: Deleted[] = $state([]);
	let next: string | null = $state(null);
	let loading = $state(false);
	let failure: unknown = $state(null);
	/** Per transaction: restoring it, or what restoring it did. */
	let restoring: Record<string, boolean> = $state({});
	let restored: Record<string, true> = $state({});
	let failed: Record<string, unknown> = $state({});

	async function load(cursor: string | null) {
		loading = true;
		failure = null;
		try {
			const [r, page] = await Promise.all([
				reference(),
				api.GET('/api/v1/deleted-transactions', {
					params: { query: { limit: 100, cursor: cursor ?? undefined } }
				})
			]);
			ref = r;
			const p = ok(page);
			items = cursor ? [...items, ...p.items] : p.items;
			next = p.next_cursor ?? null;
		} catch (e) {
			failure = e;
		} finally {
			loading = false;
		}
	}
	load(null);

	async function restore(d: Deleted) {
		restoring[d.id] = true;
		delete failed[d.id];
		try {
			ok(
				await api.POST('/api/v1/transactions/{id}/restore', {
					params: { path: { id: d.id } },
					body: { change_id: d.change_id }
				})
			);
			restored[d.id] = true;
		} catch (e) {
			failed[d.id] = e;
		} finally {
			restoring[d.id] = false;
		}
	}
</script>

<PageHeading>
	<h1>Deleted transactions</h1>
	<a href={resolve('/transactions')}>Transactions</a>
</PageHeading>

<Section label="Deleted transactions" tag="section">
	{#if ref}
		{@const r = ref}
		<ol class="deleted">
			{#each items as d (d.id)}
				<li>
					<p class="what">
						<strong>{dayName(d.transaction.date)} {d.transaction.description}</strong>
					</p>
					<ul class="lines">
						{#each d.transaction.splits as s, i (i)}<li>{splitLine(s, r)}</li>{/each}
					</ul>
					<p class="muted when">
						{changeTitle({ action: 'delete', by: d.by })} · {changeTime(d.deleted_at)}
					</p>
					{#if restored[d.id]}
						<p>
							Restored. <a href={resolve('/transactions/[id]', { id: d.id })}>Open it</a>
						</p>
					{:else}
						<button type="button" disabled={restoring[d.id]} onclick={() => restore(d)}>
							{restoring[d.id] ? 'Restoring…' : 'Restore'}
						</button>
						{#if failed[d.id]}<Failure error={failed[d.id]} />{/if}
					{/if}
				</li>
			{:else}
				{#if !loading && !failure}<p class="muted">No deleted transactions.</p>{/if}
			{/each}
		</ol>
	{/if}
	{#if failure}
		<Failure error={failure} />
	{:else if loading}
		<p class="muted">Loading…</p>
	{:else if next}
		{@const cursor = next}
		<p><button class="quiet" onclick={() => load(cursor)}>Load more</button></p>
	{/if}
</Section>

<style>
	.deleted {
		display: grid;
		gap: var(--space-4);
		margin: 0;
		padding: 0;
		list-style: none;
	}
	.what,
	.when {
		margin: 0;
	}
	.when {
		font-size: var(--text-sm);
	}
	.lines {
		margin: var(--space-1) 0;
		padding-left: var(--space-4);
		font-size: var(--text-sm);
		overflow-wrap: anywhere;
	}
</style>
