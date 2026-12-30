<script lang="ts">
	import Button from '#lib/components/Button.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { page } from '$app/state';
	import { tick, untrack } from 'svelte';
	import { all, api, ApiError, done, ok, resume, type Schemas } from '#lib/api/client.ts';
	import Amount from '#lib/components/Amount.svelte';
	import ChangeRow from '#lib/components/ChangeRow.svelte';
	import Committed from '#lib/components/Committed.svelte';
	import Failure from '#lib/components/Failure.svelte';
	import Field from '#lib/components/Field.svelte';
	import Mark from '#lib/components/Mark.svelte';
	import NoValue from '#lib/components/NoValue.svelte';
	import Tag from '#lib/components/Tag.svelte';
	import Quantities from '#lib/components/Quantities.svelte';
	import RowForm from '#lib/components/RowForm.svelte';
	import RowStatus from '#lib/components/RowStatus.svelte';
	import Section from '#lib/components/Section.svelte';
	import SplitLines, { type Field as SplitField } from '#lib/components/SplitLines.svelte';
	import StagedActions from '#lib/components/StagedActions.svelte';
	import StateCounts from '#lib/components/StateCounts.svelte';
	import SuggestionBadge from '#lib/components/SuggestionBadge.svelte';
	import Tags from '#lib/components/Tags.svelte';
	import TransactionRow from '#lib/components/TransactionRow.svelte';
	import Values from '#lib/components/Values.svelte';
	import Working from '#lib/components/Working.svelte';
	import Who from '#lib/components/Who.svelte';
	import { dayName, stampName } from '#lib/dates.ts';
	import { negate } from '#lib/money.ts';
	import { hashQuery } from '#lib/query.ts';
	import { accountLabel, accountsByOwner } from '#lib/names.ts';
	import { forgetReference, reference, sorted, type Reference } from '#lib/reference.ts';
	import { transactionsById } from '#lib/transactions.ts';
	import {
		changeKey,
		createNames,
		named,
		newNames,
		setting,
		withNames,
		withStaged,
		type StagedChange
	} from '#lib/views/changes.ts';
	import { newCounterparties } from '#lib/views/editor.ts';
	import {
		fixedSide,
		rowDraft,
		rowProblems,
		rowUpdate,
		whole,
		type RowDraft
	} from '#lib/views/review.ts';
	import {
		agentMark,
		choiceName,
		commitLine,
		labelNames,
		labelState,
		mergeRows,
		rowKey,
		same,
		setName,
		sideOf,
		states,
		statusWords,
		together,
		unconfirmedQuestion,
		type Side
	} from '#lib/views/staging.ts';
	import { about, type Job } from '#lib/api/jobs.svelte.ts';
	import { otherThanExpected } from '#lib/views/recurring.ts';
	import { effectOn, recurringNames } from '#lib/views/transactions.ts';

	type Row = Schemas['StagedRow'];
	type State = Schemas['ReviewState'];
	type Label = Schemas['Label'];
	const labels = Object.keys(labelNames) as Label[];
	/** The choices of a row whose statement has no account yet. */
	const waiting = (['add', 'omit'] as const).map((d) => ({
		value: d,
		label: choiceName('no_account', d),
		disabled: true
	}));

	const id = $derived(page.params.id ?? '');

	let ref = $state<Reference | null>(null);
	let imp = $state<Schemas['ChangeSet'] | null>(null);
	let etag = '';
	let rows: Row[] = $state([]);
	/** What the set changes besides its file's rows. */
	let changes: StagedChange[] = $state([]);
	/** The names in the books, and those the set creates. */
	const names = $derived(ref && withStaged(ref, changes));
	let txs: Map<string, Schemas['Transaction']> = $state(new Map());
	// The rows of one state, or all.
	let shown = $state<State | ''>('');
	// The rows the filter picked, kept while you work on them:
	// a row you change stays on screen until the filter is picked again.
	let pinned: Set<string> | null = $state(null);
	let open: string | null = $state(null);
	/** The open row's form: as it is now. */
	type Form = {
		draft: RowDraft;
		tried: boolean;
		busy: boolean;
		failure: unknown;
	};
	let form: Form | null = $state(null);
	/** What the row being edited became meanwhile: shown once it's closed or
	 * saved. */
	let held: Row | null = null;
	let heldChange: StagedChange | null = null;
	/** It was committed or discarded elsewhere. */
	let gone = $state(false);
	let result: Schemas['Committed'] | null = $state(null);
	/** What it's called, kept once it's committed. */
	let name = $state('');
	let notice = $state('');
	let failure: unknown = $state(null);
	let busy = $state(false);
	/** Commit asked about unconfirmed rows, and waits for an answer. */
	let asking = $state(false);

	async function load() {
		try {
			await read();
		} catch (e) {
			failure = e;
		}
	}

	async function read() {
		const r = await api.GET('/api/v1/staging/{id}', { params: { path: { id } } });
		const now = ok(r);
		const [fresh, others] = await Promise.all([
			all((query) => api.GET('/api/v1/staging/{id}/rows', { params: { path: { id }, query } })),
			api.GET('/api/v1/staging/{id}/changes', { params: { path: { id } } }).then(ok)
		]);
		await known(fresh, others);
		const matched = fresh.flatMap((r) => (r.match_transaction_id ? [r.match_transaction_id] : []));
		const more = await transactionsById(matched.filter((m) => !txs.has(m)));
		if (more.size) txs = new Map([...txs, ...more]);
		await steady(() => {
			if (!same(imp, now)) imp = now;
			name = setName(now);
			etag = r.response.headers.get('etag') ?? '';
			({ rows, held } = mergeRows(rows, fresh, form ? open : null, rowKey));
			({ rows: changes, held: heldChange } = mergeRows(changes, others, open, changeKey));
			// The rows on screen stay there, changed or not.
			if (shown && !pinned) pin(shown);
		});
	}

	/** Names added since the page opened, by whoever else is at work. */
	async function known(fresh: Row[], others: StagedChange[]) {
		if (!ref) return;
		const r = withStaged(ref, others);
		const fields = fresh.map((row) => [row, ...row.splits]);
		if (
			named(fields, r) &&
			named(
				others.map((c) => [c.set, c.after]),
				r
			)
		)
			return;
		forgetReference();
		ref = await reference();
	}

	/** Keeps the first row in view where it is while rows above it change
	 * height, where the browser doesn't. */
	async function steady(update: () => void) {
		const anchored = CSS.supports('overflow-anchor', 'auto');
		const seen = anchored
			? undefined
			: [...rows.map((r) => `row-${anchor(r)}`), ...changes.map((c) => `change-${changeKey(c)}`)]
					.map((at) => document.getElementById(at))
					.find((e) => e && e.getBoundingClientRect().bottom > 0);
		const top = seen?.getBoundingClientRect().top;
		update();
		if (!seen || top === undefined) return;
		await tick();
		window.scrollBy(0, seen.getBoundingClientRect().top - top);
	}

	// Someone else may be at work on the set, such as an agent through MCP:
	// while the page is in view, it asks whether anything changed, and reads it
	// again only then.
	const EVERY = 3000;
	let checking = false;
	async function check() {
		if (checking || document.hidden || !imp || !ref || busy) return;
		checking = true;
		queue = queue.then(async () => {
			try {
				const r = await api.GET('/api/v1/staging/{id}', {
					params: { path: { id }, header: { 'If-None-Match': etag } }
				});
				if (r.response.status === 404 && imp) gone = true;
				else if (r.response.ok) await read();
			} catch {
				// Asked again soon.
			}
			checking = false;
		});
	}
	$effect(() => {
		const timer = setInterval(check, EVERY);
		document.addEventListener('visibilitychange', check);
		return () => {
			clearInterval(timer);
			document.removeEventListener('visibilitychange', check);
		};
	});

	reference().then(
		(r) => (ref = r),
		(e) => (failure = e)
	);

	// `?row=0-3`: the row to show, its form open (a transfer pair's other
	// row links here).
	const focus = $derived(hashQuery(page.url).get('row'));
	const anchor = (r: { statement: number; position: number }) => `${r.statement}-${r.position}`;
	/** A link to a transfer pair's other row. */
	const sideLink = (m: Schemas['TransferPair']) =>
		`${resolve('/staging/[id]', { id: m.import_id })}?row=${anchor(m)}`;
	// Rows just brought into view, highlighted for a moment.
	let flashed: Set<string> = $state(new Set());
	let unflash: ReturnType<typeof setTimeout> | undefined;
	async function bring(targets: Row[]) {
		if (!targets.length) return;
		await tick();
		document.getElementById(`row-${anchor(targets[0])}`)?.scrollIntoView({ block: 'center' });
		flashed = new Set(targets.map(rowKey));
		clearTimeout(unflash);
		unflash = setTimeout(() => (flashed = new Set()), 2000);
	}
	async function reveal() {
		const row = focus ? rows.find((r) => anchor(r) === focus) : undefined;
		if (!row) return;
		show('');
		openRow(row);
		await bring([row]);
	}
	// Another set is another page's worth of state.
	$effect(() => {
		void id;
		untrack(() => {
			imp = null;
			rows = [];
			changes = [];
			held = null;
			heldChange = null;
			gone = false;
			open = null;
			form = null;
			result = null;
			notice = '';
			asking = false;
			show('');
			load().then(pickUp).then(reveal);
		});
	});
	$effect(() => {
		void focus;
		untrack(reveal);
	});

	// Edits go one at a time: each needs the ETag the one before returned.
	let queue: Promise<unknown> = Promise.resolve();
	function serial(
		work: () => Promise<void>,
		fail: (e: unknown) => void = (e) => (failure = e)
	): Promise<void> {
		const next = queue.then(async () => {
			failure = null;
			try {
				await work();
			} catch (e) {
				fail(e);
				// Someone else changed the set: show it as it is now.
				if (e instanceof ApiError && e.status === 412) await load();
			}
		});
		queue = next;
		return next;
	}

	/** Does an edit on what's shown. If the set changed first, but not what
	 * the edit is about, it's done on the new version; else that shows. */
	async function onto<T>(about: () => unknown, work: () => Promise<T>): Promise<T> {
		const before = JSON.stringify(about());
		for (let tries = 1; ; tries++) {
			try {
				return await work();
			} catch (e) {
				if (!(e instanceof ApiError && e.status === 412)) throw e;
				await read();
				if (JSON.stringify(about()) !== before) throw new Error(CHANGED, { cause: e });
				if (tries === 5) throw e;
			}
		}
	}
	const CHANGED = 'This changed first, so nothing was done. The new values are shown.';
	/** These rows as the server last had them. */
	const latest = (targets: Row[]) => {
		const keys = new Set(targets.map(rowKey));
		return rows
			.filter((r) => keys.has(rowKey(r)))
			.map((r) => (held && rowKey(held) === rowKey(r) ? held : r));
	};

	/** Shows what the row being edited became. */
	function release() {
		const now = held;
		held = null;
		if (now) rows = rows.map((x) => (rowKey(x) === rowKey(now) ? now : x));
		const change = heldChange;
		heldChange = null;
		if (change) changes = changes.map((x) => (changeKey(x) === changeKey(change) ? change : x));
	}
	function close() {
		open = null;
		form = null;
		release();
	}

	/** Picks a statement's account, or confirms its suggestion; the
	 * rows are worked out again. */
	const setStatement = (s: Schemas['StagedStatement'], body: Schemas['StatementUpdate']) =>
		serial(async () => {
			const about = () => {
				const now = imp?.statements.find((x) => x.position === s.position);
				return [now?.account_id, now?.confirmed];
			};
			await onto(about, async () =>
				ok(
					await api.PATCH('/api/v1/staging/{id}/statements/{position}', {
						params: { path: { id, position: s.position }, header: { 'If-Match': etag } },
						body
					})
				)
			);
			// The file's number may now be the account's.
			if (s.number_last4) forgetReference();
			await load();
		});

	const setRow = (row: Row, body: Schemas['RowUpdate']) =>
		serial(
			async () => {
				await onto(
					() => latest([row]),
					() => patch(row, body)
				);
			},
			(e) => {
				failure = e;
				settle(row);
			}
		);

	/** Puts a row's boxes back to what it says: a click that wasn't done
	 * already moved them. */
	async function settle(row: Row) {
		await tick();
		const now = rows.find((r) => rowKey(r) === rowKey(row));
		const at = document.getElementById(`row-${anchor(row)}`);
		for (const box of at?.querySelectorAll<HTMLInputElement>(
			'input[name^="row-"], input[name="confirmed"]'
		) ?? [])
			box.checked = box.type === 'radio' ? box.value === now?.decision : !!now?.confirmed;
	}

	/** Confirms these, or clears them; the server leaves out those that can't
	 * be. */
	const markConfirmed = (targets: Row[], others: StagedChange[], confirmed: boolean) =>
		serial(async () => {
			const confirm = async (
				body: Omit<Schemas['Confirm'], 'confirmed'>,
				about: () => unknown
			): Promise<void> =>
				onto(about, async () => {
					const r = await api.POST('/api/v1/staging/{id}/confirm', {
						params: { path: { id }, header: { 'If-Match': etag } },
						body: { ...body, confirmed }
					});
					imp = ok(r);
					etag = r.response.headers.get('etag') ?? '';
				});
			for (let k = 0; k < targets.length; k += 500) {
				const some = targets.slice(k, k + 500);
				await confirm(
					{ rows: some.map(({ statement, position }) => ({ statement, position })) },
					() => latest(some)
				);
			}
			if (others.length)
				await confirm({ changes: others.map(({ entity, id }) => ({ entity, id })) }, () =>
					others.map(latestChange)
				);
			await load();
		});

	/** A change as the server last had it. */
	const latestChange = (c: StagedChange) => {
		const now = changes.find((x) => changeKey(x) === changeKey(c));
		return heldChange && changeKey(heldChange) === changeKey(c) ? heldChange : now;
	};

	/** Edits the set: all of it, or nothing. */
	async function patchSet(body: Schemas['SetUpdate']) {
		const r = await api.PATCH('/api/v1/staging/{id}', {
			params: { path: { id }, header: { 'If-Match': etag } },
			body
		});
		imp = ok(r);
		etag = r.response.headers.get('etag') ?? '';
	}

	/** Omits a change or not, confirms it or not. */
	const setChange = (c: StagedChange, edit: { omitted?: boolean; confirmed?: boolean }) =>
		serial(
			async () => {
				await onto(
					() => latestChange(c),
					() => patchSet({ changes: [{ entity: c.entity, id: c.id, ...edit }] })
				);
				await load();
			},
			(e) => {
				failure = e;
				settleChange(c);
			}
		);

	/** Its boxes back to what it says, as [`settle`]. */
	async function settleChange(c: StagedChange) {
		await tick();
		const now = changes.find((x) => changeKey(x) === changeKey(c));
		const at = document.getElementById(`change-${changeKey(c)}`);
		for (const box of at?.querySelectorAll<HTMLInputElement>(
			'input[name^="change-"], input[name="confirmed"]'
		) ?? [])
			box.checked =
				box.type === 'radio' ? (box.value === 'omit') === now?.omitted : !!now?.confirmed;
	}

	/** Saves a change's form, with the counterparties it adds. What a person
	 * saves is theirs, so nothing of it is left to confirm. */
	async function saveChange(c: StagedChange, set: object, fresh: { id: string; name: string }[]) {
		if (heldChange) {
			release();
			throw new Error(OVERTAKEN);
		}
		let failed: unknown;
		await serial(
			async () => {
				await onto(
					() => latestChange(c),
					() =>
						patchSet({
							changes: [...createNames(fresh), setting(c, 'update', set)]
						})
				);
				close();
				await load();
			},
			(e) => {
				failed = heldChange ? new Error(OVERTAKEN) : e;
				release();
			}
		);
		if (failed) throw failed;
	}
	function toggleChange(c: StagedChange) {
		const key = changeKey(c);
		const was = open;
		close();
		if (was !== key) open = key;
	}

	async function patch(row: Row, body: Schemas['RowUpdate']): Promise<Row> {
		const r = await api.PATCH('/api/v1/staging/{id}/rows/{statement}/{position}', {
			params: {
				path: { id, statement: row.statement, position: row.position },
				header: { 'If-Match': etag }
			},
			body
		});
		const updated = ok(r);
		rows = rows.map((x) => (rowKey(x) === rowKey(updated) ? updated : x));
		// A transfer pair's other row shares the choice, and the import's
		// counts follow: both come from the server.
		if ('decision' in body && updated.transfer_pair) await load();
		else {
			const mine = r.response.headers.get('etag') ?? '';
			const i = await api.GET('/api/v1/staging/{id}', { params: { path: { id } } });
			imp = ok(i);
			etag = i.response.headers.get('etag') ?? '';
			// Changed again already: these counts are of rows not shown yet.
			if (etag !== mine) await load();
		}
		return updated;
	}

	/** Where a row is: its statement's account and commodity. */
	function bankOf(row: Row) {
		const s = imp?.statements.find((x) => x.position === row.statement);
		return s?.account_id ? { account: s.account_id, commodity: s.commodity_id } : undefined;
	}

	/** Edit: the row's form opens under it; again, it closes. */
	function openRow(row: Row) {
		close();
		row = rows.find((r) => rowKey(r) === rowKey(row)) ?? row;
		const bank = bankOf(row);
		open = rowKey(row);
		const draft = bank && names ? rowDraft(row, bank, names) : null;
		form = draft ? { draft, tried: false, busy: false, failure: null } : null;
	}
	function toggle(row: Row) {
		if (open === rowKey(row)) close();
		else openRow(row);
	}

	const OVERTAKEN =
		'This row changed while it was being edited. Its new values are shown above. Save again to replace them.';

	/** Saving makes everything the form shows yours; what's still unconfirmed
	 * (a default short of certain) is confirmed, so the row is ready. */
	async function save(row: Row) {
		const f = form;
		if (!f || !names) return;
		f.tried = true;
		if (rowProblems(row, f.draft, names).length) return;
		const r = names;
		if (held) {
			release();
			f.failure = new Error(OVERTAKEN);
			return;
		}
		f.busy = true;
		f.failure = null;
		await serial(
			async () => {
				const fresh = newNames(newCounterparties(f.draft, r));
				const known = new Set([...r.tags.values()].map((t) => t.name));
				if (f.draft.tags.some((t) => !known.has(t))) forgetReference();
				const update = rowUpdate(row, $state.snapshot(f.draft), withNames(r, fresh));
				const saved = await onto(
					() => latest([row]),
					async () => {
						if (!fresh.length) return patch(row, update);
						// Staged with the row that names them.
						const { statement, position } = row;
						await patchSet({
							changes: createNames(fresh),
							rows: [{ statement, position, set: update }]
						});
						await read();
						return latest([row])[0];
					}
				);
				if (saved.state === 'unconfirmed')
					await onto(
						() => latest([saved]),
						() => patch(saved, { confirmed: true })
					);
				close();
			},
			(e) => {
				f.failure = held ? new Error(OVERTAKEN) : e;
				release();
			}
		);
		f.busy = false;
	}

	const matching = (s: State) => [
		...rows.filter((r) => r.state === s).map(rowKey),
		...changes.filter((c) => c.state === s).map(changeKey)
	];
	function pin(s: State | '') {
		pinned = s ? new Set(matching(s)) : null;
	}
	function show(s: State | '') {
		shown = s;
		pin(s);
	}

	/** The other side's name: an account (a transfer), a counterparty, or
	 * none (someone outside, unknown who). */
	function sideName(r: Reference, side: Side): string | null {
		if (!side) return null;
		if ('account' in side) {
			const a = r.accounts.get(side.account);
			return a ? accountLabel(a, r) : '?';
		}
		return side.counterparty ? (r.counterparties.get(side.counterparty)?.name ?? '?') : null;
	}

	/** The other side's name when it's a built-in counterparty (Cash…): a tag. */
	function sideTag(r: Reference, side: Side): string | undefined {
		if (!side || 'account' in side || !side.counterparty) return undefined;
		const c = r.counterparties.get(side.counterparty);
		return c?.system ? c.name : undefined;
	}

	function nameOf(r: Reference, label: Label, value: string | null | undefined): string | null {
		if (!value) return null;
		const from = { category: r.categories, purpose: r.parties, recurring: r.recurring };
		const named = label === 'counterparty' ? undefined : from[label].get(value);
		return named?.name ?? '?';
	}

	/** A label's value on screen, by name; `null` while it's unset. */
	function valueOf(r: Reference, row: Row, label: Label): string | null {
		if (row.missing.includes(label)) return null;
		if (label === 'counterparty') return sideName(r, sideOf(row));
		const ids = {
			category: row.category_id,
			purpose: row.purpose_id,
			recurring: row.recurring_id
		};
		return nameOf(r, label, ids[label]);
	}

	type Answer = {
		data?: Schemas['Committed'];
		error?: Schemas['Problem'];
		response: Response;
	};
	const commit = () =>
		committing(() =>
			api.POST('/api/v1/staging/{id}/commit', {
				params: { path: { id }, header: { 'If-Match': etag } }
			})
		);
	async function committing(ask: () => Promise<Answer>) {
		busy = true;
		notice = '';
		asking = false;
		await serial(async () => {
			const r = await ask();
			if (r.response.status === 409 && r.error?.detail?.includes('again')) {
				notice = 'The ledger changed since these rows were checked. Here they are again.';
				await load();
				return;
			}
			if (r.response.status === 412) {
				notice = 'This changed before it was committed. This is how it is now.';
				await load();
				return;
			}
			result = ok(r);
			// What was due may be paid now.
			forgetReference();
			imp = null;
		});
		busy = false;
	}

	/** What runs on this set. */
	const job = $derived(about({ subject: id }).at(0));

	/** What was running on this set when the page opened, or ended while it
	 * was closed. */
	async function pickUp() {
		const of = id;
		let last: Job | undefined;
		try {
			[last] = ok(await api.GET('/api/v1/jobs', { params: { query: { subject: of } } }));
		} catch {
			// The set shows either way.
		}
		if (!last || of !== id) return;
		const j = last;
		const missing = failure instanceof ApiError && failure.status === 404;
		if (!j.answer) {
			if (j.kind === 'commit') await committing(() => resume(j));
			else {
				busy = true;
				await serial(async () => {
					ok(await resume(j));
					await load();
				});
				busy = false;
			}
		} else if (missing && j.kind === 'commit' && j.answer.status === 200) {
			await committing(() => resume(j));
		} else if (imp && j.answer.status >= 500 && j.version === etag) {
			failure = new ApiError(j.answer.status, j.answer.body as Schemas['Problem'] | undefined);
		}
	}

	/** Commit; with anything unconfirmed left, ask once first. */
	function tryCommit(i: Schemas['ChangeSet']) {
		if (unconfirmedQuestion(i.readiness)) asking = true;
		else commit();
	}

	// Suggestions, labels and transfer pairs worked out again; yours stay.
	let refreshing = $state(false);
	async function refresh() {
		refreshing = true;
		notice = '';
		await serial(async () => {
			await onto(
				() => null,
				async () =>
					ok(
						await api.POST('/api/v1/staging/{id}/refresh', {
							params: { path: { id }, header: { 'If-Match': etag } }
						})
					)
			);
			await load();
		});
		refreshing = false;
	}

	async function discard() {
		if (!confirm('Discard this? Nothing of it enters the ledger.')) return;
		await serial(async () => {
			done(
				await api.DELETE('/api/v1/staging/{id}', {
					params: { path: { id }, header: { 'If-Match': etag } }
				})
			);
			await goto(resolve('/staging'));
		});
	}

	const visible = $derived(pinned ? rows.filter((r) => pinned?.has(rowKey(r))) : rows);
	const visibleChanges = $derived(
		pinned ? changes.filter((c) => pinned?.has(changeKey(c))) : changes
	);
	const unconfirmed = <T extends { state: State }>(shown: T[]) =>
		shown.filter((r) => r.state === 'unconfirmed');
	/** What a tick-all box covers: the unconfirmed rows shown, and those
	 * confirmed since. It's ticked once they all are. */
	const tickable = <T extends { state: State; confirmed: boolean }>(shown: T[]) =>
		shown.filter((r) => r.state === 'unconfirmed' || (r.confirmed && r.state !== 'omitted'));
	const allTicked = (covered: { confirmed: boolean }[]) =>
		covered.length > 0 && covered.every((r) => r.confirmed);
	const covered = $derived(tickable(visible));
	const coveredChanges = $derived(tickable(visibleChanges));
	/** The open form's splits, for its Add split. */
	let lines: SplitLines | undefined = $state();
	const several = (n: number, one: string, many: string) => `${n} ${n === 1 ? one : many}`;
