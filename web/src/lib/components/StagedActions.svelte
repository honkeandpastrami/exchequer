<script lang="ts" generics="Choice extends string">
	// What can be done with a staged row, the same buttons in the same order on
	// every one: Add and Omit, Confirmed, Edit. One that doesn't apply is
	// disabled, never left out.
	import type { Snippet } from 'svelte';
	import Button from './Button.svelte';

	let {
		name,
		choices,
		chosen,
		onchoose,
		by,
		confirmed,
		confirmable,
		onconfirm,
		open,
		editable = true,
		ontoggle
	}: {
		/** The row's own, for its radio buttons. */
		name: string;
		choices: { value: Choice; label: string; disabled?: boolean }[];
		chosen?: Choice | null;
		onchoose: (choice: Choice) => void;
		/** Who chose, when it's a suggestion. */
		by?: Snippet;
		confirmed: boolean;
		/** Whether there's something to confirm, or to take back. */
		confirmable: boolean;
		onconfirm: (confirmed: boolean) => void;
		/** Whether its form is open. */
		open: boolean;
		editable?: boolean;
		ontoggle: () => void;
	} = $props();
</script>

<fieldset>
	<legend>On commit</legend>
	{#each choices as c (c.value)}
		<Button choice fill disabled={c.disabled}>
			<input
				type="radio"
				{name}
				value={c.value}
				checked={chosen === c.value}
				disabled={c.disabled}
				onchange={() => onchoose(c.value)}
			/>
			{c.label}
		</Button>
	{/each}
	{@render by?.()}
</fieldset>
<div class="tools">
	<Button choice fill disabled={!confirmable}>
		<input
			name="confirmed"
			type="checkbox"
			checked={confirmed}
			disabled={!confirmable}
			onchange={(e) => onconfirm(e.currentTarget.checked)}
		/>
		Confirmed
	</Button>
	<Button fill aria-expanded={open} disabled={!editable} onclick={ontoggle}>Edit</Button>
</div>

<style>
	fieldset {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		margin: 0;
		padding: 0;
		border: none;
	}
	legend {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip-path: inset(50%);
		white-space: nowrap;
	}
</style>
