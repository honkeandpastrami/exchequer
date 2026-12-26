<script lang="ts">
	// Who did something: a user, or what acted for them ("Claude Code for"
	// a user), as it calls itself.
	import type { Schemas } from '../api/client';
	import UserName from './UserName.svelte';

	let { who }: { who: Schemas['Who'] } = $props();
</script>

{#if who.via}{who.via}<span class="muted for">for</span>{/if}{#if who.by}<UserName
		name={who.by}
	/>{:else}the server{/if}

<style>
	.for {
		margin: 0 0.35em;
	}
</style>
