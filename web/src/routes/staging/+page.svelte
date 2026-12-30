<script lang="ts">
	import Button from '#lib/components/Button.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { all, api, ok, resume, type Schemas } from '#lib/api/client.ts';
	import { about, type Job } from '#lib/api/jobs.svelte.ts';
	import Committed from '#lib/components/Committed.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import Mark from '#lib/components/Mark.svelte';
	import NoValue from '#lib/components/NoValue.svelte';
	import Section from '#lib/components/Section.svelte';
	import StateCounts from '#lib/components/StateCounts.svelte';
	import Who from '#lib/components/Who.svelte';
	import Working from '#lib/components/Working.svelte';
	import { stampName } from '#lib/dates.ts';
	import { accountLabel } from '#lib/names.ts';
	import { reference, type Reference } from '#lib/reference.ts';
	import { allRows, setName, states, unconfirmedQuestion } from '#lib/views/staging.ts';

	let ref: Reference | null = $state(null);
	let staged: Schemas['ChangeSet'][] | null = $state(null);
	let failures: { file: string; error: unknown }[] = $state([]);
	let failure: unknown = $state(null);
	let busy = $state(false);
	let input: HTMLInputElement | undefined = $state();
	/** What the last commit did, per set. */
	let outcomes: { name: string; committed?: Schemas['Committed']; skipped?: string }[] = $state([]);
	let committing = $state(false);
	/** The set whose Commit asks about what's unconfirmed. */
	let asking: string | null = $state(null);

	const ready = $derived.by(() => staged?.filter((i) => i.readiness.state === 'ready') ?? []);

	async function load() {
		try {
			[ref, staged] = await Promise.all([
				reference(),
				all((query) => api.GET('/api/v1/staging', { params: { query } }))
			]);
		} catch (e) {
			failure = e;
		}
	}
	load().then(pickUp);

	/** What was still running when the page opened. */
	async function pickUp() {
		let running: Job[];
		try {
			running = ok(await api.GET('/api/v1/jobs', { params: { query: { running: true } } }));
		} catch {
			// The page shows what's staged either way.
			return;
		}
		await Promise.all(
			running
				.filter((j) => j.kind !== 'undo')
				.map(async (j) => {
					try {
						if (j.kind === 'commit_ready') {
							results(ok(await resume<Schemas['ReadyCommitted']>(j)));
						} else if (j.kind === 'commit') {
							const imp = staged?.find((i) => i.id === j.subject);
							const c = await resume<Schemas['Committed']>(j);
							outcomes = [outcome(imp ? setName(imp) : 'Set', c)];
						} else ok(await resume(j));
					} catch (e) {
						if (j.file_name) failures.push({ file: j.file_name, error: e });
						else failure = e;
					}
					await load();
				})
		);
	}

	/** A job about a set, if one runs. */
	const jobOf = (id: string) => about({ subject: id }).at(0);
	const ahead = $derived(about({ kinds: ['upload', 'commit_ready'] }));
	const uploading = $derived(busy || ahead.some((j) => j.kind === 'upload'));
	const working = $derived(committing || uploading || about({}).some((j) => j.kind !== 'undo'));

	const outcome = (name: string, c: { data?: Schemas['Committed']; error?: Schemas['Problem'] }) =>
		c.data
			? { name, committed: c.data }
			: { name, skipped: c.error?.detail ?? c.error?.title ?? 'refused' };

	function results(r: Schemas['ReadyCommitted']) {
		outcomes = r.results.map((o) => ({
			name: setName(o),
			committed: o.committed ?? undefined,
			skipped: o.skipped ?? undefined
		}));
	}

	async function upload(list: FileList) {
		// A copy: clearing the input empties `list`.
		const files = [...list];
		busy = true;
		failures = [];
		const added: string[] = [];
		for (const f of files) {
			try {
				const imp = ok(
					await api.POST('/api/v1/staging/files', {
						params: { query: { file_name: f.name } },
						body: f as unknown as string,
						bodySerializer: (b) => b,
						headers: { 'Content-Type': 'application/octet-stream' }
					})
				);
				added.push(imp.id);
			} catch (e) {
				failures.push({ file: f.name, error: e });
			}
		}
		busy = false;
		if (input) input.value = '';
		// One file: straight to its review.
		if (added.length === 1 && files.length === 1) {
			await goto(resolve('/staging/[id]', { id: added[0] }));
			return;
		}
		await load();
	}

	/** One set, as it is now; the server refuses it if it's incomplete since. */
	async function commitOne(imp: Schemas['ChangeSet']) {
		committing = true;
		asking = null;
		outcomes = [];
		failure = null;
		try {
			const r = await api.GET('/api/v1/staging/{id}', { params: { path: { id: imp.id } } });
			ok(r);
			const c = await api.POST('/api/v1/staging/{id}/commit', {
				params: {
					path: { id: imp.id },
					header: { 'If-Match': r.response.headers.get('etag') ?? '' }
				}
			});
			outcomes = [outcome(setName(imp), c)];
		} catch (e) {
			failure = e;
		}
		committing = false;
		await load();
	}

	/** Commit; with anything unconfirmed left, ask once first. */
	function tryCommit(imp: Schemas['ChangeSet']) {
		if (unconfirmedQuestion(imp.readiness)) asking = imp.id;
		else commitOne(imp);
	}

	async function commitReady() {
		committing = true;
		asking = null;
		outcomes = [];
		failure = null;
		try {
			const r = ok(
				await api.POST('/api/v1/staging/commit-ready', {
					body: { ids: ready.map((i) => i.id) }
				})
			);
			results(r);
		} catch (e) {
			failure = e;
		}
		committing = false;
		await load();
	}
</script>

