<script lang="ts">
	// How far a job is.
	import type { Schemas } from '#lib/api/client.ts';
	import Progress from '#lib/components/Progress.svelte';
	import { jobWords } from '#lib/views/jobs.ts';

	let { job }: { job: Schemas['Job'] } = $props();
</script>

<Progress words={jobWords(job)} done={job.done} total={job.total} of={job.file_name} />
