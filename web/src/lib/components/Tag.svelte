<script lang="ts">
	// Something that isn't a plain value (docs/ux.md §5), as a tag, so it
	// can't be mistaken for data: none, unknown, or a built-in counterparty
	// such as Cash, apart from one of yours with that name. The size of the
	// text around it. `strong`: the warning colour, for something not set yet.
	let { text, strong = false }: { text: string; strong?: boolean } = $props();
</script>

<span class="tag" class:strong>{text}</span>

<style>
	.tag {
		display: inline-block;
		padding: 0 0.5em;
		border: var(--border-width) solid var(--color-tag-border);
		border-radius: 999px;
		background: var(--color-tag-bg);
		color: var(--color-tag);
		line-height: 1.25;
		text-transform: lowercase;
		white-space: nowrap;
		vertical-align: baseline;
	}
	/* The row's colour says whether it's incomplete. */
	.strong {
		border-color: var(--color-warning);
		background: var(--color-warning-bg);
		color: var(--color-warning);
	}
</style>
