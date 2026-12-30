<script lang="ts">
	// How far an operation that takes a while is.
	import type { Schemas } from '#lib/api/client.ts';
	import { jobWords } from '#lib/views/jobs.ts';

	let { job }: { job: Schemas['Job'] } = $props();
	const words = $derived(jobWords(job));
</script>

<div class="working">
	{#if job.file_name}<strong>{job.file_name}</strong>{/if}
	<span>{words}</span>
	<progress aria-label={words} max={job.total || undefined} value={job.total ? job.done : undefined}
	></progress>
</div>

<style>
	.working {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		margin: var(--space-3) 0;
		overflow-wrap: anywhere;
		font-variant-numeric: var(--numeric);
	}
	progress {
		width: 100%;
		accent-color: var(--color-accent);
	}
</style>
