<script lang="ts">
	// A staged change in review, as a row like the bank rows': what it is,
	// whether it's new, edited or deleted, its values (an edit's old ones next
	// to the new), and what to do with it. A new one is added or omitted; an
	// edit or a deletion can only be omitted.
	import type { Reference } from '../reference';
	import {
		actionNames,
		changeKey,
		changeView,
		transactionOf,
		type StagedChange
	} from '../views/changes';
	import { states } from '../views/staging';
	import ChangeForm from './ChangeForm.svelte';
	import Quantities from './Quantities.svelte';
	import RowStatus from './RowStatus.svelte';
	import SuggestionBadge from './SuggestionBadge.svelte';
	import TransactionForm from './TransactionForm.svelte';
	import TransactionRow from './TransactionRow.svelte';
	import Values from './Values.svelte';

	let {
		change: c,
		ref,
		open,
		ontoggle,
		onset,
		onsave
	}: {
		change: StagedChange;
		/** With the names the set creates. */
		ref: Reference;
		open: boolean;
		ontoggle: () => void;
		/** Omit it or not, confirm it or not. */
		onset: (edit: { omitted?: boolean; confirmed?: boolean }) => void;
		/** Save its form: what it sets, and the counterparties it adds. */
		onsave: (set: object, fresh: { id: string; name: string }[]) => Promise<void>;
	} = $props();

	const key = $derived(changeKey(c));
	const view = $derived(changeView(c, ref));
</script>

{#snippet description()}
	{#if view.noun}<span class="tag small">{view.noun}</span>{/if}{view.title}
{/snippet}
{#snippet amount()}<Quantities items={view.amount} />{/snippet}
{#snippet status()}
	<RowStatus
		tone={states[c.state].tone}
		state={states[c.state].label}
		words={actionNames[c.action]}
	>
		{#if c.agent && c.state !== 'omitted'}
			<SuggestionBadge
				suggestion={{
					account_id: '',
					suggester: c.agent,
					confidence: 0,
					confident: true,
					reason: 'set this'
				}}
				compact
			/>
		{/if}
	</RowStatus>
	{#if c.problem && !c.omitted}<p class="why">{c.problem}</p>{/if}
{/snippet}
{#snippet values()}
	<Values>
		{#each view.values as v (v.name)}
			<dt>{v.name}</dt>
			<dd>
				{#if v.from !== undefined}<s class="muted">{v.from}</s> →{/if}
				{v.value}
			</dd>
			<dd class="aside"></dd>
		{/each}
	</Values>
{/snippet}
{#snippet actions()}
	{#if c.action === 'create'}
		<fieldset class="options">
			<legend>On commit</legend>
			{#each [false, true] as omitted (omitted)}
				<label class="box">
					<input
						type="radio"
						name="change-{key}"
						value={omitted ? 'omit' : 'add'}
						checked={c.omitted === omitted}
						onchange={() => onset({ omitted })}
					/>
					{omitted ? 'Omit' : 'Add'}
				</label>
			{/each}
		</fieldset>
	{/if}
	<div class="tools">
		{#if c.action !== 'create'}
			<label class="box">
				<input
					type="checkbox"
					value="omitted"
					checked={c.omitted}
					onchange={(e) => onset({ omitted: e.currentTarget.checked })}
				/>
				Omit
			</label>
		{/if}
		{#if c.state === 'unconfirmed' || (c.confirmed && !c.omitted)}
			<label class="box">
				<input
					type="checkbox"
					value="confirmed"
					checked={c.confirmed}
					onchange={(e) => onset({ confirmed: e.currentTarget.checked })}
				/>
				Confirmed
			</label>
		{/if}
		{#if c.action !== 'delete'}
			<button class="box" aria-expanded={open} onclick={ontoggle}>Edit</button>
		{/if}
	</div>
{/snippet}
{#snippet form()}
	{#if c.entity === 'transaction'}
		<TransactionForm
			id={null}
			staged={{ tx: transactionOf(c), ref, save: onsave }}
			onclose={ontoggle}
		/>
	{:else}
		<ChangeForm change={c} {ref} save={(set) => onsave(set, [])} oncancel={ontoggle} />
	{/if}
{/snippet}
<TransactionRow
	id="change-{key}"
	label="{actionNames[c.action]}: {view.noun ?? 'Transaction'} {view.title}"
	date={view.date}
	tone={states[c.state].tone}
	muted={c.omitted}
	{description}
	{amount}
	{status}
	values={view.values.length ? values : undefined}
	{actions}
	form={open ? form : undefined}
/>

<style>
	.tag {
		margin-right: var(--space-2);
		padding: 0 var(--space-2);
		border-radius: var(--radius-sm);
		background: var(--color-surface-alt);
		color: var(--color-text-muted);
	}
	.why {
		margin: 0;
		color: var(--color-negative);
	}
	.options {
		display: flex;
		flex-direction: column;
		gap: var(--space-1);
		margin: 0;
		padding: 0;
		border: none;
	}
	.options legend {
		position: absolute;
		width: 1px;
		height: 1px;
		overflow: hidden;
		clip-path: inset(50%);
		white-space: nowrap;
	}
</style>
