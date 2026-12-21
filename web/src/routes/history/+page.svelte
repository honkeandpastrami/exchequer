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
	import Section from '#lib/components/Section.svelte';
	import { hashQuery } from '#lib/query.ts';
	import { reference, type Reference } from '#lib/reference.ts';
	import { describe, operationTime } from '#lib/views/history.ts';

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

	/** The transaction an operation changed, if just one, to open it. */
	function transaction(op: Operation): string | undefined {
		const ids = new Set(
			op.changes.filter((c) => c.entity === 'transaction').map((c) => c.entity_id)
		);
		const [id] = ids;
		return ids.size === 1 && op.changes.every((c) => c.entity === 'transaction') ? id : undefined;
	}
</script>

<PageHeading>
	<h1>History</h1>
	{#if days}<span class="muted">Undo works for {days} days</span>{/if}
</PageHeading>

{#if entity}
	<p class="showing">
		One item’s history
		<button type="button" class="quiet" onclick={() => goto(resolve('/history'))}>Show all</button>
	</p>
{/if}

<Section label="History" tag="section">
	{#if ref}
		{@const r = ref}
		<ol class="feed">
			{#each items as op (op.id)}
				{@const d = describe(op, r)}
				{@const tx = transaction(op)}
				<li class:undone={!!op.undone}>
					<p class="title"><strong>{d.title}</strong></p>
					{#if d.lines.length}
						<ul class="lines">
							{#each d.lines as line, i (i)}<li>{line}</li>{/each}
						</ul>
					{/if}
					<p class="muted when">
						{op.by ?? 'The server'} · {operationTime(op.at)}
						{#if op.undone}
							· undone by {op.undone.by ?? 'the server'}, {operationTime(op.undone.at)}
						{/if}
					</p>
					<div class="actions">
						{#if op.undoable}
							<button type="button" disabled={busy[op.id]} onclick={() => undo(op)}>
								{busy[op.id] ? 'Undoing…' : 'Undo'}
							</button>
						{:else if !op.undone && op.not_undoable}
							<span class="muted">Can’t be undone: {op.not_undoable}</span>
						{/if}
						{#if tx && !entity}
							<a href={resolve(`/history?entity=${tx}`)}>This transaction’s history</a>
						{/if}
					</div>
					{#if failed[op.id]}<Failure error={failed[op.id]} />{/if}
				</li>
			{:else}
				{#if !loading && !failure}<p class="muted">Nothing to undo.</p>{/if}
			{/each}
		</ol>
	{/if}
	{#if failure}
		<Failure error={failure} />
	{:else if loading}
		<p class="muted">Loading…</p>
	{:else if next}
		{@const cursor = next}
		<p><button class="quiet" onclick={() => load(cursor, entity)}>Load more</button></p>
	{/if}
</Section>

<style>
	.feed {
		display: grid;
		gap: var(--space-4);
		margin: 0;
		padding: 0;
		list-style: none;
	}
	.title,
	.when,
	.showing {
		margin: 0;
	}
	.showing {
		margin-bottom: var(--space-3);
	}
	.when {
		font-size: var(--text-sm);
	}
	.undone .title {
		text-decoration: line-through;
	}
	.lines {
		margin: var(--space-1) 0;
		padding-left: var(--space-4);
		font-size: var(--text-sm);
		overflow-wrap: anywhere;
	}
	.actions {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: var(--space-3);
		margin-top: var(--space-1);
	}
</style>
