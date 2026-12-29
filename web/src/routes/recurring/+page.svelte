<script lang="ts">
	// What's paid or received again and again: what's late, what's next and how
	// each one's price moves. `?transaction=…&split=0` opens the form of a new
	// one drafted from that split.
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { untrack } from 'svelte';
	import { all, api, done, ok, type Schemas } from '#lib/api/client.ts';
	import Chart from '#lib/charts/Chart.svelte';
	import Amount from '#lib/components/Amount.svelte';
	import Button from '#lib/components/Button.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import RecurringFields from '#lib/components/RecurringFields.svelte';
	import RowForm from '#lib/components/RowForm.svelte';
	import RowStatus from '#lib/components/RowStatus.svelte';
	import Section from '#lib/components/Section.svelte';
	import TransactionRow from '#lib/components/TransactionRow.svelte';
	import Values from '#lib/components/Values.svelte';
	import { dayName, today } from '#lib/dates.ts';
	import { transactionsPath } from '#lib/filters.ts';
	import { negate } from '#lib/money.ts';
	import { hashQuery } from '#lib/query.ts';
	import { forgetReference, reference, type Reference } from '#lib/reference.ts';
	import { usd } from '#lib/settlement-currency.ts';
	import {
		byDue,
		expected,
		newRecurring,
		nextDue,
		payments,
		priceChange,
		recurringDraft,
		recurringEdit,
		recurringProblems,
		scheduleName,
		standingOf,
		type Item,
		type RecurringDraft
	} from '#lib/views/recurring.ts';

	type Form = {
		draft: RecurringDraft;
		tried: boolean;
		/** An existing one: as it was, with all its payments. */
		edits?: { item: Item; etag: string; before: RecurringDraft };
		/** A transaction's: how many payments like it there are. */
		found?: number;
	};

	let ref: Reference | null = $state(null);
	let items: Item[] | null = $state(null);
	let form: Form | null = $state(null);
	let failure: unknown = $state(null);
	let busy = $state(false);

	const groups = [
		{ kind: 'expense', title: 'Expenses' },
		{ kind: 'income', title: 'Income' }
	] as const;

	async function load() {
		const [r, list] = await Promise.all([
			reference(),
			all((query) => api.GET('/api/v1/recurring', { params: { query } }))
		]);
		ref = r;
		items = list;
	}

	async function run(action: () => Promise<unknown>) {
		busy = true;
		failure = null;
		try {
			await action();
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}

	const from = $derived(hashQuery(page.url).get('transaction'));
	const split = $derived(parseInt(hashQuery(page.url).get('split') ?? '0', 10) || 0);
	$effect(() => {
		const [transaction, at] = [from, split];
		untrack(() =>
			run(async () => {
				await load();
				if (transaction) await draftFrom(transaction, at);
			})
		);
	});

	const household = () => (ref && usd(ref)?.id) ?? [...(ref?.commodities.keys() ?? [])][0] ?? '';

	function add() {
		failure = null;
		const draft = { ...recurringDraft({}, household()), firstDue: today() };
		form = { draft, tried: false };
	}

	async function draftFrom(transaction_id: string, split: number) {
		const d: Schemas['RecurringDraft'] = ok(
			await api.GET('/api/v1/recurring/draft', { params: { query: { transaction_id, split } } })
		);
		form = { draft: recurringDraft(d, household()), tried: false, found: d.payments.length };
	}

	const edit = (r: Item) =>
		run(async () => {
			if (form?.edits?.item.id === r.id) {
				form = null;
				return;
			}
			const got = await api.GET('/api/v1/recurring/{id}', { params: { path: { id: r.id } } });
			const item = ok(got);
			// What's expected now: what was last paid, or the amount set since.
			const before = recurringDraft({ ...item, amount: expected(item) }, household());
			form = {
				draft: { ...before },
				tried: false,
				edits: { item, etag: got.response.headers.get('etag') ?? '', before }
			};
		});

	/** Closes the form; one drafted from a transaction leaves the address. */
	async function close() {
		form = null;
		failure = null;
		if (from) await goto(resolve('/recurring'), { replace: true, reset: false });
	}

	async function changed() {
		forgetReference();
		await close();
		await load();
	}

	async function save() {
		const f = form;
		if (!f) return;
		f.tried = true;
		if (recurringProblems(f.draft).length) return;
		const draft = $state.snapshot(f.draft);
		await run(async () => {
			if (f.edits)
				ok(
					await api.PATCH('/api/v1/recurring/{id}', {
						params: { path: { id: f.edits.item.id }, header: { 'If-Match': f.edits.etag } },
						body: recurringEdit(f.edits.before, draft)
					})
				);
			else ok(await api.POST('/api/v1/recurring', { body: newRecurring(draft) }));
			await changed();
		});
	}

	const remove = (e: NonNullable<Form['edits']>) =>
		run(async () => {
			done(
				await api.DELETE('/api/v1/recurring/{id}', {
					params: { path: { id: e.item.id }, header: { 'If-Match': e.etag } }
				})
			);
			await changed();
		});

	/** As the rest of the app shows money: spent negative. */
	const signed = (r: Item, amount: string) => (r.kind === 'expense' ? negate(amount) : amount);
</script>

{#snippet fields(f: Form, r: Reference)}
	{@const e = f.edits}
	<RowForm
		label={e ? `Edit ${e.item.name}` : 'Add recurring'}
		{busy}
		issues={f.tried ? recurringProblems(f.draft) : []}
		{failure}
		onsave={save}
		oncancel={close}
		onreload={e
			? () => {
					form = null;
					edit(e.item);
				}
			: undefined}
	>
		{#if e && payments(e.item).length > 1}
			{@const paid = payments(e.item)}
			<Chart
				labels={paid.map((p) => dayName(p.date))}
				series={[{ name: 'Paid', values: paid.map((p) => p.amount) }]}
				code={r.commodities.get(e.item.commodity_id)?.code}
			/>
		{/if}
		<RecurringFields bind:draft={f.draft} ref={r} creates={!e} found={f.found} />
		{#snippet actions()}
			{#if e}
				<Button danger onclick={() => remove(e)} disabled={busy}>Delete</Button>
			{/if}
		{/snippet}
	</RowForm>
{/snippet}

<div class="heading">
	<h1>Recurring</h1>
	<Button disabled={!ref || (!!form && !form.edits)} onclick={add}>Add recurring</Button>
</div>

{#if ref && items}
	{@const r = ref}
	{#if form && !form.edits}
		<div class="adding">{@render fields(form, r)}</div>
	{/if}
	{#if failure && !form}<Failure error={failure} />{/if}
	{#each groups as g (g.kind)}
		{@const shown = byDue(items.filter((i) => i.kind === g.kind))}
		{#if shown.length}
			<Section label={g.title} tag="section">
				<div class="rows">
					<h2 class="title-3">{g.title}</h2>
					{#each shown as i (i.id)}{@render row(i, r)}{/each}
				</div>
			</Section>
		{/if}
	{/each}
	{#if !items.length}<p class="muted">None yet.</p>{/if}
{:else if failure}
	<Failure error={failure} />
{:else}
	<p class="muted">Loading…</p>
{/if}

{#snippet row(i: Item, r: Reference)}
	{@const code = r.commodities.get(i.commodity_id)?.code}
	{@const s = standingOf(i)}
	{@const last = payments(i).at(-1)}
	{@const price = priceChange(i)}
	{#snippet description()}{i.name}{/snippet}
	{#snippet amount()}<Amount value={signed(i, expected(i))} {code} />{/snippet}
	{#snippet status()}<RowStatus tone={s.tone} state={s.state} words={s.words} />{/snippet}
	{#snippet payment(p: Schemas['RecurringPayment'])}
		<a href={resolve('/transactions/[id]', { id: p.transaction_id })}>
			{dayName(p.date)}
			<Amount value={signed(i, p.amount)} {code} /> ↗
		</a>
	{/snippet}
	{#snippet values()}
		<Values>
			<dt>Repeats</dt>
			<dd>
				{scheduleName(i)}{i.ends && i.standing !== 'ended' ? `, until ${dayName(i.ends)}` : ''}
			</dd>
			<dd class="aside"></dd>
			{#if last}
				<dt>Last paid</dt>
				<dd>{@render payment(last)}</dd>
				<dd class="aside"></dd>
			{/if}
			{#if price}
				<dt>Price</dt>
				<dd>
					<Amount value={signed(i, price.from)} /> → <Amount value={signed(i, price.to)} {code} />
					on {dayName(price.date)}
				</dd>
				<dd class="aside"></dd>
			{/if}
			{#each i.extra as p (p.transaction_id)}
				<dt>Paid twice</dt>
				<dd>{@render payment(p)}</dd>
				<dd class="aside"></dd>
			{/each}
		</Values>
	{/snippet}
	{#snippet actions()}
		{@const open = form?.edits?.item.id === i.id}
		<Button fill aria-expanded={open} disabled={busy} onclick={() => edit(i)}>Edit</Button>
		<Button fill href={resolve(transactionsPath({ recurring_id: [i.id] }))}>Transactions</Button>
	{/snippet}
	{#snippet rowForm()}{#if form}{@render fields(form, r)}{/if}{/snippet}
	<TransactionRow
		label={i.name}
		date={nextDue(i)?.date}
		tone={s.tone}
		muted={i.standing === 'ended'}
		{description}
		{amount}
		{status}
		{values}
		{actions}
		form={form?.edits?.item.id === i.id ? rowForm : undefined}
	/>
{/snippet}

<style>
	.heading {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: var(--space-4);
	}
	.rows,
	.adding {
		margin-bottom: var(--space-4);
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	.adding {
		padding: var(--space-3);
	}
	h2 {
		margin: 0;
		padding: var(--space-2) var(--space-3) var(--space-2) calc(var(--space-3) + 4px);
		border-bottom: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md) var(--radius-md) 0 0;
		background: var(--color-surface-alt);
	}
</style>
