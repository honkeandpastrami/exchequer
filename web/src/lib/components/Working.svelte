<script lang="ts">
	// How far a page's operations are, and why one failed: every progress bar.
	import { api } from '#lib/api/client.ts';
	import Button from '#lib/components/Button.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import type { Of, Tasks } from '#lib/tasks.svelte.ts';
	import { jobWords } from '#lib/views/jobs.ts';

	let { tasks, ...of }: { tasks: Tasks } & Of = $props();

	/** Asked to stop: it does when it's done with the part it's at. */
	let stopping: string | null = $state(null);
	async function stop(id: string) {
		stopping = id;
		const r = await api.DELETE('/api/v1/jobs/{id}', { params: { path: { id } } }).catch(() => null);
		if (!r?.response.ok) stopping = null;
	}
</script>

{#each tasks.jobs(of) as job (job.id)}
	{@const words = jobWords(job)}
	<div class="working">
		<div>
			{#if job.file_name}<strong>{job.file_name}</strong>{/if}
			<span>{words}</span>
			<progress
				aria-label={words}
				max={job.total || undefined}
				value={job.total ? job.done : undefined}
			></progress>
		</div>
		{#if job.stops}<Button danger disabled={stopping === job.id} onclick={() => stop(job.id)}>
				Stop
			</Button>{/if}
	</div>
{/each}
{#each tasks.failed(of) as f, i (i)}
	{#if f.task.file}<strong>{f.task.file}</strong>{/if}
	<Failure error={f.error} />
{/each}

<style>
	.working {
		display: flex;
		align-items: center;
		gap: var(--space-3);
		margin: var(--space-3) 0;
		font-variant-numeric: var(--numeric);
	}
	.working > div {
		display: flex;
		flex: 1;
		flex-direction: column;
		gap: var(--space-1);
		min-width: 0;
		overflow-wrap: anywhere;
	}
	progress {
		width: 100%;
		accent-color: var(--color-accent);
	}
</style>
