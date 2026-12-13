<script lang="ts">
	// Something that isn't a plain value (docs/ux.md §5), as a tag, so it
	// can't be mistaken for data: none, unknown, or a built-in counterparty
	// such as Cash, apart from one of yours with that name. `strong`: dark
	// grey, for something not set yet.
	let { text, strong = false }: { text: string; strong?: boolean } = $props();
</script>

<span class="tag" class:strong>{text}</span>

<style>
	.tag {
		display: inline-block;
		padding: 0 var(--space-1);
		border: var(--border-width) solid var(--color-border);
		border-radius: 999px;
		color: var(--color-text-muted);
		font-size: var(--text-xs);
		line-height: 1.4;
		text-transform: lowercase;
		white-space: nowrap;
		vertical-align: baseline;
	}
	/* The row's colour says whether it's incomplete. */
	.strong {
		border-color: var(--color-text-muted);
		background: var(--color-surface-alt);
		color: var(--color-text);
	}
</style>
