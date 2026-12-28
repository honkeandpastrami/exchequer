<script lang="ts">
	// A staged change in review, as a row like the bank rows': what it is,
	// whether it's new, edited or deleted, its values (an edit's old ones next
	// to the new), and what to do with it.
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
	import StagedActions from './StagedActions.svelte';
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

{#snippet description()}{view.title}{/snippet}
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
	<StagedActions
		name="change-{key}"
		choices={[
			{ value: 'add', label: 'Add' },
			{ value: 'omit', label: 'Omit' }
		]}
		chosen={c.omitted ? 'omit' : 'add'}
		onchoose={(choice) => onset({ omitted: choice === 'omit' })}
		confirmed={c.confirmed && !c.omitted}
		confirmable={c.state === 'unconfirmed' || (c.confirmed && !c.omitted)}
		onconfirm={(confirmed) => onset({ confirmed })}
		{open}
		editable={c.action !== 'delete'}
		{ontoggle}
	/>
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
	kind={view.noun}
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
	.why {
		margin: 0;
		color: var(--color-negative);
	}
</style>
