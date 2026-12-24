<script lang="ts">
	// Whether backups work (design §14.2), and what's stored.
	import { backups, refresh } from '#lib/backups.svelte.ts';
	import Failure from '#lib/components/Failure.svelte';
	import Mark from '#lib/components/Mark.svelte';
	import NoValue from '#lib/components/NoValue.svelte';
	import { stampName } from '#lib/dates.ts';
	import { said, size } from '#lib/views/backups.ts';

	refresh();

	const s = $derived(backups.status);
	const status = $derived(s && said(s));
</script>

<h1>Backups</h1>

{#if s && status}
	<div class="card">
		<table class="list">
			<tbody>
				<tr>
					<th scope="row">Status</th>
					<td class="status"><Mark tone={status.tone} label="" quiet /> {status.words}</td>
				</tr>
				<tr>
					<th scope="row">Last backup</th>
					<td>
						{#if s.last_backup}
							{stampName(s.last_backup.at)} · {size(s.last_backup.bytes)}
						{:else}<NoValue kind={s.stored ? 'none' : 'unknown'} />{/if}
					</td>
				</tr>
				<tr>
					<th scope="row">Last failure</th>
					<td class="error">
						{#if s.last_failure}
							{stampName(s.last_failure.at)} · {s.last_failure.error}
						{:else}<NoValue kind={s.stored ? 'none' : 'unknown'} />{/if}
					</td>
				</tr>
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
	.error {
		overflow-wrap: anywhere;
	}
</style>
