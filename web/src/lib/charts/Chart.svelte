<script lang="ts">
	// A line chart, or one of columns whose series are parts of a whole, stacked,
	// drawn in SVG. Colors and sizes come from the
	// theme tokens (`--chart-*`); values stay strings until placed in pixels.
	import Amount from '../components/Amount.svelte';
	import { formatAmount } from '../money';
	import { axis, labelIndexes, position, stacks, totalAt, type Plotted } from './scale';

	let {
		labels,
		series,
		kind = 'line',
		code
	}: {
		/** One per point along the x axis. */
		labels: string[];
		/** Each has one value per label. */
		series: Plotted[];
		kind?: 'line' | 'columns';
		/** Commodity code shown in the hover box. */
		code?: string;
	} = $props();

	const M = { top: 12, right: 12, bottom: 28, left: 72 };
	let width = $state(0);
	let height = $state(0);
	let hover: number | null = $state(null);

	let parts = $derived(kind === 'columns' ? stacks(series) : []);
	let a = $derived(
		axis(
			kind === 'columns'
				? parts.flat().map((p) => p.to)
				: series.flatMap((s) => s.values.filter((v) => v !== null))
		)
	);
	let plotW = $derived(Math.max(0, width - M.left - M.right));
	let plotH = $derived(Math.max(0, height - M.top - M.bottom));
	let n = $derived(labels.length);
	let band = $derived(n ? plotW / n : 0);

	const color = (i: number) => `var(--chart-${(i % 8) + 1})`;
	const y = (v: string) => M.top + plotH - position(v, a, plotH);
	// Lines put points on band centers, so lines and columns share an x scale.
	const x = (i: number) => M.left + band * (i + 0.5);

	let gap = $derived(Math.min(4, band * 0.15));

	/** Broken where there's no value. */
	function path(values: Plotted['values']): string {
		return values
			.map((v, i) =>
				v === null ? '' : `${(values[i - 1] ?? null) === null ? 'M' : 'L'}${x(i)},${y(v)}`
			)
			.join('');
	}

	/** A value with none beside it, which no line shows. */
	const alone = (values: Plotted['values'], i: number) =>
		(values[i - 1] ?? null) === null && (values[i + 1] ?? null) === null;

	function moved(e: PointerEvent) {
		const rect = (e.currentTarget as SVGElement).getBoundingClientRect();
		const i = Math.floor((e.clientX - rect.left - M.left) / band);
		hover = band && i >= 0 && i < n ? i : null;
	}
</script>

<figure class="chart">
	<div class="plot" bind:clientWidth={width} bind:clientHeight={height}>
		{#if width && n}
			<svg
				{width}
				{height}
				role="img"
				aria-label={series.map((s) => s.name).join(', ')}
				onpointermove={moved}
				onpointerleave={() => (hover = null)}
			>
				{#each a.ticks as t (t)}
					<line
						class="grid"
						class:zero={t.match(/^-?0(\.0+)?$/)}
						x1={M.left}
						x2={width - M.right}
						y1={y(t)}
						y2={y(t)}
					/>
					<text
						class="tick small"
						x={M.left - 6}
						y={y(t)}
						text-anchor="end"
						dominant-baseline="middle"
					>
						{formatAmount(t)}
					</text>
				{/each}
				{#each labelIndexes(n, Math.max(2, Math.floor(plotW / 80))) as i (i)}
					<text class="tick small" x={x(i)} y={height - 8} text-anchor="middle">{labels[i]}</text>
				{/each}
				{#if hover !== null}
					<rect class="hover" x={M.left + band * hover} y={M.top} width={band} height={plotH} />
				{/if}
				{#each series as s, si (s.name)}
					{#if kind === 'line'}
						<path class:dashed={s.dashed} d={path(s.values)} fill="none" stroke={color(si)} />
						{#each s.values as v, i (i)}
							{#if v !== null && (i === hover || alone(s.values, i))}
								<circle cx={x(i)} cy={y(v)} r="3.5" fill={color(si)} />
							{/if}
						{/each}
					{:else}
						{#each parts[si] as p, i (i)}
							<rect
								x={M.left + band * i + gap}
								y={Math.min(y(p.from), y(p.to))}
								width={Math.max(1, band - 2 * gap)}
								height={Math.abs(y(p.from) - y(p.to))}
								fill={color(si)}
							/>
						{/each}
					{/if}
				{/each}
			</svg>
			{#if hover !== null}
				<div
					class="tip"
					style:left="{x(hover)}px"
					style:transform={x(hover) > width / 2
						? 'translateX(calc(-100% - 12px))'
						: 'translateX(12px)'}
				>
					<strong>{labels[hover]}</strong>
					{#each series as s, si (s.name)}
						{@const v = s.values[hover]}
						{#if v !== null}
							<div class="tip-row">
								<span class="swatch" style:background={color(si)}></span>
								<span class="name">{s.name}</span>
								<Amount value={v} {code} />
							</div>
						{/if}
					{/each}
					{#if kind === 'columns' && series.length > 1}
						<div class="tip-row">
							<span class="swatch"></span>
							<span class="name">Total</span>
							<Amount value={totalAt(series, hover)} {code} />
						</div>
					{/if}
				</div>
			{/if}
		{/if}
	</div>
	{#if series.length > 1}
		<figcaption class="legend">
			{#each series as s, si (s.name)}
				<span><span class="swatch" style:background={color(si)}></span>{s.name}</span>
			{/each}
		</figcaption>
	{/if}
</figure>

<style>
	.chart {
		margin: 0;
	}
	.plot {
		position: relative;
		height: var(--chart-height);
	}
	svg {
		display: block;
		overflow: visible;
	}
	path {
		stroke-width: 2;
		stroke-linejoin: round;
	}
	.dashed {
		stroke-dasharray: 6 4;
	}
	.grid {
		stroke: var(--chart-grid);
	}
	.grid.zero {
		stroke: var(--color-border);
		stroke-width: 1.5;
	}
	.tick {
		fill: var(--color-text-muted);
		font-variant-numeric: var(--numeric);
	}
	.hover {
		fill: var(--color-surface-alt);
		opacity: 0.6;
	}
	.tip {
		position: absolute;
		top: var(--space-2);
		z-index: 1;
		padding: var(--space-2) var(--space-3);
		background: var(--color-surface);
		border: var(--border-width) solid var(--color-border);
		border-radius: var(--radius-sm);
		box-shadow: var(--shadow-1);
		pointer-events: none;
		white-space: nowrap;
	}
	.tip-row {
		display: flex;
		align-items: center;
		gap: var(--space-2);
	}
	.tip-row .name {
		flex: 1;
		color: var(--color-text-muted);
	}
	.legend {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2) var(--space-4);
		margin-top: var(--space-2);
		color: var(--color-text-muted);
	}
	.swatch {
		display: inline-block;
		width: 0.75em;
		height: 0.75em;
		margin-right: var(--space-1);
		border-radius: 2px;
	}
</style>
