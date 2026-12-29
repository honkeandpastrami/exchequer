<script lang="ts">
	// What local AI learns from, as a file.
	import { api, ok } from '#lib/api/client.ts';
	import Button from '#lib/components/Button.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import PageHeading from '#lib/components/PageHeading.svelte';

	let busy = $state(false);
	let failure: unknown = $state(null);

	async function download() {
		busy = true;
		failure = null;
		try {
			const labeled = ok(await api.GET('/api/v1/suggesters/labeled'));
			const url = URL.createObjectURL(
				new Blob([JSON.stringify(labeled)], { type: 'application/json' })
			);
			const a = document.createElement('a');
			a.href = url;
			a.download = 'exchequer-labeled-history.json';
			a.click();
			// Safari reads it after the click.
			setTimeout(() => URL.revokeObjectURL(url), 60_000);
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}
</script>

<PageHeading>
	<h1>AI</h1>
	<Button onclick={download} disabled={busy}>Download labeled history</Button>
</PageHeading>
{#if failure}<Failure error={failure} />{/if}
<p class="muted">
	Your transactions with their bank text, counterparty, category, purpose and recurring item, and
	what AI suggested for each.
</p>
