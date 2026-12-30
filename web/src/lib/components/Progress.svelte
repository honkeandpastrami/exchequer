<script lang="ts">
	// How far something is: every progress bar.
	let {
		words,
		done,
		total,
		of
	}: { words: string; done: number; /** 0: not known. */ total: number; of?: string | null } =
		$props();
</script>

<div class="progress">
	{#if of}<strong>{of}</strong>{/if}
	<span>{words}</span>
	<progress aria-label={words} max={total || undefined} value={total ? done : undefined}></progress>
</div>

<style>
	.progress {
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
