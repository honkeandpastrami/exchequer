// The operations of a page that can take a while (server/crates/api/src/jobs.rs).
// Started here or found running when the page opens, they're followed, shown
// (Working.svelte) and ended the same way: a page only says what an answer
// changes in it.
import { onDestroy } from 'svelte';
import { jobs, resume, type Problem } from './api/client';
import { about, type Job } from './api/jobs.svelte';

export type Kind = Job['kind'];
export interface Task {
	kind: Kind;
	/** The set, or the operation undone. */
	subject?: string;
	file?: string;
}
/** Of all the page's, those of these kinds or about this. */
export interface Of {
	kinds?: Kind[];
	subject?: string;
}
// Each kind's answer has its own type, which its request gives.
// eslint-disable-next-line @typescript-eslint/no-explicit-any
export type Answer = { data?: any; error?: Problem; response: Response };

export const taskOf = (j: Job): Task => ({
	kind: j.kind,
	subject: j.subject ?? undefined,
	file: j.file_name ?? undefined
});

export class Tasks {
	#going: Task[] = $state([]);
	#failed: { task: Task; error: unknown }[] = $state([]);
	#left = false;

	/** `ended`: what each kind's answer changes; one that throws failed.
	 * `subject`: what the page is about, if it's about one thing. */
	constructor(
		readonly ended: Partial<Record<Kind, (answer: Answer, task: Task) => unknown>>,
		readonly subject: () => string | undefined = () => undefined
	) {
		onDestroy(() => (this.#left = true));
	}

	#has = (t: Task, of: Of = {}): boolean => {
		const subject = of.subject ?? this.subject();
		return (
			t.kind in this.ended &&
			(!of.kinds || of.kinds.includes(t.kind)) &&
			(subject === undefined || t.subject === subject)
		);
	};

	busy = (of?: Of) => this.#going.some((t) => this.#has(t, of));
	jobs = (of?: Of): Job[] => about({}).filter((j) => this.#has(taskOf(j), of));
	failed = (of?: Of) => this.#failed.filter((f) => this.#has(f.task, of));

	/** Those that failed no longer show. */
	forget = () => (this.#failed = []);

	/** Does it, unless the same is under way; the answer goes to `ended`. */
	async run(task: Task, ask: () => Promise<Answer>): Promise<void> {
		const same = (t: Task) =>
			t.kind === task.kind && t.subject === task.subject && t.file === task.file;
		if (this.#going.some(same)) return;
		this.#failed = this.#failed.filter((f) => !same(f.task));
		this.#going.push(task);
		try {
			const answer = await ask();
			// Not for a page that's gone, or is about something else by now.
			if (this.#left || !this.#has(task)) return;
			if (answer.error?.type !== STOPPED) await this.ended[task.kind]!(answer, task);
		} catch (error) {
			this.#failed.push({ task, error });
		} finally {
			this.#going = this.#going.filter((t) => !same(t));
		}
	}

	/** Goes on with what was running when the page opened; for a page about
	 * one thing, also gives the last that ended. */
	resume = async (): Promise<Job | undefined> => {
		const subject = this.subject();
		const found = await jobs(subject === undefined ? { running: true } : { subject });
		for (const j of found) if (!j.answer && this.#has(taskOf(j))) this.replay(j);
		return found.at(0)?.answer ? found[0] : undefined;
	};
	/** As if the page had asked for it. */
	replay = (j: Job) => this.run(taskOf(j), () => resume(j));
}
const STOPPED = 'urn:exchequer:problem:stopped';
