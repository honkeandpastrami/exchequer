<script lang="ts">
	// History: recent deletes of any kind, edits of transactions and opening
	// balances, each with Undo, and committed sets, newest first. What's
	// older than the undo window is gone. `?entity=<id>` shows only what
	// changed one thing. Upgrades are in it too, for good;
	// `?upgrade=<id>` shows what one changed.
	import Button from '#lib/components/Button.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { api, done, ok, resume, type Schemas } from '#lib/api/client.ts';
	import { about, type Job } from '#lib/api/jobs.svelte.ts';
	import Failure from '#lib/components/Failure.svelte';
	import PageHeading from '#lib/components/PageHeading.svelte';
	import Quantities from '#lib/components/Quantities.svelte';
	import RowStatus from '#lib/components/RowStatus.svelte';
	import Section from '#lib/components/Section.svelte';
	import TransactionRow from '#lib/components/TransactionRow.svelte';
	import Values from '#lib/components/Values.svelte';
	import Working from '#lib/components/Working.svelte';
	import Who from '#lib/components/Who.svelte';
	import { transactionsPath } from '#lib/filters.ts';
	import { hashQuery } from '#lib/query.ts';
	import { reference, type Reference } from '#lib/reference.ts';
	import { actsText, rowOf, type Value } from '#lib/views/history.ts';
	import { changedRow, upgradeRow, upgradesSince } from '#lib/views/upgrades.ts';

	type Operation = Schemas['Operation'];
	type Upgrade = Schemas['Upgrade'];
	type UpgradeRow = Schemas['UpgradeRow'];

	let entity = $derived(hashQuery(page.url).get('entity') ?? undefined);
	let upgradeId = $derived(hashQuery(page.url).get('upgrade') ?? undefined);
	let upgrades: Upgrade[] = $state([]);
	let one = $derived(upgrades.find((u) => `${u.id}` === upgradeId));
	/** What the upgrade shown changed. */
	let changed: UpgradeRow[] = $state([]);
	let ref: Reference | null = $state(null);
	let items: Operation[] = $state([]);
	let days: number | null = $state(null);
	let next: string | null = $state(null);
	let loading = $state(false);
	let failure: unknown = $state(null);
	/** Per operation: undoing it, or why that failed. */
	let busy: Record<string, boolean> = $state({});
	let failed: Record<string, unknown> = $state({});

	/** The operations and the upgrades among them, newest first. */
	let feed = $derived(
		[
			...items.map((op) => ({ at: op.at, op, upgrade: undefined })),
			...(entity ? [] : upgradesSince(upgrades, next ? (items.at(-1)?.at ?? null) : null)).map(
				(upgrade) => ({ at: upgrade.at, op: undefined, upgrade })
			)
		].sort((a, b) => Date.parse(b.at) - Date.parse(a.at))
	);

	async function load(
		cursor: string | null,
		only: string | undefined,
		upgrade: string | undefined
	) {
		loading = true;
		failure = null;
		try {
			const [r, all] = await Promise.all([reference(), api.GET('/api/v1/upgrades')]);
			ref = r;
			upgrades = ok(all);
			if (upgrade) {
				const id = upgrades.find((u) => `${u.id}` === upgrade)?.id;
				if (id === undefined) return;
				const p = ok(
					await api.GET('/api/v1/upgrades/{id}/rows', {
						params: { path: { id }, query: { cursor: cursor ?? undefined } }
					})
				);
				changed = cursor ? [...changed, ...p.items] : p.items;
				next = p.next_cursor ?? null;
				return;
			}
			const p = ok(
				await api.GET('/api/v1/history', {
					params: { query: { entity_id: only, cursor: cursor ?? undefined } }
				})
			);
			items = cursor ? [...items, ...p.items] : p.items;
			days = p.undo_days;
			next = p.next_cursor ?? null;
		} catch (e) {
			failure = e;
		} finally {
			loading = false;
		}
	}
	$effect(() => {
		load(null, entity, upgradeId);
	});

	/** Undoing that was running when the page opened. */
	async function pickUp() {
		let running: Job[];
		try {
			running = ok(await api.GET('/api/v1/jobs', { params: { query: { running: true } } }));
		} catch {
			// The page shows what happened either way.
			return;
		}
		for (const j of running.filter((j) => j.kind === 'undo'))
			undoing(j.subject ?? '', () => resume(j));
	}
	pickUp();

	const undo = (op: Operation) =>
		undoing(`${op.id}`, () =>
			api.POST('/api/v1/history/{id}/undo', { params: { path: { id: op.id } } })
		);
	async function undoing(id: string, ask: () => Promise<{ error?: unknown; response: Response }>) {
		busy[id] = true;
		delete failed[id];
		try {
			done(await ask());
			await load(null, entity, upgradeId);
		} catch (e) {
			failed[id] = e;
		} finally {
			busy[id] = false;
		}
	}
</script>

