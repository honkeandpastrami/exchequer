<script lang="ts">
	import { page } from '$app/state';
	import { api, ok, type Schemas } from '#lib/api/client.ts';
	import Failure from '#lib/components/Failure.svelte';
	import { hashQuery } from '#lib/query.ts';

	// An AI agent sends people here, through `/oauth/authorize`, to sign in.
	const request = $derived.by((): Schemas['AgentRequest'] => {
		const q = hashQuery(page.url);
		return {
			client_id: q.get('client_id') ?? '',
			redirect_uri: q.get('redirect_uri') ?? '',
			response_type: q.get('response_type') ?? '',
			code_challenge: q.get('code_challenge') ?? '',
			code_challenge_method: q.get('code_challenge_method') ?? '',
			state: q.get('state'),
			resource: q.get('resource')
		};
	});
	let busy = $state(false);
	let answered = $state(false);
	let failure: unknown = $state(null);

	const agent = $derived(api.POST('/api/v1/agents/check', { body: request }).then(ok));

	/** Back to the agent, with the answer. */
	function leave(url: string) {
		answered = true;
		location.assign(url);
	}

	async function approve() {
		busy = true;
		failure = null;
		try {
			leave(ok(await api.POST('/api/v1/agents/approve', { body: request })).redirect_url);
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}
</script>

<h1>Connect an AI agent</h1>
{#await agent}
	<p class="muted">Loading…</p>
{:then a}
	{#if answered}
		<p>The answer was sent to <strong>{a.name}</strong>. You can close this page.</p>
	{:else}
		<p><strong>{a.name}</strong> ({a.host}) is asking to use Exchequer as you.</p>
		<ul>
			<li>It can read everything in the ledger. It can’t edit, delete or commit anything.</li>
			<li>Later releases may let it prepare things for review, such as an import.</li>
			<li>What it reads is sent to the AI provider behind it.</li>
			<li>
				Its access ends after {a.idle_days} days without use, or when it’s signed out in Setup → Security.
			</li>
			{#if a.local}
				<li>The request comes from a program on this computer. Its name can’t be verified.</li>
			{:else}
				<li>Approving opens <strong>{a.redirect_host}</strong>.</li>
			{/if}
		</ul>
		<p class="answers">
			<button type="button" onclick={approve} disabled={busy}>Approve</button>
			<button type="button" class="quiet" onclick={() => leave(a.decline_url)} disabled={busy}>
				Decline
			</button>
		</p>
	{/if}
	{#if failure}<Failure error={failure} />{/if}
{:catch e}
	<Failure error={e} />
{/await}

<style>
	li + li {
		margin-top: var(--space-1);
	}
	.answers {
		display: flex;
		gap: var(--space-2);
		margin-top: var(--space-4);
	}
</style>
