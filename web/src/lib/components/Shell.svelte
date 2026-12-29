<script lang="ts">
	import Button from './Button.svelte';
	import type { Snippet } from 'svelte';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { api } from '../api/client';
	import { backups, watch } from '../backups.svelte';
	import { signOut } from '../session.svelte';
	import { version } from '../version';
	import { alarming, said } from '../views/backups';
	import Brand from './Brand.svelte';
	import Mark from './Mark.svelte';

	let { children }: { children: Snippet } = $props();

	$effect(watch);
	const alarm = $derived(alarming(backups.status) ? said(backups.status!) : null);

	const current = (route: string) =>
		route === '/' ? page.route.id === '/' : !!page.route.id?.startsWith(route);

	/** Ends a passkey session on the server too; an API token stays valid. */
	async function leave() {
		await api.DELETE('/api/v1/me/session').catch(() => {});
		signOut();
	}

	const sections = [
		{ href: resolve('/'), label: 'Accounts', route: '/' },
		{ href: resolve('/transactions'), label: 'Transactions', route: '/transactions' },
		{ href: resolve('/staging'), label: 'Staging', route: '/staging' },
		{ href: resolve('/recurring'), label: 'Recurring', route: '/recurring' },
		{ href: resolve('/settlement'), label: 'Settlement', route: '/settlement' },
		{ href: resolve('/reports'), label: 'Reports', route: '/reports' },
		{ href: resolve('/history'), label: 'History', route: '/history' },
		{ href: resolve('/setup'), label: 'Setup', route: '/setup' }
	];
</script>

<header class="bar">
	<span class="brand title-2">
		<Brand /> <span class="version small">{#await version() then v}{v}{/await}</span>
	</span>
	<nav>
		{#each sections as s (s.route)}
			<a href={s.href} aria-current={current(s.route) ? 'page' : undefined}>{s.label}</a>
		{/each}
	</nav>
	{#if alarm}
		<a class="alarm" href={resolve('/setup/backups')} title={alarm.words}>
			<Mark tone={alarm.tone} label="Backups" />
		</a>
	{/if}
	<Button onclick={leave}>Sign out</Button>
</header>
<main>
	{@render children()}
</main>

<style>
	.bar {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-2) var(--space-5);
		padding: var(--space-2) var(--gutter);
		background: var(--color-surface);
		border-bottom: var(--border-width) solid var(--color-border);
	}
	.brand {
		font-family: var(--font-display);
		font-weight: var(--weight-strong);
	}
	.version {
		/* Room for X.Y.Z before it arrives: nothing moves. */
		display: inline-block;
		min-width: 6ch;
		font-family: var(--font-ui);
		font-weight: var(--weight-normal);
		color: var(--color-text-muted);
	}
	nav {
		display: flex;
		gap: var(--space-4);
		flex: 1;
		overflow-x: auto;
	}
	/* Narrow screens: brand and sign-out on top, the sections below. */
	@media (max-width: 40rem) {
		nav {
			order: 1;
			flex-basis: 100%;
		}
		.brand {
			flex: 1;
		}
	}
	nav a {
		text-decoration: none;
		color: var(--color-text-muted);
		padding: var(--space-1) 0;
		border-bottom: 2px solid transparent;
	}
	nav a[aria-current='page'] {
		color: var(--color-text);
		border-bottom-color: var(--color-accent);
	}
	.alarm {
		text-decoration: none;
	}
	main {
		max-width: var(--layout-max);
		margin: 0 auto;
		padding: var(--space-5) var(--gutter);
	}
</style>
