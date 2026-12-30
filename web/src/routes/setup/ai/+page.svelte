<script lang="ts">
	// Compares the versions of AI on past months; and what local AI learns
	// from, as a file.
	import { api, ok, type Schemas } from '#lib/api/client.ts';
	import Button from '#lib/components/Button.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import PageHeading from '#lib/components/PageHeading.svelte';
	import Section from '#lib/components/Section.svelte';
	import Tag from '#lib/components/Tag.svelte';
	import { stampName } from '#lib/dates.ts';
	import {
		asText,
		cells,
		columns,
		compared,
		remoteSaid,
		title,
		type Evaluation
	} from '#lib/views/evaluations.ts';

	/** How often a running evaluation is asked how far it is. */
	const EVERY = 2000;

	let busy = $state(false);
	let failure: unknown = $state(null);

	let evaluations: Evaluation[] = $state([]);
	let versions: Schemas['Versions'] | null = $state(null);
	let copied: string | null = $state(null);
	const running = $derived(evaluations.some((e) => e.state === 'running'));

	async function read() {
		evaluations = ok(await api.GET('/api/v1/suggesters/evaluations')).items;
	}
	Promise.all([
		read(),
		api.GET('/api/v1/suggesters').then((r) => {
			versions = ok(r);
		})
	]).catch((e) => (failure = e));

	$effect(() => {
		if (!running) return;
		// A read that fails is tried again.
		const timer = setInterval(() => read().catch(() => {}), EVERY);
		return () => clearInterval(timer);
	});

	async function run(act: () => Promise<unknown>) {
		busy = true;
		failure = null;
		try {
			await act();
			await read();
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}

	const evaluate = (remote: boolean, months?: number) =>
		run(async () =>
			ok(await api.POST('/api/v1/suggesters/evaluations', { body: { remote, months } }))
		);

	function withRemote(e: Evaluation) {
		const n = e.result?.requests;
		if (confirm(`Ask remote AI? It takes about ${n} paid ${n === 1 ? 'request' : 'requests'}.`))
			evaluate(true, e.months);
	}

	const remove = (id: string) =>
		run(async () =>
			ok(await api.DELETE('/api/v1/suggesters/evaluations/{id}', { params: { path: { id } } }))
		);

	async function copy(e: Evaluation) {
		try {
			await navigator.clipboard.writeText(asText(e));
			copied = e.id;
		} catch (x) {
			failure = x;
		}
	}

	async function download() {
		busy = true;
		failure = null;
		try {
			const labeled = ok(await api.GET('/api/v1/suggesters/labeled'));
			const url = URL.createObjectURL(
				new Blob([JSON.stringify(labeled)], { type: 'application/json' })
			);
			const a = document.createElement('a');
			a.href = url;
			a.download = 'exchequer-labeled-history.json';
			a.click();
			// Safari reads it after the click.
			setTimeout(() => URL.revokeObjectURL(url), 60_000);
		} catch (e) {
			failure = e;
		} finally {
			busy = false;
		}
	}
</script>

{#snippet name(version: string, inUse: boolean)}
	{version}
	{#if inUse}<Tag text="in use" />{/if}
{/snippet}

<PageHeading>
	<h1>AI</h1>
	<Button onclick={() => evaluate(false)} disabled={busy || running}>Evaluate versions</Button>
	<Button onclick={download} disabled={busy}>Download labeled history</Button>
</PageHeading>
{#if failure}<Failure error={failure} />{/if}

{#if versions}
	<dl class="versions">
		<dt>Local AI</dt>
		<dd>
			{#each versions.local as v (v.id)}<span>{@render name(v.id, v.in_use)}</span>{/each}
		</dd>
		<dt>Remote AI</dt>
		<dd>
			{#if versions.remote}
				{#each versions.questions as v (v.version)}
					<span>{@render name(`questions v${v.version}`, v.in_use)}</span>
				{/each}
			{:else}<Tag text="not set up" />{/if}
		</dd>
	</dl>
{/if}

{#each evaluations as e (e.id)}
	<Section tag="section" label={`Evaluation of ${title(e)}`}>
		{#snippet children(look)}
			<div class="card">
				<div class="top" class:narrow={look === 'narrow'}>
					<div>
						<h2 class="title-3">{title(e)}</h2>
						<div class="muted small">{remoteSaid(e)} · {stampName(e.created_at)}</div>
					</div>
					<div class="actions" class:narrow={look === 'narrow'}>
						{#if e.state === 'done'}
							<Button onclick={() => copy(e)}>{copied === e.id ? 'Copied' : 'Copy'}</Button>
							{#if !e.remote && e.result?.requests}
								<Button onclick={() => withRemote(e)} disabled={busy || running}>
									Include remote AI
								</Button>
							{/if}
						{/if}
						<Button danger onclick={() => remove(e.id)} disabled={busy}>
							{e.state === 'running' ? 'Stop' : 'Delete'}
						</Button>
					</div>
				</div>
				{#if e.state === 'running'}
					<label class="progress">
						<progress max={e.months} value={e.months_done}></progress>
						{e.months_done} of {e.months} months
					</label>
				{:else if e.state === 'failed'}
					<p class="failed">Failed: {e.failure}</p>
				{:else if look === 'wide'}
					<table>
						<thead>
							<tr>
								<th>Suggested</th><th>Version</th>
								{#each columns as c (c)}<th class="num">{c}</th>{/each}
							</tr>
						</thead>
						{#each compared(e) as c (c.label)}
							<tbody>
								{#each c.lines as f, i (f.version)}
									<tr>
										{#if i === 0}
											<td rowspan={c.lines.length}>
												{c.label}
												<div class="muted small">{c.asked} times</div>
											</td>
										{/if}
										<td class="version">{@render name(f.version, f.inUse)}</td>
										{#each cells(f) as v, j (j)}<td class="num">{v}</td>{/each}
									</tr>
								{/each}
							</tbody>
						{/each}
					</table>
				{:else}
					{#each compared(e) as c (c.label)}
						<h3>{c.label} <span class="muted small">{c.asked} times</span></h3>
						{#each c.lines as f (f.version)}
							<div>{@render name(f.version, f.inUse)}</div>
							<dl class="figures">
								{#each cells(f) as v, j (j)}
									{#if v}
										<dt>{columns[j]}</dt>
										<dd>{v}</dd>
									{/if}
								{/each}
							</dl>
						{/each}
					{/each}
				{/if}
			</div>
		{/snippet}
	</Section>
{/each}

<style>
	.versions,
	.figures {
		display: grid;
		gap: var(--space-1) var(--space-4);
		margin: 0 0 var(--space-4);
	}
	.versions {
		grid-template-columns: max-content minmax(0, 1fr);
	}
	.figures {
		grid-template-columns: minmax(0, 1fr) max-content;
	}
	dt {
		color: var(--color-text-muted);
	}
	dd {
		margin: 0;
	}
	.figures dd {
		text-align: right;
	}
	.versions dd {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1) var(--space-4);
	}
	.card {
		margin-bottom: var(--space-5);
		padding: var(--space-4);
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	.top {
		display: flex;
		justify-content: space-between;
		align-items: start;
		gap: var(--space-3) var(--space-5);
		margin-bottom: var(--space-3);
	}
	.top h2 {
		margin: 0;
	}
	.actions {
		display: flex;
		flex: none;
		gap: var(--space-3);
	}
	.top.narrow,
	.actions.narrow {
		flex-direction: column;
		align-items: start;
	}
	.progress {
		display: flex;
		align-items: center;
		gap: var(--space-3);
	}
	.failed {
		margin: 0;
		color: var(--color-danger-text);
	}
	.version {
		white-space: nowrap;
	}
	tbody + tbody > :global(tr:first-child td) {
		border-top: var(--border-width) solid var(--color-border);
	}
</style>