</script>

{#snippet block(state: State, title: string)}
	<Mark tone={states[state].tone} label={states[state].label} quiet />
	<span class="title">{title}</span>
{/snippet}

{#snippet by(row: Row, field: Schemas['RowField'])}
	{@const mark = agentMark(row, field)}
	{#if mark}<SuggestionBadge suggestion={mark} compact />{/if}
{/snippet}

<p class="back"><a href={resolve('/staging')}>← Staging</a></p>

{#if result && names}
	<h1 class="file">{name || 'Set'}</h1>
	<Committed committed={result} ref={names} />
{:else if gone}
	<h1 class="file">{name}</h1>
	<p>This was committed or discarded.</p>
{:else if imp && names}
	{@const r = names}
	{@const i = imp}
	{@const line = commitLine(i.readiness)}
	<h1 class="file">{name}</h1>
	<p class="muted uploaded">
		{i.format ? 'Uploaded' : 'Started'}
		{stampName(i.created_at)} by <Who who={i} />
	</p>

	<Section label="Set" tag="section">
		{#snippet children(look)}
			{#each i.statements as s (s.position)}
				{@const code = r.commodities.get(s.commodity_id)?.code}
				{@const sg = s.suggested_account}
				<section class="block {states[s.state].tone}">
					<div class="head">
						{@render block(
							s.state,
							s.number_last4 ? `Statement …${s.number_last4}` : 'Statement, no account number'
						)}
					</div>
					<dl class="facts">
						<dt><label for="account-{s.position}">Account</label></dt>
						<dd>
							<select
								id="account-{s.position}"
								value={s.account_id ?? ''}
								onchange={(e) => setStatement(s, { account_id: e.currentTarget.value || null })}
							>
								{#if !s.account_id}<option value="" disabled>Choose…</option>{/if}
								{#each accountsByOwner(r).filter((a) => !a.archived || a.id === s.account_id) as a (a.id)}
									<option value={a.id}>{accountLabel(a, r)}</option>
								{/each}
							</select>
							{#if !s.account_id}<div class="under"><NoValue kind="unknown" /></div>{/if}
						</dd>
						<dd class="aside">
							{#if sg && s.account_suggested}<SuggestionBadge suggestion={sg} compact />{/if}
						</dd>
						{#if sg && (s.account_suggested || s.confirmed)}
							<dt></dt>
							<dd>
								<label class="choice">
									<input
										type="checkbox"
										checked={s.confirmed}
										onchange={(e) => setStatement(s, { confirmed: e.currentTarget.checked })}
									/>
									Confirmed
								</label>
							</dd>
							<dd class="aside"></dd>
						{/if}
						<dt>Rows</dt>
						<dd><StateCounts rows={s.rows} /></dd>
						<dd class="aside"></dd>
						{#if s.ledger}
							<dt>Balance</dt>
							<dd><Amount value={s.ledger.amount} {code} /> on {dayName(s.ledger.date)}</dd>
							<dd class="aside"></dd>
						{/if}
						{#if s.skipped.length}
							<dt>Skipped</dt>
							<dd>
								<details>
									<summary>
										{several(s.skipped.length, "line couldn't be read", "lines couldn't be read")}
									</summary>
									<ul class="skipped">
										{#each s.skipped as l (l.line)}<li>Line {l.line}: {l.reason}</li>{/each}
									</ul>
								</details>
							</dd>
							<dd class="aside"></dd>
						{/if}
					</dl>
				</section>
			{:else}
				{#if i.format}<p class="muted">The file has no statements.</p>{/if}
			{/each}

			<div class="filters">
				<StateCounts rows={together(i.readiness.rows, i.readiness.changes)} {shown} pick={show} />
			</div>

			{#if notice}<p class="notice" role="status">{notice}</p>{/if}
			{#if failure}<Failure error={failure} />{/if}

			<div class="actions" class:narrow={look === 'narrow'}>
				<div class="commit">
					<Button disabled={busy || !!job || line.blocked} onclick={() => tryCommit(i)}>
						Commit
					</Button>
					<span class="commit-line">
						{#if line.blocked}<Mark tone="error" label="Incomplete" quiet />{/if}
						{line.text}
					</span>
				</div>
				<div class="others">
					{#if i.format}
						<Button disabled={busy || !!job || refreshing} onclick={refresh}>
							{refreshing ? 'Refreshing…' : 'Refresh suggestions'}
						</Button>
					{/if}
					<Button danger disabled={busy || !!job} onclick={discard}>Discard</Button>
				</div>
			</div>
			{#if job}<Working {job} />{/if}
			{#if asking}
				<div class="ask" role="alertdialog" aria-label="Commit with unconfirmed rows">
					<p>
						<Mark tone="warning" label="Unconfirmed" quiet />
						{unconfirmedQuestion(i.readiness)}
					</p>
					<div class="buttons">
						<Button disabled={busy} onclick={commit}>Commit anyway</Button>
						<Button onclick={() => (asking = false)}>Cancel</Button>
					</div>
				</div>
			{/if}
		{/snippet}
	</Section>

	<!-- What runs on it changes it: nothing's edited meanwhile. -->
	<div inert={busy || !!job} class:waiting={!!job}>
		{#if i.format}
			{@render bankRows(i, r)}
		{/if}
		{#if changes.length || !i.format}
			{#if i.format}<h2>Other changes</h2>{/if}
			<Section label="Changes" tag="section">
				{#snippet children(look)}
					<div class="rows">
						{@render bar(look, unconfirmed(visibleChanges).length, coveredChanges, (all) =>
							markConfirmed([], all ? unconfirmed(visibleChanges) : coveredChanges, all)
						)}
						{#each visibleChanges as c (changeKey(c))}
							<ChangeRow
								change={c}
								ref={r}
								open={open === changeKey(c)}
								ontoggle={() => toggleChange(c)}
								onset={(edit) => setChange(c, edit)}
								onsave={(set, fresh) => saveChange(c, set, fresh)}
							/>
						{:else}
							<p class="muted none">No changes.</p>
						{/each}
					</div>
				{/snippet}
			</Section>
		{/if}
	</div>
{:else if failure}
	<Failure error={failure} />
{:else}
	<p class="muted">Loading…</p>
{/if}

{#snippet bar(
	look: string,
	left: number,
	ticked: { confirmed: boolean }[],
	confirm: (all: boolean) => void
)}
	<div class="bar" class:narrow={look === 'narrow'}>
		<span>
			<Mark tone="warning" label="Unconfirmed" quiet />
			{several(left, 'unconfirmed row', 'unconfirmed rows')}
		</span>
		<label class="choice tick-all" class:off={!ticked.length}>
			<input
				type="checkbox"
				checked={allTicked(ticked)}
				disabled={!ticked.length || busy}
				onchange={() => confirm(!allTicked(ticked))}
			/>
			Confirmed: all {ticked.length}
		</label>
	</div>
{/snippet}

{#snippet bankRows(i: Schemas['ChangeSet'], r: Reference)}
	<Section label="Rows" tag="section">
		{#snippet children(look)}
			<div class="rows">
				{@render bar(look, unconfirmed(visible).length, covered, (all) =>
					markConfirmed(all ? unconfirmed(visible) : covered, [], all)
				)}
				{#each visible as row (rowKey(row))}
					{@const s = i.statements.find((x) => x.position === row.statement)}
					{@const code = s ? r.commodities.get(s.commodity_id)?.code : undefined}
					{@const tx = row.match_transaction_id ? txs.get(row.match_transaction_id) : undefined}
					{@const key = rowKey(row)}
					{@const adds = row.decision === 'add' || row.decision === 'add_separately'}
					{#snippet description()}
						<div>
							{row.set_description ?? row.description}
							{@render by(row, 'description')}
						</div>
						{#if row.set_description}<div class="muted">Bank: {row.description}</div>{/if}
					{/snippet}
					{#snippet amount()}<Amount value={row.amount} {code} />{/snippet}
					{#snippet status()}
						<RowStatus
							tone={states[row.state].tone}
							state={states[row.state].label}
							words={statusWords(row)}
						>
							{#if row.transfer_pair}
								{@const m = row.transfer_pair}
								{@const a = r.accounts.get(m.account_id)}
								{a ? accountLabel(a, r) : '?'}:
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- sideLink resolves -->
								<a href={sideLink(m)}>
									{dayName(m.date)}
									{m.description}
									<Amount value={negate(row.amount)} {code} /> ↗
								</a>
								{#if m.import_id !== i.id}(in {m.file_name ?? 'another file'}){/if}
							{:else if row.match_transaction_id && (row.status === 'duplicate' || row.status === 'possible_duplicate')}
								<a href={resolve('/transactions/[id]', { id: row.match_transaction_id })}>
									{#if tx}{dayName(tx.date)}
										{tx.description}
										{#if s?.account_id}<Quantities
												items={effectOn(tx, s.account_id, r)}
												inline
											/>{/if}
									{:else}A transaction{/if} ↗
								</a>
							{/if}
						</RowStatus>
					{/snippet}
					{#snippet values()}
						<Values>
							{#if row.status === 'no_account'}
								<dt>Account</dt>
								<dd><NoValue kind="unknown" /></dd>
								<dd class="aside"></dd>
							{/if}
							{#if adds && row.splits.length}
								{#each row.splits as p, k (k)}
									{@const side = p.transfer_account_id
										? { account: p.transfer_account_id }
										: { counterparty: p.counterparty_id ?? null }}
									{@const t = sideTag(r, side)}
									<dt>Split {k + 1}</dt>
									<dd>
										{#if t}<Tag text={t} />{:else if sideName(r, side)}{sideName(
												r,
												side
											)}{:else}<NoValue kind="unknown" />{/if}
										<Amount value={p.amount} {code} />
									</dd>
									<dd class="aside">
										{#if k === 0}{@render by(row, 'splits')}{/if}
									</dd>
								{/each}
								{@const paid = recurringNames(row.splits, r)}
								{#if paid.length}
									<dt>Recurring</dt>
									<dd>{paid.join(', ')}</dd>
									<dd class="aside"></dd>
								{/if}
							{:else if adds}
								{#each labels as label (label)}
									<!-- Added as one transfer, the other side is the pair's: said in its status. -->
									<!-- Paying nothing recurring is most rows: not said. -->
									{#if !row.not_applicable.includes(label) && !(label === 'recurring' && !row.recurring_id) && !(label === 'counterparty' && row.transfer_pair && row.decision === 'add')}
										{@const st = labelState(row, label)}
										{@const v = valueOf(r, row, label)}
										{@const t =
											label === 'counterparty' && !row.missing.includes(label)
												? sideTag(r, sideOf(row))
												: undefined}
										{@const other =
											label === 'recurring' && row.recurring_id
												? otherThanExpected(r.recurring.get(row.recurring_id), row.date, row.amount)
												: undefined}
										<dt>{labelNames[label]}</dt>
										<dd>
											{#if t}<Tag text={t} />{:else if v}{v}{:else}<NoValue kind="unknown" />{/if}
											{#if other}<span class="muted">
													expected <Amount value={other} {code} />
												</span>{/if}
										</dd>
										<dd class="aside">
											{#if st.kind === 'suggested'}
												<SuggestionBadge suggestion={st.suggestion} compact />
											{:else}{@render by(row, label)}{/if}
										</dd>
									{/if}
								{/each}
							{/if}
							{#if adds && row.tags.length}
								<dt>Tags</dt>
								<dd>{row.tags.join(', ')}</dd>
								<dd class="aside">{@render by(row, 'tags')}</dd>
							{/if}
						</Values>
					{/snippet}
					{#snippet decided()}<div>{@render by(row, 'decision')}</div>{/snippet}
					{#snippet actions()}
						<StagedActions
							name="row-{key}"
							choices={row.options.length
								? row.options.map((d) => ({ value: d, label: choiceName(row.status, d) }))
								: waiting}
							chosen={row.decision}
							onchoose={(decision) => setRow(row, { decision })}
							by={agentMark(row, 'decision') ? decided : undefined}
							confirmed={row.confirmed}
							confirmable={row.state === 'unconfirmed' || row.confirmed}
							onconfirm={(confirmed) => setRow(row, { confirmed })}
							open={open === key}
							ontoggle={() => toggle(row)}
						/>
					{/snippet}
					{#snippet rowForm()}
						<div id="form-{anchor(row)}">
							{#snippet facts()}
								{#if row.native_id}<span>Bank ID {row.native_id}</span>{/if}
								{#each Object.entries(row.raw as Record<string, unknown>) as [k, v] (k)}
									<span>{k} {typeof v === 'string' ? v : JSON.stringify(v)}</span>
								{/each}
							{/snippet}
							{#if form}
								{@const f = form}
								{@const bank = bankOf(row)}
								{@const one = (n: number) =>
									n === 0 && f.draft.splits.length === 1 && !row.splits.length}
								{@const paired = !!row.transfer_pair && row.decision === 'add'}
								{#snippet badge(n: number, field: SplitField)}
									{@const label = field === 'other' ? 'counterparty' : field}
									{@const st = labelState(row, label)}
									{#if one(n) && st.kind === 'suggested' && !(paired && label === 'counterparty')}
										<SuggestionBadge suggestion={st.suggestion} compact />
									{/if}
								{/snippet}
								{#snippet status(n: number, field: SplitField)}
									{#if one(n) && paired && field === 'other'}The transfer pair's other row{/if}
								{/snippet}
								{#snippet more()}
									{#if bank && adds && row.status !== 'transfer_pair'}
										<Button onclick={() => lines?.add()} disabled={f.busy}>Add split</Button>
									{/if}
								{/snippet}
								<RowForm
									label="Edit {row.description}"
									busy={f.busy}
									issues={f.tried ? rowProblems(row, f.draft, r) : []}
									failure={f.failure}
									onsave={() => save(row)}
									oncancel={() => toggle(row)}
									onreload={load}
									actions={more}
									{facts}
								>
									<Field label="Description" id="description-{anchor(row)}">
										<input
											id="description-{anchor(row)}"
											bind:value={f.draft.description}
											placeholder={row.description}
											maxlength="500"
										/>
									</Field>
									<Field label="Tags" id="tags-{anchor(row)}">
										<Tags
											bind:tags={f.draft.tags}
											known={sorted(r.tags).map((t) => t.name)}
											id="tags-{anchor(row)}"
											label="Tags"
										/>
									</Field>
									{#if bank}
										<SplitLines
											bind:this={lines}
											bind:splits={f.draft.splits}
											ref={r}
											commodity={bank.commodity}
											fixed={{ account: bank.account, side: fixedSide(row) }}
											expected={whole(row)}
											more={false}
											{badge}
											{status}
										/>
									{/if}
								</RowForm>
							{:else}
								<p class="raw muted small">{@render facts()}</p>
							{/if}
						</div>
					{/snippet}
					<TransactionRow
						id="row-{anchor(row)}"
						label="{dayName(row.date)} {row.set_description ?? row.description}"
						date={row.date}
						tone={states[row.state].tone}
						flash={flashed.has(key)}
						muted={row.state === 'omitted'}
						{description}
						{amount}
						{status}
						{values}
						{actions}
						form={open === key ? rowForm : undefined}
					/>
				{:else}
					<p class="muted none">No rows.</p>
				{/each}
			</div>
		{/snippet}
	</Section>
{/snippet}

<style>
	.waiting {
		opacity: 0.6;
	}
	.back {
		margin: 0 0 var(--space-3);
	}
	.file {
		overflow-wrap: anywhere;
		margin-bottom: var(--space-1);
	}
	.uploaded {
		margin: 0 0 var(--space-4);
	}
	h2 {
		margin: var(--space-5) 0 var(--space-3);
	}
	/* A statement with its colour: a strip down its left edge. */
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
	.block.off {
		--strip: var(--color-smoke);
	}
	.head {
		display: flex;
		align-items: baseline;
		gap: var(--space-2);
		margin-bottom: var(--space-2);
		font-weight: var(--weight-strong);
		overflow-wrap: anywhere;
	}
	/* One item per line: names in a column, values using the rest, badges
	   last. */
	.facts {
		display: grid;
		grid-template-columns: max-content minmax(0, 1fr) max-content;
		gap: var(--space-1) var(--space-3);
		align-items: baseline;
		margin: 0;
	}
	.facts dt {
		color: var(--color-text-muted);
	}
	.facts dd {
		margin: 0;
		min-width: 0;
		overflow-wrap: anywhere;
	}
	.facts select {
		width: 100%;
		max-width: var(--field-max);
	}
	.under {
		margin-top: var(--space-1);
	}
	.skipped {
		margin: var(--space-1) 0 0;
		padding-left: var(--space-4);
	}
	.filters {
		margin: var(--space-4) 0 var(--space-3);
	}
	/* The actions: Commit and its line on the left, the rest on the right; or
	   all stacked. Commit never leaves its line. */
	.actions {
		display: flex;
		justify-content: space-between;
		gap: var(--space-3);
		margin-bottom: var(--space-4);
	}
	.actions.narrow {
		flex-direction: column;
		align-items: flex-start;
	}
	.commit,
	.others {
		display: flex;
		align-items: center;
		gap: var(--space-3);
		white-space: nowrap;
	}
	.actions.narrow .commit {
		white-space: normal;
	}
	.actions.narrow .others {
		flex-direction: column;
		align-items: flex-start;
	}
	.ask {
		margin-bottom: var(--space-4);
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
	.notice {
		margin: 0 0 var(--space-3);
		padding: var(--space-3) var(--space-4);
		border-radius: var(--radius-sm);
		background: var(--color-surface-alt);
	}
	.rows {
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-md);
		box-shadow: var(--shadow-1);
	}
	/* Over the rows: how many are unconfirmed, and the box that confirms them
	   all, in the column of the rows' own Confirmed boxes. */
	.bar {
		display: grid;
		grid-template-columns: minmax(0, 1fr) var(--row-actions);
		align-items: center;
		gap: var(--space-3);
		padding: var(--space-2) var(--space-3) var(--space-2) calc(var(--space-3) + 4px);
		border-bottom: var(--border-width) solid var(--color-border);
		background: var(--color-surface-alt);
		border-radius: var(--radius-md) var(--radius-md) 0 0;
	}
	.bar.narrow {
		display: flex;
		flex-wrap: wrap;
		justify-content: space-between;
	}
	.tick-all {
		padding: 0 var(--space-2);
	}
	.tick-all.off {
		color: var(--color-text-muted);
		cursor: default;
	}
	.none {
		margin: 0;
		padding: var(--space-3);
	}
	.raw {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-1) var(--space-4);
		margin: 0;
		font-family: var(--font-mono);
		overflow-wrap: anywhere;
	}
</style>
