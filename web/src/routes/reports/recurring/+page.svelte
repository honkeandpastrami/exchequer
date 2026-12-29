<script lang="ts">
	// Recurring income and expenses next to all the other, by month or week:
	// what was paid, and what's expected ahead.
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { all, api, ok, type Schemas } from '#lib/api/client.ts';
	import Chart from '#lib/charts/Chart.svelte';
	import Amount from '#lib/components/Amount.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import Mark from '#lib/components/Mark.svelte';
	import MonthRange from '#lib/components/dates/MonthRange.svelte';
	import OneRow from '#lib/components/OneRow.svelte';
	import PageHeading from '#lib/components/PageHeading.svelte';
	import Section from '#lib/components/Section.svelte';
	import { addMonths, dayName, lastDay, monthName, thisMonth } from '#lib/dates.ts';
	import { transactionsPath, type Filter } from '#lib/filters.ts';
	import { minus, sign, sum } from '#lib/money.ts';
	import { hashQuery, withParam } from '#lib/query.ts';
	import { reference, sorted, type Reference } from '#lib/reference.ts';
	import { usd } from '#lib/settlement-currency.ts';
	import { cellOf, dueMarks, periodsOf, type Cell, type Flow } from '#lib/views/recurring.ts';
	import { bucketEnd } from '#lib/views/reports.ts';
	import { readWindow } from '#lib/views/window.ts';

	/** How far ahead it reaches, in months. */
	const AHEAD = 24;

	let query = $derived(hashQuery(page.url));
	let w = $derived(readWindow(query, AHEAD));
	let bucket: 'month' | 'week' = $derived(query.get('by') === 'week' ? 'week' : 'month');
	let span = $derived({ from: `${w.start}-01`, to: lastDay(w.end), bucket });

	function set(changes: Record<string, string>) {
		let q = query;
		for (const [k, v] of Object.entries(changes)) q = new URLSearchParams(withParam(q, k, v));
		goto(resolve(q.size ? `/reports/recurring?${q}` : '/reports/recurring'), {
			replace: true,
			reset: false
		});
	}

	async function load(query: { from: string; to: string; bucket: 'month' | 'week' }) {
		const [names, items, report] = await Promise.all([
			reference(),
			all((query) => api.GET('/api/v1/recurring', { params: { query } })),
			api.GET('/api/v1/reports/recurring', { params: { query } }).then(ok)
		]);
		const ref: Reference = { ...names, recurring: new Map(items.map((i) => [i.id, i])) };
		return { ref, report };
	}
	let data = $derived(load(span));

	function view(report: Schemas['RecurringReport'], r: Reference, wanted: string | null) {
		const ids = [...new Set(report.periods.map((p) => p.commodity_id))];
		const first = usd(r)?.id;
		const commodity =
			[wanted, first].find((c) => c && ids.includes(c)) ?? (ids[0] as string | undefined);
		const periods = commodity ? periodsOf(report, commodity, bucket, r) : [];
		const due = new Set(report.dues.map((d) => d.recurring_id));
		const items = sorted(r.recurring).filter((i) => due.has(i.id) && i.commodity_id === commodity);
		return { ids, commodity, periods, items };
	}

	const label = (start: string) =>
		bucket === 'month' ? monthName(start.slice(0, 7)) : dayName(start);
	const link = (start: string, commodity: string | undefined, more: Filter) =>
		resolve(
			transactionsPath({
				from: start < span.from ? span.from : start,
				to: bucketEnd(start, bucket, span.to),
				...(commodity ? { commodity_id: [commodity] } : {}),
				...more
			})
		);
	const kinds = ['income', 'expense'] as const;
	const titles = { income: 'Income', expense: 'Expenses' };
	const none = (v: string) => sign(v) === 0;
</script>

<PageHeading>
	<h1>Recurring</h1>
	<MonthRange
		end={w.end}
		span={w.span}
		max={addMonths(thisMonth(), AHEAD)}
		onchange={(end, span) => set({ end, span: String(span) })}
	/>
</PageHeading>

