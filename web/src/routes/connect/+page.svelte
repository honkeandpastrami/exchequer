<script lang="ts">
	import Button from '#lib/components/Button.svelte';
	import { page } from '$app/state';
	import { api, ok, type Schemas } from '#lib/api/client.ts';
	import Failure from '#lib/components/Failure.svelte';
	import UserName from '#lib/components/UserName.svelte';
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

	const me = api.GET('/api/v1/me').then(ok);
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

<h1>Authorize access</h1>
{#await Promise.all([agent, me])}
	<p class="muted">Loading…</p>
{:then [a, m]}
	{#if answered}
		<p>The answer was sent to <strong>{a.name}</strong>. You can close this page.</p>
	{:else}
		<p>
			<strong>{a.name}</strong> ({a.host}) requests access to Exchequer for
			<UserName name={m.user?.name ?? 'nobody'} />.
		</p>
		<ul>
			<li>
				Access is through MCP: it reads all data in the ledger, and uploads, edits and discards
				files in Imports. It can’t commit them, or change the ledger.
			</li>
			<li>The data it reads leaves this server.</li>
			<li>
				Access ends after {a.idle_days} days without use, or by signing it out in Setup → Security.
			</li>
			{#if a.local}
				<li>The request comes from this computer. The name can’t be verified.</li>
			{:else}
				<li>Approving opens <strong>{a.redirect_host}</strong>.</li>
			{/if}
		</ul>
		<p class="answers">
			<Button onclick={approve} disabled={busy}>Approve</Button>
			<Button onclick={() => leave(a.decline_url)} disabled={busy}>Decline</Button>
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
