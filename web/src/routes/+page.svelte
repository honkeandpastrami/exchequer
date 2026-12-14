<script lang="ts">
	import { resolve } from '$app/paths';
	import { transactionsPath } from '#lib/filters.ts';
	import { all, api, ok, type Schemas } from '#lib/api/client.ts';
	import Amount from '#lib/components/Amount.svelte';
	import CheckMark, { verified } from '#lib/components/CheckMark.svelte';
	import NoValue from '#lib/components/NoValue.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import Worth from '#lib/components/Worth.svelte';
	import DateStepper from '#lib/components/dates/DateStepper.svelte';
	import { today } from '#lib/dates.ts';
	import { fetched, latest } from '#lib/price-fetching.svelte.ts';
	import { accountKinds, holdings, partyKinds } from '#lib/labels.ts';
	import { SETTLEMENT_CODE } from '#lib/settlement-currency.ts';
	import { groupBalances, mixed } from '#lib/views/accounts.ts';

	let date = $state(today());
	let showArchived = $state(false);

	async function load(date: string, showArchived: boolean) {
		const [parties, commodities, accounts, balances, checks] = await Promise.all([
			all((query) => api.GET('/api/v1/parties', { params: { query } })),
			all((query) => api.GET('/api/v1/commodities', { params: { query } })),
			all((query) => api.GET('/api/v1/accounts', { params: { query } })),
			api
				.GET('/api/v1/reports/balances', {
					params: { query: { date, value_in: SETTLEMENT_CODE } }
				})
				.then(ok)
				.then(fetched),
			all((query) => api.GET('/api/v1/balance-checks', { params: { query } }))
		]);
		const groups = groupBalances(parties, commodities, accounts, balances.balances, showArchived);
		return { groups, valued: mixed(groups, SETTLEMENT_CODE), checks: standing(checks) };
	}

	/** The check that stands for each account's: its latest open one, else its latest. */
	function standing(checks: Schemas['BalanceCheck'][]): Record<string, Schemas['BalanceCheck']> {
		const out: Record<string, Schemas['BalanceCheck']> = {};
		// Newest first: the first seen is the latest.
		for (const c of checks) {
			const was = out[c.account_id];
			if (was === undefined || (verified(was.status) && !verified(c.status))) out[c.account_id] = c;
		}
		return out;
	}

	/** The transactions a balance adds up: everything on these accounts up to the date. */
	const upTo = (accounts: string[], commodity: string) =>
		resolve(transactionsPath({ account_id: accounts, commodity_id: [commodity], to: date }));

	const data = latest(
		() => `${date} ${showArchived}`,
		() => load(date, showArchived)
	);
</script>

<div class="heading">
	<h1>Accounts</h1>
	<span class="at">
		<span class="caption">Balances at the end of</span>
		<DateStepper
			value={date}
			granularity="day"
			max={today()}
			name="Balances at the end of"
			onchange={(d) => (date = d)}
		/>
	</span>
	<label class="check"><input type="checkbox" bind:checked={showArchived} /> Show archived</label>
</div>

