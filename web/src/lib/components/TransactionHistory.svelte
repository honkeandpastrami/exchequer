<script lang="ts">
	// A transaction's history (design §3.1), newest first: each change, who
	// made it and when, what it changed, and a button that puts the
	// transaction back as it was before it. The restore is itself a change,
	// so it can be undone the same way.
	import { api, ok, type Schemas } from '../api/client';
	import type { Reference } from '../reference';
	import { changeLines, changeTime, changeTitle, restoreLabel } from '../views/history';
	import Failure from './Failure.svelte';

	let {
		id,
		etag,
		ref,
		onrestored
	}: {
		id: string;
		/** The ETag the transaction was read with; `null` when it's deleted. */
		etag: string | null;
		ref: Reference;
		/** Restored: the transaction as it is now. */
		onrestored: (tx: Schemas['Transaction']) => void;
	} = $props();

	let changes: Schemas['TransactionChange'][] | null = $state(null);
	let failure: unknown = $state(null);
	let busy = $state(false);

	async function load() {
		failure = null;
		try {
			changes = ok(
				await api.GET('/api/v1/transactions/{id}/history', { params: { path: { id } } })
			);
		} catch (e) {
			failure = e;
		}
	}
	load();

	async function restore(change: string) {
		busy = true;
		failure = null;
		try {
			const tx = ok(
				await api.POST('/api/v1/transactions/{id}/restore', {
					params: { path: { id }, header: etag ? { 'If-Match': etag } : {} },
					body: { change_id: change }
				})
			);
			onrestored(tx);
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}
</script>

<section class="history" aria-label="History">
	<h3>History</h3>
	{#if failure}<Failure error={failure} />{/if}
	{#if changes}
		<ol>
			{#each changes as c (c.id)}
				{@const label = restoreLabel(c)}
				<li>
					<p class="when">
						<strong>{changeTitle(c)}</strong>
						<span class="muted">{changeTime(c.at)}</span>
					</p>
					<ul class="lines">
						{#each changeLines(c, ref) as line, i (i)}<li>{line}</li>{/each}
					</ul>
					{#if label && c.before}
						<button type="button" class="quiet" disabled={busy} onclick={() => restore(c.id)}>
							{label}
						</button>
					{/if}
				</li>
			{/each}
		</ol>
	{:else if !failure}
		<p class="muted">Loading…</p>
	{/if}
</section>

<style>
	.history {
		margin-top: var(--space-3);
	}
	h3 {
		margin: 0 0 var(--space-2);
		font-size: var(--text-sm);
	}
	ol {
		display: grid;
		gap: var(--space-3);
		margin: 0;
		padding: 0;
		list-style: none;
	}
	.when {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2);
		margin: 0;
	}
	.lines {
		margin: var(--space-1) 0;
		padding-left: var(--space-4);
		font-size: var(--text-sm);
		overflow-wrap: anywhere;
	}
</style>
