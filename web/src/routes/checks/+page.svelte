<script lang="ts">
	import { usd } from '#lib/settlement-currency.ts';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { all, api, done, ok, type Schemas } from '#lib/api/client.ts';
	import Amount from '#lib/components/Amount.svelte';
	import CheckMark, { verified } from '#lib/components/CheckMark.svelte';
	import Section from '#lib/components/Section.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import RowForm from '#lib/components/RowForm.svelte';
	import TransactionTable from '#lib/components/TransactionTable.svelte';
	import { transactionsPath } from '#lib/filters.ts';
	import { dayName, today } from '#lib/dates.ts';
	import DateField from '#lib/components/dates/DateField.svelte';
	import { candidateReasons } from '#lib/labels.ts';
	import { hashQuery } from '#lib/query.ts';
	import { accountLabel, accountsByOwner } from '#lib/names.ts';
	import { reference, type Reference } from '#lib/reference.ts';
	import { cleanQuantity } from '#lib/views/editor.ts';

	type Check = Schemas['BalanceCheck'];

	let account = $derived(hashQuery(page.url).get('account') ?? '');
	let ref: Reference | null = $state(null);
	let history: Check[] = $state([]);
	let shown: { check: Check } | null = $state(null);
	/** The form at the top: a new check. */
	let form: { account: string; amount: string; date: string; commodity: string } | null =
		$state(null);
	let failure: unknown = $state(null);
	let busy = $state(false);

	reference().then(
		(r) => (ref = r),
		(e) => (failure = e)
	);

	/** A check to open once its account's checks are loaded. */
	let opening: string | null = null;

	async function loadHistory(account: string) {
		shown = null;
		history = [];
		if (!account) return;
		try {
			history = await all((query) =>
				api.GET('/api/v1/balance-checks', { params: { query: { ...query, account_id: account } } })
			);
			const id = opening;
			opening = null;
			if (id && history.some((c) => c.id === id)) await show(id);
		} catch (e) {
			failure = e;
		}
	}

	$effect(() => {
		loadHistory(account);
	});

	async function show(id: string, again = false) {
		if (shown?.check.id === id && !again) {
			shown = null;
			return;
		}
		failure = null;
		try {
			shown = {
				check: ok(await api.GET('/api/v1/balance-checks/{id}', { params: { path: { id } } }))
			};
		} catch (e) {
			failure = e;
		}
	}

	function adding(r: Reference) {
		failure = null;
		form = { account, amount: '', date: today(), commodity: usd(r)?.id ?? '' };
	}

	async function submit() {
		const f = form;
		if (!f) return;
		busy = true;
		failure = null;
		try {
			const check = ok(
				await api.POST('/api/v1/balance-checks', {
					body: {
						account_id: f.account,
						amount: cleanQuantity(f.amount),
						date: f.date || null,
						commodity_id: f.commodity || null
					}
				})
			);
			form = null;
			// The account's checks, the new one open: another account's are
			// loaded when the page moves to it.
			opening = check.id;
			if (f.account !== account) await pick(f.account);
			else await loadHistory(account);
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}

	async function remove(c: Check) {
		if (!confirm(`Delete the check of ${dayName(c.date)}?`)) return;
		failure = null;
		try {
			const r = await api.GET('/api/v1/balance-checks/{id}', { params: { path: { id: c.id } } });
			ok(r);
			done(
				await api.DELETE('/api/v1/balance-checks/{id}', {
					params: {
						path: { id: c.id },
						header: { 'If-Match': r.response.headers.get('etag') ?? '' }
					}
				})
			);
			await loadHistory(account);
		} catch (e) {
			failure = e;
		}
	}

	/** Books, or with `undo` deletes, the adjustment that settles an open check. */
	async function reconcile(c: Check, undo = false) {
		failure = null;
		busy = true;
		try {
			const params = { params: { path: { id: c.id } } };
			ok(
				undo
					? await api.DELETE('/api/v1/balance-checks/{id}/reconcile', params)
					: await api.POST('/api/v1/balance-checks/{id}/reconcile', {
							...params,
							// A retry gets the first answer back (design §5).
							headers: { 'Idempotency-Key': crypto.randomUUID() },
							body: { difference: c.difference }
						})
			);
			opening = c.id;
			await loadHistory(account);
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}

	/** Why a check with transactions near its day is still open. */
	const openResults: Record<string, string> = {
		ambiguous: 'More than one combination explains the difference',
		too_busy: 'Too many transactions to try every combination'
	};

	/** Banks show what's owed on these as positive, and so are checks entered. */
	const owed = (a: Schemas['Account'] | undefined) =>
		a?.kind === 'credit_card' || a?.kind === 'mortgage';

	const pick = (id: string) =>
		goto(resolve(id ? `/checks?account=${id}` : '/checks'), { replace: true });
</script>

<div class="heading">
	<h1>Balance checks</h1>
	<button type="button" disabled={!ref || !!form} onclick={() => ref && adding(ref)}>
		Add balance check
	</button>
</div>
{#if ref}
	{@const r = ref}
	{@const code = (id: string) => r.commodities.get(id)?.code}
	{@const accountsShown = accountsByOwner(r).filter((a) => !a.archived || a.id === account)}
	<p class="toolbar">
		<select value={account} onchange={(e) => pick(e.currentTarget.value)} aria-label="Account">
			<option value="">Account…</option>
			{#each accountsShown as a (a.id)}
				<option value={a.id}>{accountLabel(a, r)}</option>
			{/each}
		</select>
	</p>

	{#if form}
		{@const f = form}
		<div class="adding">
			<RowForm
				label="Add balance check"
				{busy}
				{failure}
				onsave={submit}
				oncancel={() => (form = null)}
			>
				<div class="fields">
					<label class="field">
						<span>Account</span>
						<select bind:value={f.account} required>
							<option value="" disabled>Choose…</option>
							{#each accountsShown as a (a.id)}
								<option value={a.id}>{accountLabel(a, r)}</option>
							{/each}
						</select>
					</label>
					<label class="field">
						<span>Bank balance{owed(r.accounts.get(f.account)) ? ', owed positive' : ''}</span>
						<span class="money">
							<input class="qty" inputmode="decimal" bind:value={f.amount} required />
							{#if r.commodities.size > 1}
								<select bind:value={f.commodity} aria-label="Commodity">
									{#each [...r.commodities.values()] as c (c.id)}<option value={c.id}>
											{c.code}
										</option>{/each}
								</select>
							{/if}
						</span>
					</label>
					<div class="field">
						<span>On</span>
						<DateField label="On" bind:value={f.date} max={today()} />
					</div>
				</div>
			</RowForm>
		</div>
	{/if}

	{#if failure && !form}<Failure error={failure} />{/if}

	{#if account}
		<Section label="Checks">
			{#snippet children(look)}
				{#if look === 'wide'}
					<table class="list">
						<thead>
							<tr>
								<th>Date</th>
								<th class="num">Bank</th>
								<th class="num">Ledger</th>
								<th class="num">Difference</th>
								<th>Status</th>
								<th></th>
							</tr>
						</thead>
						<tbody>
							{#each history as c (c.id)}
								<tr class:selected={shown?.check.id === c.id}>
									<td>{dayName(c.date)}</td>
									<td class="num"><Amount value={c.amount} code={code(c.commodity_id)} /></td>
									<td class="num">{@render ledger(c)}</td>
									<td class="num"><Amount value={c.difference} code={code(c.commodity_id)} /></td>
									<td><CheckMark check={c} /></td>
									<td class="actions">{@render details(c)}</td>
								</tr>
								{#if shown && shown.check.id === c.id}
									<tr class="open">
										<td colspan="6">{@render result(c, shown.check, false)}</td>
									</tr>
								{/if}
							{:else}
								<tr><td colspan="6" class="muted">No checks yet.</td></tr>
							{/each}
						</tbody>
					</table>
				{:else}
					<div class="list cards">
						{#each history as c (c.id)}
							<div class="check" class:selected={shown?.check.id === c.id}>
								<div class="head">
									<span>{dayName(c.date)}</span>
									<CheckMark check={c} />
								</div>
								<dl>
									<dt>Bank</dt>
									<dd><Amount value={c.amount} code={code(c.commodity_id)} /></dd>
									<dt>Ledger</dt>
									<dd>{@render ledger(c)}</dd>
									<dt>Difference</dt>
									<dd><Amount value={c.difference} code={code(c.commodity_id)} /></dd>
								</dl>
								<p class="actions">{@render details(c)}</p>
								{#if shown && shown.check.id === c.id}{@render result(c, shown.check, true)}{/if}
							</div>
						{:else}
							<p class="muted">No checks yet.</p>
						{/each}
					</div>
				{/if}
			{/snippet}
		</Section>
	{/if}

	{#snippet ledger(c: Check)}
		<a
			href={resolve(
				transactionsPath({ account_id: [account], commodity_id: [c.commodity_id], to: c.date })
			)}
		>
			<Amount value={c.ledger} code={code(c.commodity_id)} />
		</a>
	{/snippet}

	{#snippet details(c: Check)}
		<button class="link" aria-expanded={shown?.check.id === c.id} onclick={() => show(c.id)}>
			Details
		</button>
	{/snippet}

	{#snippet result(c: Check, d: Check, narrow: boolean)}
		<section class="panel" class:narrow>
			<div class="top">
				<dl class="facts">
					<dt>Days searched</dt>
					<dd>
						<span class="day">{dayName(d.window.from)}</span> –
						<span class="day">{dayName(d.window.to)}</span>
					</dd>
					{#if c.status === 'ambiguous' || c.status === 'too_busy'}
						<dt>Result</dt>
						<dd>{openResults[c.status]}</dd>
					{/if}
				</dl>
				<div class="buttons">
					{#if c.status === 'open'}
						<button type="button" disabled={busy} onclick={() => reconcile(c)}>
							Reconcile to <Amount value={c.amount} code={code(c.commodity_id)} />
						</button>
					{/if}
					{#if d.reconciled.length}
						<button type="button" class="quiet" disabled={busy} onclick={() => reconcile(c, true)}>
							Undo reconciliation
						</button>
					{/if}
					<button type="button" class="quiet danger" onclick={() => remove(c)}>Delete</button>
				</div>
			</div>
			{#if d.reconciled.length}
				<div class="candidate">
					<TransactionTable
						label="Reconciliations"
						filter={{
							id: d.reconciled.map((s) => s.transaction_id),
							account_id: [account],
							commodity_id: [c.commodity_id]
						}}
						onchange={() => show(c.id, true)}
					/>
				</div>
			{/if}
			{#if c.status === 'resolved'}
				<div class="candidate">
					<TransactionTable
						label="Counted by the bank on a different day"
						filter={{
							id: (d.shifted ?? []).map((s) => s.transaction_id),
							account_id: [account],
							commodity_id: [c.commodity_id]
						}}
						onchange={() => show(c.id, true)}
					/>
				</div>
			{:else if !verified(c.status)}
				{#each d.candidates ?? [] as cand, i (i)}
					<div class="candidate">
						<TransactionTable
							label={candidateReasons[cand.reason]}
							filter={{
								id: cand.splits.map((s) => s.transaction_id),
								account_id: [account],
								commodity_id: [c.commodity_id]
							}}
							onchange={() => show(c.id, true)}
						/>
					</div>
				{/each}
			{/if}
		</section>
	{/snippet}
{:else if failure}
	<Failure error={failure} />
{:else}
	<p class="muted">Loading…</p>
{/if}

<style>
	.heading {
		display: flex;
		align-items: baseline;
		justify-content: space-between;
		gap: var(--space-4);
	}
	.toolbar,
	.adding {
		margin-bottom: var(--space-4);
	}
	.money {
		display: flex;
		gap: var(--space-1);
	}
	.qty {
		width: 10rem;
		text-align: right;
		font-variant-numeric: var(--numeric);
	}
	.open td {
		border-top: none;
		padding-top: 0;
	}
	/* A check's result, under its row. */
	.panel {
		padding: var(--space-2) 0;
		/* What's inside never widens the list: its look follows the window. */
		contain: inline-size;
	}
	/* Narrow: labels above values, and less frame around what's inside. */
	.panel.narrow .top {
		flex-direction: column;
		align-items: flex-end;
	}
	.panel.narrow .facts {
		align-self: stretch;
		grid-template-columns: max-content minmax(0, 1fr);
	}
	.panel.narrow .facts dd {
		text-align: right;
	}
	.facts {
		display: grid;
		grid-template-columns: max-content minmax(0, 1fr);
		gap: var(--space-1) var(--space-3);
		margin: 0;
	}
	.facts dt {
		color: var(--color-text-muted);
		white-space: nowrap;
	}
	.facts dd {
		margin: 0;
	}
	.day {
		white-space: nowrap;
	}
	.top {
		display: flex;
		min-width: 0;
		justify-content: space-between;
		align-items: center;
		gap: var(--space-3);
	}
	.buttons {
		display: flex;
		gap: var(--space-2);
		white-space: nowrap;
	}
	/* Narrow: one button per line, so a long amount never runs past the edge. */
	.panel.narrow .buttons {
		flex-direction: column;
		align-items: flex-end;
	}
	/* The commodity in a button reads in the button's colour. */
	.buttons :global(.code) {
		color: inherit;
	}
	.danger {
		color: var(--color-negative);
		border-color: var(--color-negative);
	}
	.candidate {
		margin-top: var(--space-3);
	}
	.list {
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	/* Values never wrap in the table: when they don't fit, the list switches to blocks. */
	.list th,
	.list td {
		white-space: nowrap;
	}
	.list .open td {
		white-space: normal;
	}
	.selected td,
	.open td {
		background: var(--color-surface-alt);
	}
	/* The narrow look: one check per block. */
	.cards {
		padding: var(--space-3);
	}
	.check + .check {
		margin-top: var(--space-3);
		padding-top: var(--space-3);
		border-top: var(--border-width) solid var(--color-border);
	}
	.check .head {
		display: flex;
		justify-content: space-between;
		align-items: baseline;
		gap: var(--space-3);
		margin: 0 0 var(--space-2);
	}
	.check > dl {
		display: grid;
		grid-template-columns: minmax(0, 1fr) max-content;
		gap: var(--space-1) var(--space-3);
		margin: 0;
	}
	.check > dl > dt {
		color: var(--color-text-muted);
	}
	.check > dl > dd {
		margin: 0;
		text-align: right;
	}
	.check .actions {
		margin: var(--space-2) 0;
	}
	.actions {
		text-align: right;
		white-space: nowrap;
	}
</style>
