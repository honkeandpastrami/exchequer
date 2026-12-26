<script lang="ts">
	// One side of a split: an account with its owner muted before it, a
	// counterparty, a built-in one (Cash…) as a tag, or an unknown outside
	// party (the `unknown` tag).
	import type { Reference } from '../reference';
	import { legName, type Side } from '../views/transactions';
	import NoValue from './NoValue.svelte';
	import Tag from './Tag.svelte';

	let { leg, ref }: { leg: Side; ref: Reference } = $props();

	let account = $derived(leg.account_id ? ref.accounts.get(leg.account_id) : undefined);
	let builtin = $derived(
		leg.counterparty_id ? ref.counterparties.get(leg.counterparty_id)?.system : undefined
	);
</script>

{#if account}<span class="owner">{ref.parties.get(account.owner_id)?.name ?? '?'} ·</span>
	{account.name}{:else if !leg.account_id && !leg.counterparty_id}<NoValue
		kind="unknown"
	/>{:else if builtin}<Tag text={legName(leg, ref)} />{:else}{legName(leg, ref)}{/if}

<style>
	.owner {
		color: var(--color-text-muted);
	}
</style>
