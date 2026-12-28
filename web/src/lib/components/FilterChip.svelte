<script lang="ts">
	// A filter in use; pressing it removes the filter.
	import Tag from './Tag.svelte';

	let {
		label,
		tag = false,
		onremove
	}: { label: string; tag?: boolean; onremove: () => void } = $props();
</script>

<button type="button" class="chip" aria-label="Remove {label}" onclick={onremove}>
	{#if tag}<Tag text={label} />{:else}{label}{/if}
	<span aria-hidden="true">×</span>
</button>

<style>
	.chip {
		padding: 0 var(--space-2);
		border: var(--border-width) solid var(--color-button-border);
		border-radius: var(--radius-sm);
		background: var(--color-button-bg);
		color: var(--color-button-text);
	}
	.chip:hover {
		border-color: var(--color-button-text);
	}
</style>
