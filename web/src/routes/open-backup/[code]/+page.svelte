<script lang="ts">
	// `deploy/restore --azure` prints the link to here, and waits.
	import Button from '#lib/components/Button.svelte';
	import { page } from '$app/state';
	import { ApiError } from '#lib/api/client.ts';
	import Brand from '#lib/components/Brand.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import { openBackup } from '#lib/passkeys.ts';

	let busy = $state(false);
	let opened = $state(false);
	let failure: unknown = $state(null);

	async function open() {
		busy = true;
		failure = null;
		try {
			await openBackup(page.params.code ?? '');
			opened = true;
		} catch (e) {
			failure =
				e instanceof ApiError && e.status === 404
					? new Error('This link was used or has expired.')
					: e;
		} finally {
			busy = false;
		}
	}
</script>

<div class="open">
	<h1><Brand /></h1>
	{#if opened}
		<p role="status">Passkey sent. The restore continues in the terminal.</p>
	{:else}
		<p>Your passkey opens the backup from Azure.</p>
		<Button onclick={open} disabled={busy}>Use passkey</Button>
		{#if failure}<Failure error={failure} />{/if}
	{/if}
</div>

<style>
	.open {
		display: flex;
		flex-direction: column;
		gap: var(--space-3);
		max-width: 28rem;
		margin: var(--space-6) auto;
		padding: var(--space-5);
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	p {
		margin: 0;
	}
</style>