{#await data.promise}
	{#if !data.value}<p class="muted">Loading…</p>{/if}
{:catch error}
	<Failure {error} />
{/await}

{#if data.value}
	{@const { groups, valued, checks } = data.value}
	{#each groups as g (g.owner.id)}
		<section class="owner">
			<h2>{g.owner.name} <span class="muted kind">{partyKinds[g.owner.kind]}</span></h2>
			<div class="scroll">
				<table>
					<thead>
						<tr>
							<th>Account</th><th class="kind-col">Kind</th><th class="num">Balance</th>
							{#if valued}<th class="num">In {SETTLEMENT_CODE}</th>{/if}<th>Balance checks</th>
						</tr>
					</thead>
					{#each g.sections as sec (sec.holding)}
						<tbody>
							{#each sec.rows as r (r.account.id)}
								<tr class:archived={r.account.archived}>
									<td>
										<a href={resolve(transactionsPath({ account_id: [r.account.id] }))}>
											{r.account.name}
										</a>
										{#if r.account.archived}<span class="muted tag">archived</span>{/if}
									</td>
									<td class="muted kind-col">{accountKinds[r.account.kind]}</td>
									<td class="num">
										{#each r.lines as l (l.commodity.id)}
											<div>
												<a href={upTo([r.account.id], l.commodity.id)}>
													<Amount value={l.balance} code={l.commodity.code} />
												</a>
											</div>
										{:else}
											<span class="muted">—</span>
										{/each}
									</td>
									{#if valued}
										<td class="num">
											{#if r.lines.length}<Worth worth={r.worth} code={SETTLEMENT_CODE} />{/if}
										</td>
									{/if}
									<td class="check">
										<a href={resolve(`/checks?account=${r.account.id}`)}>
											{#if checks[r.account.id]}<CheckMark
													check={checks[r.account.id]}
												/>{:else}<NoValue kind="none" />{/if}
										</a>
									</td>
								</tr>
							{/each}
							<tr class="total">
								<td>{holdings[sec.holding]} total</td><td class="kind-col"></td>
								<td class="num">
									{#each sec.totals as l (l.commodity.id)}
										<div>
											<a
												href={upTo(
													sec.rows.map((x) => x.account.id),
													l.commodity.id
												)}
											>
												<Amount value={l.balance} code={l.commodity.code} />
											</a>
										</div>
									{/each}
								</td>
								{#if valued}
									<td class="num"><Worth worth={sec.worth} code={SETTLEMENT_CODE} total /></td>
								{/if}
								<td></td>
							</tr>
						</tbody>
					{/each}
					{#if g.net}
						<tfoot>
							<tr>
								<td>Net</td><td class="kind-col"></td>
								<td class="num">
									{#each g.net as l (l.commodity.id)}
										<div>
											<a
												href={upTo(
													g.sections.flatMap((x) => x.rows.map((y) => y.account.id)),
													l.commodity.id
												)}
											>
												<Amount value={l.balance} code={l.commodity.code} />
											</a>
										</div>
									{/each}
								</td>
								{#if valued && g.netWorth}
									<td class="num"><Worth worth={g.netWorth} code={SETTLEMENT_CODE} total /></td>
								{/if}
								<td></td>
							</tr>
						</tfoot>
					{/if}
				</table>
			</div>
		</section>
	{:else}
		<p class="muted">No accounts yet.</p>
	{/each}
{/if}

<style>
	.heading {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: var(--space-5);
		margin-bottom: var(--space-4);
	}
	.heading h1 {
		margin: 0;
	}
	label,
	.caption {
		font-size: var(--text-sm);
		color: var(--color-text-muted);
	}
	.owner {
		margin-bottom: var(--space-5);
		padding: var(--space-4);
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	.kind,
	.tag {
		font-family: var(--font-ui);
		font-size: var(--text-xs);
		font-weight: var(--weight-normal);
	}
	.tag {
		margin-left: var(--space-2);
	}
	/* The same columns in every owner's table. */
	table {
		table-layout: fixed;
	}
	th:first-child {
		width: 40%;
	}
	tr.archived td {
		opacity: 0.7;
	}
	/* A total is a shaded band, so it can't be read as one more account. */
	tr.total td,
	tfoot td {
		background: var(--color-surface-alt);
		font-weight: var(--weight-strong);
		border-top: var(--border-width) solid var(--color-border);
	}
	/* A gap between one holding's total and the next holding's accounts. */
	tbody + tbody tr:first-child td {
		padding-top: var(--space-4);
	}
	tfoot td {
		border-top-width: calc(var(--border-width) * 2);
	}
	td.check {
		width: 1%;
		white-space: nowrap;
		font-size: var(--text-sm);
	}
	/* A tag in a link is underlined like the link (a tag is a box of its own). */
	td.check a :global(.tag) {
		text-decoration: underline;
	}
	.scroll {
		overflow-x: auto;
	}
	/* A phone: no room for the kind, and columns as wide as they need. */
	@media (max-width: 40rem) {
		.kind-col {
			display: none;
		}
		table {
			table-layout: auto;
		}
		th:first-child {
			width: auto;
		}
	}
</style>
