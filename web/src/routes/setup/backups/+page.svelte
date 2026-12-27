<script lang="ts">
	// Whether backups work (design §14.2), and what's stored.
	import { untrack } from 'svelte';
	import { backUp, backups, follow, refresh } from '#lib/backups.svelte.ts';
	import BackupTimeline from '#lib/charts/BackupTimeline.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import Mark from '#lib/components/Mark.svelte';
	import NoValue from '#lib/components/NoValue.svelte';
	import PageHeading from '#lib/components/PageHeading.svelte';
	import { stampName } from '#lib/dates.ts';
	import { current, MOVING, said, size, unmoved } from '#lib/views/backups.ts';

	backups.ended = null;
	refresh();

	const s = $derived(backups.status);
	const status = $derived(s && said(s));
	const running = $derived(!!s?.running);
	/** The request, before the server says it's running. */
	let asking = $state(false);
	let failure: unknown = $state(null);

	async function run(action: () => Promise<void>) {
		failure = null;
		try {
			await action();
		} catch (e) {
			failure = e;
		}
	}

	async function press() {
		asking = true;
		await run(backUp);
		asking = false;
	}

	// One the server started by itself, or from before this page was opened.
	$effect(() => {
		if (running) untrack(() => run(follow));
	});
</script>

<PageHeading>
	<h1>Backups</h1>
	{#if s?.stored || running || asking}
		<div class="now">
			<button class="quiet" onclick={press} disabled={running || asking}>
				{running || asking ? 'Backing up…' : 'Back up now'}
			</button>
			<span class="ended" role="status">
				{#if backups.ended === 'made'}<Mark tone="ok" label="Done" />
				{:else if backups.ended === 'failed'}<Mark tone="error" label="Failed" />{/if}
			</span>
		</div>
	{/if}
</PageHeading>
{#if failure}<Failure error={failure} />{/if}

{#if s && status}
	<div class="card">
		<table class="list">
			<tbody>
				<tr>
					<th scope="row">Status</th>
					<td class="status">
						<Mark tone={status.tone} label="" quiet />
						{status.words}
						{#if unmoved(s)}
							· <a href={MOVING} target="_blank" rel="external noreferrer">How to switch</a>
						{/if}
					</td>
				</tr>
				<tr>
					<th scope="row">Last backup</th>
					<td>
						{#if s.last_backup}
							{stampName(s.last_backup.at)} · {size(s.last_backup.bytes)}
							{#if !s.unsaved_since}· Up to date{/if}
						{:else}<NoValue kind={s.stored ? 'none' : 'unknown'} />{/if}
					</td>
				</tr>
				{#if s.last_failure && current(s)}
					<tr>
						<th scope="row">Error</th>
						<td class="error">{stampName(s.last_failure.at)} · {s.last_failure.error}</td>
					</tr>
				{/if}
				<tr>
					<th scope="row">Stored</th>
					<td>
						{#if s.stored}
							{s.stored.count}
							{s.stored.count === 1 ? 'backup' : 'backups'} · {size(s.stored.bytes)} of
							{size(s.stored.max_bytes)} · kept up to {s.stored.max_age_days} days
						{:else}<NoValue kind="unknown" />{/if}
					</td>
				</tr>
				{#if s.stored}
					<tr>
						<th scope="row">Timeline</th>
						<td class="timeline">
							<BackupTimeline backups={s.backups} maxAge={s.stored.max_age_days} />
						</td>
					</tr>
				{/if}
			</tbody>
		</table>
	</div>
{:else if backups.failure}
	<Failure error={backups.failure} />
{:else}
	<p class="muted">Loading…</p>
{/if}

<style>
	.now {
		display: flex;
		align-items: baseline;
		gap: var(--space-3);
	}
	/* Room for the result: the heading doesn't move when it comes. */
	.ended {
		min-width: 3.5rem;
	}
	.card {
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	th {
		width: 1%;
		white-space: nowrap;
		vertical-align: top;
	}
	tr:last-child th {
		border-bottom: none;
	}
	.status {
		font-weight: var(--weight-strong);
	}
	.timeline {
		padding-right: var(--space-4);
	}
	.error {
		overflow-wrap: anywhere;
	}
</style>