{#await data}
	<p class="muted">Loading…</p>
{:then d}
	{@const v = view(d.report, d.ref, query.get('commodity'))}
	{@const code = v.commodity ? d.ref.commodities.get(v.commodity)?.code : undefined}
	<OneRow label="Report controls">
		<select
			value={bucket}
			onchange={(e) => set({ by: e.currentTarget.value === 'week' ? 'week' : '' })}
			aria-label="By"
		>
			<option value="month">By month</option>
			<option value="week">By week</option>
		</select>
		{#if v.ids.length > 1}
			<select
				value={v.commodity}
				onchange={(e) => set({ commodity: e.currentTarget.value })}
				aria-label="Commodity"
			>
				{#each v.ids as c (c)}
					<option value={c}>{d.ref.commodities.get(c)?.code ?? c}</option>
				{/each}
			</select>
		{/if}
	</OneRow>

	{#if v.periods.length}
		{@const all = (f: Flow) => sum([f.paid, f.due])}
		<section class="card">
			<Chart
				kind="columns"
				labels={v.periods.map((p) => label(p.start))}
				series={[
					{ name: 'Income', values: v.periods.map((p) => sum([all(p.income), p.income.other])) },
					{ name: 'Recurring expenses', values: v.periods.map((p) => all(p.expense)) },
					{ name: 'Other expenses', values: v.periods.map((p) => p.expense.other) }
				]}
				{code}
			/>
		</section>

		<Section label="By period" tag="section">
			{#snippet children(look)}
				{#if look === 'wide'}
					<div class="card table">
						<table>
							<thead>
								<tr>
									<th>{bucket === 'month' ? 'Month' : 'Week'}</th>
									<th class="num">Recurring income</th>
									<th class="num">Other income</th>
									<th class="num">Recurring expenses</th>
									<th class="num">Other expenses</th>
									<th class="num">Left</th>
								</tr>
							</thead>
							<tbody>
								{#each v.periods as p (p.start)}
									<tr>
										<td class="name">{label(p.start)}</td>
										{#each kinds as k (k)}
											<td class="num">{@render recurring(p[k], p.start, k, v.commodity)}</td>
											<td class="num">{@render other(p[k], p.start, k, v.commodity)}</td>
										{/each}
										<td class="num strong"><Amount value={p.left} /></td>
									</tr>
								{/each}
							</tbody>
						</table>
					</div>
				{:else}
					{#each v.periods as p (p.start)}
						<div class="card">
							<h3>
								<span>{label(p.start)}</span>
								<span>Left <Amount value={p.left} {code} /></span>
							</h3>
							<dl>
								{#each kinds as k (k)}
									<dt>Recurring {k === 'income' ? 'income' : 'expenses'}</dt>
									<dd>{@render recurring(p[k], p.start, k, v.commodity)}</dd>
									{#if !none(p[k].other)}
										<dt>Other {k === 'income' ? 'income' : 'expenses'}</dt>
										<dd>{@render other(p[k], p.start, k, v.commodity)}</dd>
									{/if}
								{/each}
							</dl>
						</div>
					{/each}
				{/if}
			{/snippet}
		</Section>

		{#each kinds as k (k)}
			{@const items = v.items.filter((i) => i.kind === k)}
			{#if items.length}
				<h2>{titles[k]}</h2>
				<Section label="{titles[k]}, one by one" tag="section">
					{#snippet children(look)}
						{#if look === 'wide'}
							<div class="card table">
								<table>
									<thead>
										<tr>
											<th>Name</th>
											{#each v.periods as p (p.start)}<th class="num">{label(p.start)}</th>{/each}
										</tr>
									</thead>
									<tbody>
										{#each items as i (i.id)}
											<tr>
												<td class="name">{i.name}</td>
												{#each v.periods as p (p.start)}
													<td class="num">
														{@render cell(cellOf(d.report.dues, i.id, p.start), i.id, p.start)}
													</td>
												{/each}
											</tr>
										{/each}
									</tbody>
								</table>
							</div>
						{:else}
							{#each items as i (i.id)}
								<div class="card">
									<h3>{i.name}</h3>
									<dl>
										{#each v.periods as p (p.start)}
											{@const c = cellOf(d.report.dues, i.id, p.start)}
											{#if c}
												<dt>{label(p.start)}</dt>
												<dd>{@render cell(c, i.id, p.start)}</dd>
											{/if}
										{/each}
									</dl>
								</div>
							{/each}
						{/if}
					{/snippet}
				</Section>
			{/if}
		{/each}
	{:else}
		<p class="muted">Nothing in this range.</p>
	{/if}
{:catch error}
	<Failure {error} />
{/await}

{#snippet recurring(
	f: Flow,
	start: string,
	kind: Schemas['RecurringKind'],
	commodity: string | undefined
)}
	{#if !none(f.paid)}
		<a href={link(start, commodity, { kind: [kind], recurring: true })}>
			<Amount value={f.paid} />
		</a>
	{/if}
	{#if !none(minus(f.expected, f.paid))}
		<div class="muted">expected <Amount value={f.expected} /></div>
	{/if}
{/snippet}

{#snippet other(
	f: Flow,
	start: string,
	kind: Schemas['RecurringKind'],
	commodity: string | undefined
)}
	{#if !none(f.other)}
		<a href={link(start, commodity, { kind: [kind], recurring: false })}>
			<Amount value={f.other} />
		</a>
	{/if}
{/snippet}

{#snippet cell(c: Cell | undefined, item: string, start: string)}
	{#if c?.paid}
		<a href={link(start, undefined, { recurring_id: [item] })}><Amount value={c.paid} /></a>
	{/if}
	{#if c?.status && c.expected}
		{@const m = dueMarks[c.status]}
		<div class="muted">
			<Mark tone={m.tone} label={m.label} quiet={c.status === 'upcoming'} />
			<Amount value={c.expected} />
		</div>
	{/if}
{/snippet}

<style>
	.card {
		margin-bottom: var(--space-4);
		padding: var(--space-4);
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	h3 {
		display: flex;
		justify-content: space-between;
		gap: var(--space-3);
		margin: 0 0 var(--space-2);
	}
	dl {
		display: grid;
		grid-template-columns: minmax(0, 1fr) max-content;
		gap: var(--space-1) var(--space-3);
		margin: 0;
	}
	dt {
		color: var(--color-text-muted);
	}
	dd {
		margin: 0;
		text-align: right;
	}
	.table {
		padding: 0;
	}
	.name {
		white-space: nowrap;
	}
	.strong {
		font-weight: var(--weight-strong);
	}
</style>
