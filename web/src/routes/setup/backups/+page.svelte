<script lang="ts">
	// Whether backups work, and what's stored.
	import Button from '#lib/components/Button.svelte';
	import { untrack } from 'svelte';
	import type { Schemas } from '#lib/api/client.ts';
	import { backUp, backups, follow, refresh } from '#lib/backups.svelte.ts';
	import BackupTimeline from '#lib/charts/BackupTimeline.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import Mark from '#lib/components/Mark.svelte';
	import NoValue from '#lib/components/NoValue.svelte';
	import PageHeading from '#lib/components/PageHeading.svelte';
	import { stampName } from '#lib/dates.ts';
	import { lockBackups } from '#lib/passkeys.ts';
	import { timeOf } from '#lib/views/history.ts';
	import { marks, reason, said, size, START } from '#lib/views/backups.ts';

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

{#snippet stored(of: Schemas['StoredBackups'], one: string, many: string)}
	{of.count}
	{of.count === 1 ? one : many} · {size(of.bytes)} of {size(of.max_bytes)} · kept up to {of.max_age_days}
	days
{/snippet}

<PageHeading>
	<h1>Backups</h1>
	{#if s?.stored || running || asking}
		<Button onclick={press} disabled={running || asking}>Back up now</Button>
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
						<span role="status">
							{#if running && s.stored}
								<Mark tone="progress" label="" quiet /> Backing up…
							{:else}
								<Mark tone={status.tone} label="" quiet />
								{status.words}
								{#if reason(s)}
									<span class="reason">· {reason(s)}</span>
								{/if}
							{/if}
						</span>
						{#if s.state === 'copies_need_passkey'}
							<Button onclick={() => run(lockBackups)}>Use passkey</Button>
						{/if}
						{#if s.state === 'off'}
							· <a href={START} target="_blank" rel="external noreferrer">How to start it</a>
						{/if}
					</td>
				</tr>
				<tr>
					<th scope="row">Newest</th>
					<td>
						{#if s.last_backup}
							{stampName(s.last_backup.at)}, {timeOf(s.last_backup.at)} · {size(
								s.last_backup.bytes
							)}
							{#if !s.unsaved_since}· Up to date{/if}
						{:else}<NoValue kind={s.stored ? 'none' : 'unknown'} />{/if}
					</td>
				</tr>
				<tr>
					<th scope="row">Stored</th>
					<td>
						{#if s.stored}
							{@render stored(s.stored, 'backup', 'backups')}
						{:else}<NoValue kind="unknown" />{/if}
					</td>
				</tr>
				{#if s.copies}
					<tr>
						<th scope="row">Stored in Azure</th>
						<td>
							{@render stored(s.copies.stored, 'copy', 'copies')}
							{#if s.copies.failure && s.state !== 'copy_overdue' && s.state !== 'copies_link_expired'}
								<span class="reason">· {s.copies.failure.error}</span>
							{/if}
						</td>
					</tr>
				{/if}
				{#if s.stored}
					<tr>
						<th scope="row">Timeline</th>
						<td class="timeline">
							<BackupTimeline
								backups={marks(s)}
								maxAge={Math.max(s.stored.max_age_days, s.copies?.stored.max_age_days ?? 0)}
							/>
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
	.reason {
		font-weight: var(--weight-normal);
		overflow-wrap: anywhere;
	}
</style>
