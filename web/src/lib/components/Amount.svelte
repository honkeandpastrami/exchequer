<script lang="ts">
	import { formatAmount, sign } from '../money';

	let { value, code }: { value: string; code?: string } = $props();
</script>

<span class="amount" class:negative={sign(value) < 0} class:zero={sign(value) === 0}>
	{formatAmount(value)}{#if code}<span class="code small">{code}</span>{/if}
</span>

<style>
	.amount {
		font-variant-numeric: var(--numeric);
		white-space: nowrap;
	}
	.negative {
		color: var(--color-negative);
	}
	.zero {
		color: var(--color-text-muted);
	}
	.code {
		margin-left: var(--space-1);
		color: var(--color-text-muted);
	}
</style>