<PageHeading>
	<h1>History</h1>
	{#if days}<span class="muted">Undo works for {days} days</span>{/if}
</PageHeading>

{#if entity}
	<p class="showing">
		One transaction’s history
		<Button onclick={() => goto(resolve('/history'))}>Show all</Button>
	</p>
{:else if upgradeId}
	<p class="showing">
		What the upgrade{one ? ` to ${one.release}` : ''} changed
		<Button onclick={() => goto(resolve('/history'))}>Show all</Button>
	</p>
{/if}

<Section label="History" tag="section">
	<div class="table">
		{#if ref}
			{@const r = ref}
			{#if upgradeId}
				{#each one ? changed : [] as row (row.id)}
					{@render upgraded(row, one!.at, r)}
				{:else}
					{#if !loading && !failure}<p class="muted none">Its changes aren’t kept anymore.</p>{/if}
				{/each}
			{:else}
				{#each feed as f (f.op ? `op ${f.op.id}` : `upgrade ${f.upgrade?.id}`)}
					{#if f.op}{@render entry(f.op, r)}{:else if f.upgrade}{@render upgrade(f.upgrade)}{/if}
				{:else}
					{#if !loading && !failure}<p class="muted none">Nothing to undo.</p>{/if}
				{/each}
			{/if}
		{/if}
		{#if failure}
			<div class="foot"><Failure error={failure} /></div>
		{:else if loading}
			<p class="muted foot">Loading…</p>
		{:else if next}
			{@const cursor = next}
			<p class="foot">
				<Button onclick={() => load(cursor, entity, upgradeId)}>Load more</Button>
			</p>
		{/if}
	</div>
</Section>

{#snippet list(values: Value[])}
	<Values>
		{#each values as v, i (i)}
			<dt>{v.name}</dt>
			<dd>
				{#if v.from !== undefined}<span><s class="muted">{v.from}</s> →</span>{/if}
				{#if v.who}<Who who={v.who} />{:else}{v.value}{/if}
			</dd>
			<dd class="aside"></dd>
		{/each}
	</Values>
{/snippet}

{#snippet nothing()}{/snippet}

{#snippet upgrade(u: Upgrade)}
	{@const row = upgradeRow(u)}
	{#snippet description()}{row.title}{/snippet}
	{#snippet status()}
		<RowStatus tone={row.tone} state={row.words} words={row.words}>{row.when}</RowStatus>
	{/snippet}
	{#snippet values()}{@render list(row.values)}{/snippet}
	{#snippet actions()}
		<div class="tools">
			{#if u.has_rows}
				<Button fill href={resolve(`/history?upgrade=${u.id}`)}>Changes</Button>
			{/if}
		</div>
	{/snippet}
	<TransactionRow
		label="{row.title}: {row.words}, {row.when}"
		date={row.date}
		tone={row.tone}
		{description}
		amount={nothing}
		{status}
		values={row.values.length ? values : undefined}
		{actions}
	/>
{/snippet}

{#snippet upgraded(change: UpgradeRow, at: string, r: Reference)}
	{@const row = changedRow(change, at, r)}
	{#snippet description()}<span class="tag small">{row.noun}</span>{row.title}{/snippet}
	{#snippet status()}
		<RowStatus tone={row.tone} state={row.words} words={row.words} />
	{/snippet}
	{#snippet values()}{@render list(row.values)}{/snippet}
	<TransactionRow
		label="{row.words}: {row.noun} {row.title}"
		date={row.date}
		tone={row.tone}
		{description}
		amount={nothing}
		{status}
		values={row.values.length ? values : undefined}
	/>
{/snippet}

{#snippet entry(op: Operation, r: Reference)}
	{@const row = rowOf(op, r)}
	{#snippet description()}
		{#if row.noun}<span class="tag small">{row.noun}</span>{/if}{row.title}
	{/snippet}
	{#snippet amount()}<Quantities items={row.amount} />{/snippet}
	{#snippet status()}
		<RowStatus tone={row.tone} state={row.words} words={row.words}>
			by <Who who={row.done.who} />, {row.done.time}{#if row.undone}; undone by <Who
					who={row.undone.who}
				/>, {row.undone.time}{/if}
		</RowStatus>
		{#if !op.undoable && !op.undone && !op.uploaded && row.words !== 'Undone' && op.not_undoable}
			<p class="muted why">Can’t be undone: {op.not_undoable}</p>
		{/if}
		{#each about({ kinds: ['undo'], subject: `${op.id}` }) as job (job.id)}<Working {job} />{/each}
	{/snippet}
	{#snippet values()}{@render list(row.values)}{/snippet}
	{#snippet actions()}
		<div class="tools">
			{#if op.undoable}
				<Button fill disabled={busy[op.id]} onclick={() => undo(op)}>
					{busy[op.id] ? 'Undoing…' : 'Undo'}
				</Button>
			{/if}
			{#if row.batch && !op.undone}
				<Button fill href={resolve(transactionsPath({ import_batch_id: row.batch }))}>
					Transactions
				</Button>
			{/if}
			{#if row.transaction && !entity}
				<Button fill href={resolve(`/history?entity=${row.transaction}`)}>History</Button>
			{/if}
		</div>
	{/snippet}
	{#snippet failedForm()}<Failure error={failed[op.id]} />{/snippet}
	<TransactionRow
		label="{row.words}: {row.title}, {actsText(row)}"
		date={row.date}
		tone={row.tone}
		muted={!!op.undone}
		{description}
		{amount}
		{status}
		values={row.values.length ? values : undefined}
		{actions}
		form={failed[op.id] ? failedForm : undefined}
	/>
{/snippet}

<style>
	.table {
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	.showing,
	.why {
		margin: 0;
	}
	.showing {
		margin-bottom: var(--space-3);
	}
	.none,
	.foot {
		margin: 0;
		padding: var(--space-3);
	}
	.foot {
		border-top: var(--border-width) solid var(--color-border);
	}
	.tag {
		margin-right: var(--space-2);
		padding: 0 var(--space-2);
		border-radius: var(--radius-sm);
		background: var(--color-surface-alt);
		color: var(--color-text-muted);
	}
</style>
