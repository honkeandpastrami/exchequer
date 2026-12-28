<script lang="ts">
	// Every button in the app, with one look. It takes no class or style, so
	// they can't drift apart; ESLint rejects a plain `<button>`. With `href` it's
	// a link; with `choice`, the label of the checkbox, radio or file input in it.
	import type { Snippet } from 'svelte';
	import type { HTMLButtonAttributes } from 'svelte/elements';

	type Look = {
		children: Snippet;
		/** It deletes, revokes or discards something. */
		danger?: boolean;
		/** As wide as its column, its text at the left: a row's actions. */
		fill?: boolean;
	};
	type Props = Look &
		(
			| ({ href: string; choice?: never; element?: never } & { disabled?: never })
			| { choice: true; href?: never; element?: never; disabled?: boolean }
			| (Omit<HTMLButtonAttributes, 'class' | 'style'> & {
					href?: never;
					choice?: never;
					/** The button drawn, to place something next to it. */
					element?: HTMLButtonElement;
			  })
		);

	let {
		children,
		danger = false,
		fill = false,
		href,
		choice,
		disabled,
		element = $bindable(),
		...rest
	}: Props = $props();
</script>

{#if href !== undefined}
	<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- the caller resolves it -->
	<a class="button" class:danger class:fill {href}>{@render children()}</a>
{:else if choice}
	<label class="button" class:danger class:fill class:disabled>{@render children()}</label>
{:else}
	<button
		bind:this={element}
		type="button"
		{...rest}
		{disabled}
		class="button"
		class:danger
		class:fill
	>
		{@render children()}
	</button>
{/if}

<style>
	.button {
		--ink: var(--color-button-text);
		--fill: var(--color-button-bg);
		--edge: var(--color-button-border);
		--active: var(--color-button-active);
		display: inline-flex;
		align-items: center;
		justify-content: center;
		gap: var(--space-2);
		padding: var(--space-1) var(--space-3);
		border: var(--border-width) solid var(--edge);
		border-radius: var(--radius-sm);
		background: var(--fill);
		color: var(--ink);
		font-weight: var(--weight-strong);
		text-decoration: none;
		cursor: pointer;
	}
	.danger {
		--ink: var(--color-danger-text);
		--fill: var(--color-danger-bg);
		--edge: var(--color-danger-border);
		--active: var(--color-danger-active);
	}
	/* A currency in it reads in its color. */
	.button :global(.code) {
		color: inherit;
	}
	.button :global(input) {
		accent-color: var(--ink);
	}
	.fill {
		width: 100%;
		justify-content: start;
	}
	.button:hover,
	.button[aria-expanded='true'],
	.button:has(:global(input:checked)) {
		border-color: var(--ink);
		background: var(--active);
	}
	.button:focus-within {
		outline: 2px solid var(--color-focus);
		outline-offset: 2px;
	}
	.button:disabled,
	.disabled {
		border-color: var(--edge);
		background: var(--fill);
		opacity: 0.6;
		cursor: default;
	}
	/* The label is the button: the file input itself isn't drawn. */
	.button :global(input[type='file']) {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip-path: inset(50%);
	}
</style>