<h1>Staging</h1>

<div class="top">
	<Button choice disabled={uploading}>
		{uploading ? 'Uploading…' : 'Upload files'}
		<input
			bind:this={input}
			type="file"
			multiple
			accept=".ofx,.qfx,.qbo,.csv,.txt"
			disabled={uploading}
			onchange={(e) => e.currentTarget.files?.length && upload(e.currentTarget.files)}
		/>
	</Button>
	<Button disabled={working || ready.length === 0} onclick={commitReady}>
		Commit {ready.length} ready
	</Button>
</div>

{#each ahead as j (j.id)}<Working job={j} />{/each}
{#each failures as f (f.file)}
	<div><strong>{f.file}</strong><Failure error={f.error} /></div>
{/each}
{#if failure}<Failure error={failure} />{/if}

{#if ref}
	{#each outcomes as o, k (k)}
		<h2 class="file">{o.name}</h2>
		{#if o.committed}
			<Committed committed={o.committed} {ref} />
		{:else}
			<p class="notice" role="status">Not committed: {o.skipped}</p>
		{/if}
	{/each}
{/if}

{#if ref && staged}
	{@const r = ref}
	<Section label="Staged">
		{#snippet children(look)}
			{#each staged as imp (imp.id)}
				{@const st = imp.readiness.state}
				{@const job = jobOf(imp.id)}
				<section class="block {states[st].tone}">
					<div class="head">
						<span class="title">
							<Mark tone={states[st].tone} label={states[st].label} quiet />
							{setName(imp)}
						</span>
						<a class="go" href={resolve('/staging/[id]', { id: imp.id })}>Review ▸</a>
					</div>
					<dl class="facts" class:narrow={look === 'narrow'}>
						<dt>{imp.format ? 'Uploaded' : 'Started'}</dt>
						<dd>{stampName(imp.created_at)} by <Who who={imp} /></dd>
						<dd class="aside">
							{#if st !== 'incomplete'}
								<Button disabled={working} onclick={() => tryCommit(imp)}>Commit</Button>
							{/if}
						</dd>
						{#if imp.format}
							<dt>Account</dt>
							<dd>
								{#each imp.statements as s (s.position)}
									{@const a = s.account_id ? r.accounts.get(s.account_id) : undefined}
									<div class="statement">
										<Mark tone={states[s.state].tone} label={states[s.state].label} quiet />
										{#if s.number_last4}<span class="number">…{s.number_last4}</span>{/if}
										{#if a}{accountLabel(a, r)}{:else}<NoValue kind="unknown" />{/if}
									</div>
								{:else}
									<NoValue kind="none" />
								{/each}
							</dd>
							<dd class="aside"></dd>
							<dt>Rows</dt>
							<dd><StateCounts rows={imp.readiness.rows} /></dd>
							<dd class="aside"></dd>
						{/if}
						{#if !imp.format || allRows(imp.readiness.changes)}
							<dt>{imp.format ? 'Other changes' : 'Changes'}</dt>
							<dd><StateCounts rows={imp.readiness.changes} /></dd>
							<dd class="aside"></dd>
						{/if}
					</dl>
					{#if job}<Working {job} />{/if}
					{#if asking === imp.id}
						<div class="ask" role="alertdialog" aria-label="Commit with unconfirmed rows">
							<p>
								<Mark tone="warning" label="Unconfirmed" quiet />
								{unconfirmedQuestion(imp.readiness)}
							</p>
							<div class="buttons">
								<Button disabled={working} onclick={() => commitOne(imp)}>Commit anyway</Button>
								<Button onclick={() => (asking = null)}>Cancel</Button>
							</div>
						</div>
					{/if}
				</section>
			{:else}
				<p class="muted">Nothing staged.</p>
			{/each}
		{/snippet}
	</Section>
{:else if !failure}
	<p class="muted">Loading…</p>
{/if}

<style>
	.top {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-3);
		margin-bottom: var(--space-4);
	}
	.file {
		overflow-wrap: anywhere;
	}
	.notice {
		padding: var(--space-3) var(--space-4);
		border-radius: var(--radius-sm);
		background: var(--color-surface-alt);
	}
	.block {
		--strip: var(--color-positive);
		margin-bottom: var(--space-3);
		padding: var(--space-3) var(--space-4);
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-left: 4px solid var(--strip);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	.block.error {
		--strip: var(--color-negative);
	}
	.block.warning {
		--strip: var(--color-warning);
	}
	.head {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-3);
		margin-bottom: var(--space-1);
		font-weight: var(--weight-strong);
	}
	.title {
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.go {
		display: inline-flex;
		align-items: center;
		white-space: nowrap;
		font-weight: var(--weight-normal);
	}
	/* One item per line: names in a column, values using the rest. */
	.facts {
		display: grid;
		grid-template-columns: max-content minmax(0, 1fr) max-content;
		gap: var(--space-1) var(--space-3);
		align-items: baseline;
		margin: 0;
	}
	dt {
		color: var(--color-text-muted);
	}
	dd {
		margin: 0;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.aside {
		justify-self: end;
	}
	.number {
		margin-right: var(--space-2);
		font-variant-numeric: var(--numeric);
	}
	.ask {
		margin-top: var(--space-3);
		padding: var(--space-3) var(--space-4);
		border-left: 4px solid var(--color-warning);
		border-radius: var(--radius-sm);
		background: var(--color-warning-bg);
	}
	.ask p {
		margin: 0 0 var(--space-3);
	}
	.buttons {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-3);
	}
	/* Narrow: names above their values. */
	.facts.narrow {
		grid-template-columns: minmax(0, 1fr) max-content;
	}
	.facts.narrow dt {
		grid-column: 1 / -1;
	}
</style>
