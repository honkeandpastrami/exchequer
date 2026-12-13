<script lang="ts">
	// One side of a split, typed: an account or someone outside the
	// household, chosen alike from what matches as you type (docs/ux.md §7).
	// Text that's no account is one of your counterparties' names, a new one
	// if none has it. Cash and unknown are tags, offered first: picked,
	// never typed, so one of yours with the same name stays yours. The
	// other built-ins (opening balances, reconciliation) are the app's own,
	// never offered, but shown when a side has one. A tag sits in the box
	// before the cursor; Backspace removes it and typing replaces it.
	import type { Reference } from '../reference';
	import {
		cashId,
		legOf,
		legTag,
		legText,
		OUTSIDE,
		sideChoices,
		UNKNOWN,
		unknownLeg,
		type LegDraft
	} from '../views/editor';
	import Tag from './Tag.svelte';

	let {
		leg,
		set,
		ref,
		id,
		label,
		skip
	}: {
		leg: LegDraft;
		set: (l: LegDraft) => void;
		ref: Reference;
		id: string;
		label: string;
		/** An account not offered: the bank's own. */
		skip?: string;
	} = $props();

	/** Text being typed; `null` while not editing, showing the side. */
	let text: string | null = $state(null);
	/** Whether the text was typed since focusing: else every choice shows. */
	let typed = $state(false);
	let open = $state(false);
	let active = $state(-1);

	const shown = $derived(text ?? legText(leg, ref));
	/** The side as a tag, in the box before the cursor. */
	const tag = $derived(legTag(leg, ref));
	let input: HTMLInputElement;

	type Choice = { text: string; note: string; tag?: boolean; pick: () => void };
	const choices: Choice[] = $derived.by(() => {
		const query = typed ? shown : '';
		const to = (t: string) => () => set(legOf(t, ref));
		const out: Choice[] = [];
		const hit = (t: string) =>
			!query.trim() || t.toLowerCase().includes(query.trim().toLowerCase());
		const cash = cashId(ref);
		const cashName = cash ? ref.counterparties.get(cash)?.name : undefined;
		if (cash && cashName && hit(cashName))
			out.push({
				text: cashName,
				note: 'bills and coins',
				tag: true,
				pick: () => set({ account: OUTSIDE, outside: '', builtin: cash })
			});
		if (hit(UNKNOWN))
			out.push({
				text: UNKNOWN,
				note: 'no one known',
				tag: true,
				pick: () => set(unknownLeg())
			});
		const values: Choice[] = sideChoices(query, ref, skip).map((c) => ({
			text: c.text,
			note: c.kind,
			pick: to(c.text)
		}));
		out.push(...values);
		const exact = values.some((c) => c.text.toLowerCase() === query.trim().toLowerCase());
		if (query.trim() && !exact)
			out.push({ text: query.trim(), note: 'new counterparty', pick: to(query) });
		return out;
	});

	function choose(c: Choice) {
		c.pick();
		text = null;
		typed = false;
		open = false;
		active = -1;
	}

	function keydown(e: KeyboardEvent & { currentTarget: HTMLInputElement }) {
		if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
			e.preventDefault();
			open = true;
			const n = choices.length;
			if (n) active = e.key === 'ArrowDown' ? (active + 1) % n : active <= 0 ? n - 1 : active - 1;
		} else if (e.key === 'Enter' && open && active >= 0 && choices[active]) {
			e.preventDefault();
			choose(choices[active]);
		} else if (e.key === 'Backspace' && tag && !e.currentTarget.value) {
			e.preventDefault();
			set(legOf('', ref));
			active = -1;
		} else if (e.key === 'Escape' && open) {
			e.stopPropagation();
			open = false;
			active = -1;
		}
	}
</script>

<div class="picker">
	<!-- The box: the tag, then the text. A press on the tag focuses the text. -->
	<!-- svelte-ignore a11y_no_static_element_interactions -->
	<div
		class="box"
		onmousedown={(e) => {
			if (e.target !== input) {
				e.preventDefault();
				input.focus();
			}
		}}
	>
		{#if tag}<span aria-hidden="true"><Tag text={tag} strong={tag === UNKNOWN} /></span>{/if}
		<input
			bind:this={input}
			{id}
			role="combobox"
			autocomplete="off"
			aria-label={tag ? `${label}: ${tag}` : label}
			aria-expanded={open && choices.length > 0}
			aria-controls="{id}-list"
			aria-autocomplete="list"
			aria-activedescendant={open && active >= 0 ? `${id}-${active}` : undefined}
			placeholder={tag ? '' : 'Account or counterparty'}
			value={shown}
			onfocus={(e) => {
				text = legText(leg, ref);
				typed = false;
				open = true;
				e.currentTarget.select();
			}}
			oninput={(e) => {
				text = e.currentTarget.value;
				typed = true;
				open = true;
				active = -1;
				set(legOf(text, ref));
			}}
			onblur={() => {
				text = null;
				typed = false;
				open = false;
				active = -1;
			}}
			onkeydown={keydown}
		/>
	</div>
	{#if open && choices.length}
		<ul class="list" id="{id}-list" role="listbox" aria-label={label}>
			{#each choices as c, k (k)}
				<!-- Mousedown, not click: picking mustn't blur the box first. -->
				<li
					id="{id}-{k}"
					role="option"
					aria-selected={k === active}
					class:active={k === active}
					onmousedown={(e) => {
						e.preventDefault();
						choose(c);
					}}
				>
					<span class="text">
						{#if c.tag}<Tag text={c.text} strong={c.text === UNKNOWN} />{:else}{c.text}{/if}
					</span>
					{#if c.note}<span class="note">{c.note}</span>{/if}
				</li>
			{/each}
		</ul>
	{/if}
</div>

<style>
	.picker {
		position: relative;
	}
	/* Drawn like an input; the input inside is bare. */
	.box {
		display: flex;
		align-items: center;
		gap: var(--space-1);
		padding: var(--space-1) var(--space-2);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-sm);
		background: var(--color-surface);
		cursor: text;
	}
	.box:focus-within {
		outline: 2px solid var(--color-focus);
		outline-offset: 2px;
	}
	input {
		flex: 1;
		min-width: 0;
		padding: 0;
		border: none;
		background: transparent;
		outline: none;
	}
	.list {
		position: absolute;
		z-index: 10;
		top: calc(100% + 2px);
		left: 0;
		min-width: 100%;
		width: max-content;
		max-width: min(24rem, 90vw);
		max-height: 16rem;
		margin: 0;
		padding: var(--space-1) 0;
		overflow-y: auto;
		list-style: none;
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-sm);
		box-shadow: var(--shadow-1);
	}
	li {
		display: flex;
		justify-content: space-between;
		gap: var(--space-3);
		padding: var(--space-1) var(--space-2);
		cursor: pointer;
	}
	li:hover,
	li.active {
		background: var(--color-surface-alt);
	}
	.text {
		overflow-wrap: anywhere;
	}
	.note {
		flex: none;
		color: var(--color-text-muted);
	}
</style>
