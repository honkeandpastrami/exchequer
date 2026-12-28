<script lang="ts">
	import '#lib/theme/tokens.css';
	import '#lib/theme/base.css';
	import Shell from '#lib/components/Shell.svelte';
	import { page } from '$app/state';
	import SignIn from '#lib/components/SignIn.svelte';
	import { session } from '#lib/session.svelte.ts';
	import type { LayoutProps } from './$types';

	let { children }: LayoutProps = $props();
</script>

<svelte:head>
	<title>Exchequer</title>
</svelte:head>

{#if session.token}
	<Shell>{@render children()}</Shell>
{:else if page.route.id === '/invite/[code]' || page.route.id === '/open-backup/[code]'}
	<!-- For someone who can't sign in yet: without a passkey, or on a new server. -->
	{@render children()}
{:else}
	<SignIn />
{/if}
