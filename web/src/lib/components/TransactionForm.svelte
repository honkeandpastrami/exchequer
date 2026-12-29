<script lang="ts">
	// One transaction's form, opened in place: under its row to edit it, or at
	// the top of the list to add one (blank, or like an existing one).
	import Button from './Button.svelte';
	import { usd } from '../settlement-currency';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { transactionsPath } from '#lib/filters.ts';
	import { api, done, ok, type Schemas } from '../api/client';
	import Failure from './Failure.svelte';
	import Field from './Field.svelte';
	import RowForm from './RowForm.svelte';
	import RowStatus from './RowStatus.svelte';
	import SplitLines from './SplitLines.svelte';
	import Tags from './Tags.svelte';
	import { dayName, today } from '../dates';
	import DateField from './dates/DateField.svelte';
	import { forgetReference, reference, sorted, type Reference } from '../reference';
	import {
		blankDraft,
		fromTransaction,
		newCounterparties,
		preview,
		problems,
		toRequest,
		type Draft
	} from '../views/editor';
	import { newNames, withNames } from '../views/changes';

	type Transaction = Schemas['Transaction'];
	type NewName = { id: string; name: string };

	let {
		id,
		copy,
		account,
		staged,
		onclose,
		oncopy
	}: {
		/** The transaction to edit, or `null` for a new one. */
		id: string | null;
		/** A new one: like this transaction, until changed (`differsFrom`). */
		copy?: string;
		/** A new one: from this account. */
		account?: string;
		/** A transaction in a set: what the form starts from, and what saves it,
		 * with the counterparties it adds. */
		staged?: {
			tx: Transaction;
			ref: Reference;
			save: (body: Schemas['NewTransaction'], fresh: NewName[]) => Promise<void>;
		};
		/** Closed: saved as `saved`, deleted, or neither (Cancel). */
		onclose: (change?: { saved?: Transaction; deleted?: true }) => void;
		/** Copy as new, asked from an existing transaction. */
		oncopy?: (id: string) => void;
	} = $props();
	let creating = $derived(id === null && !staged);
	const uid = $props.id();

	let ref: Reference | null = $state(null);
	let draft: Draft | null = $state(null);
	let tx: Transaction | null = $state(null);
	/** The transaction a new one was copied from, as it was. */
	let original: Draft | null = $state(null);
	let etag = $state('');
	// Shown from the first save on, and updated as the draft changes.
	let tried = $state(false);
	let issues = $derived(tried && draft && ref ? problems(draft, ref, original ?? undefined) : []);
	let failure: unknown = $state(null);
	let busy = $state(false);
	let lines: SplitLines | undefined = $state();

	/** The form as it opened: with nothing changed, leaving loses nothing. */
	let opened = '';
	/** Opens the form of a new recurring one, drafted from split `i`. */
	function track(i: number) {
		const s = draft?.splits[i];
		if (!id || !s || !ref || s.recurring || !preview(s, ref).purpose) return undefined;
		if (JSON.stringify(draft) !== opened) return undefined;
		return () => goto(resolve(`/recurring?transaction=${id}&split=${i}`));
	}

	const household = (r: Reference) => usd(r)?.id ?? [...r.commodities.keys()][0] ?? '';

	async function get(id: string) {
		const r = await api.GET('/api/v1/transactions/{id}', { params: { path: { id } } });
		return { tx: ok(r), etag: r.response.headers.get('etag') ?? '' };
	}

	async function load() {
		failure = null;
		draft = null;
		original = null;
		tried = false;
		try {
			const r = staged?.ref ?? (await reference());
			if (staged) {
				tx = staged.tx;
				draft = fromTransaction(tx, r);
			} else if (id) {
				const got = await get(id);
				etag = got.etag;
				tx = got.tx;
				draft = fromTransaction(got.tx, r);
				opened = JSON.stringify(draft);
			} else if (copy) {
				const got = (await get(copy)).tx;
				original = fromTransaction(got, r);
				draft = { ...fromTransaction(got, r), externalRefs: [] };
			} else {
				const d = blankDraft(household(r), today());
				if (account && r.accounts.has(account)) d.splits[0].from.account = account;
				draft = d;
			}
			ref = r;
		} catch (e) {
			failure = e;
		}
	}
	load();

	async function save() {
		if (!draft || !ref) return;
		tried = true;
		if (problems(draft, ref, original ?? undefined).length) return;
		busy = true;
		failure = null;
		try {
			let r = ref;
			const fresh = newCounterparties(draft, r);
			if (staged) {
				const names = newNames(fresh);
				await staged.save(toRequest(draft, withNames(r, names)), names);
				return;
			}
			for (const name of fresh) ok(await api.POST('/api/v1/counterparties', { body: { name } }));
			if (fresh.length) {
				forgetReference();
				r = ref = await reference();
			}
			const body = toRequest(draft, r);
			const saved = id
				? ok(
						await api.PUT('/api/v1/transactions/{id}', {
							params: { path: { id }, header: { 'If-Match': etag } },
							body
						})
					)
				: ok(await api.POST('/api/v1/transactions', { body }));
			const names = new Set([...r.tags.values()].map((t) => t.name));
			// What it pays or no longer does has other due dates now.
			const pays = (t: { splits: { recurring_id?: string | null }[] } | null) =>
				t?.splits.some((s) => s.recurring_id);
			if (body.tags?.some((t) => !names.has(t)) || pays(body) || pays(tx)) forgetReference();
			onclose({ saved });
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}

	async function remove() {
		if (!id || !draft) return;
		busy = true;
		failure = null;
		try {
			done(
				await api.DELETE('/api/v1/transactions/{id}', {
					params: { path: { id }, header: { 'If-Match': etag } }
				})
			);
			onclose({ deleted: true });
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}
</script>

{#snippet fresh()}
	<RowStatus
		tone="open"
		state="New"
		words={original ? 'New transaction, copy of' : 'New transaction'}
	>
		{#if original}{dayName(original.date)} {original.description}{/if}
	</RowStatus>
{/snippet}

{#if draft && ref}
	<RowForm
		label={creating
			? original
				? `New transaction, copy of ${dayName(original.date)} ${original.description}`
				: 'New transaction'
			: `Edit ${tx?.description ?? 'transaction'}`}
		{busy}
		{issues}
		{failure}
		onsave={save}
		oncancel={() => onclose()}
		onreload={load}
		status={creating ? fresh : undefined}
	>
		<Field label="Date" id="{uid}-date">
			<DateField id="{uid}-date" bind:value={draft.date} required />
		</Field>
		<Field label="Description" id="{uid}-description">
			<input id="{uid}-description" bind:value={draft.description} maxlength="500" />
		</Field>
		<Field label="Tags" id="{uid}-tags">
			<Tags
				bind:tags={draft.tags}
				known={sorted(ref.tags).map((t) => t.name)}
				id="{uid}-tags"
				label="Tags"
			/>
		</Field>
		<Field label="Notes" id="{uid}-notes">
			<input id="{uid}-notes" bind:value={draft.notes} />
		</Field>
		<SplitLines
			bind:this={lines}
			bind:splits={draft.splits}
			{ref}
			commodity={household(ref)}
			{track}
		/>

		{#snippet actions()}
			<Button onclick={() => lines?.add()} disabled={busy}>Add split</Button>
			{#if id && oncopy}
				<Button onclick={() => id && oncopy(id)} disabled={busy}>Copy as new</Button>
			{/if}
			{#if id}
				<Button danger onclick={remove} disabled={busy}>Delete</Button>
			{/if}
		{/snippet}
		{#snippet facts()}
			{#if tx}
				{#each tx.external_refs as e (e.source)}<span>{e.source} {e.ref}</span>{/each}
			{/if}
			{#if tx && !staged}
				<span>id {tx.id}</span>
				<span>
					import batch <a href={resolve(transactionsPath({ import_batch_id: tx.import_batch_id }))}>
						{tx.import_batch_id}
					</a>
				</span>
			{/if}
		{/snippet}
	</RowForm>
{:else if failure}
	<Failure error={failure} />
{:else}
	<p class="muted">Loading…</p>
{/if}
