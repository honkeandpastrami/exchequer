<script lang="ts">
	// A user of this server, as a chip: apart from what acts for them, whose
	// name is any text it gives.
	let { name }: { name: string } = $props();
</script>

<span class="user">
	<svg viewBox="0 0 16 16" aria-hidden="true">
		<circle cx="8" cy="5" r="3" />
		<path d="M2 14.5c0-3.3 2.7-5.5 6-5.5s6 2.2 6 5.5z" />
	</svg>{name}
</span>

<style>
	.user {
		display: inline-flex;
		align-items: center;
		gap: 0.35em;
		padding: 0 0.6em 0 0.45em;
		border: var(--border-width) solid var(--color-border);
		border-radius: 999px;
		background: var(--color-bg);
		line-height: 1.5;
		white-space: nowrap;
	}
	svg {
		width: 0.8em;
		height: 0.8em;
		fill: currentColor;
		opacity: 0.6;
	}
</style>
