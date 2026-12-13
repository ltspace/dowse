<script lang="ts">
	import type { CodeTokenKind } from '../codeHighlight';
	import type { TextSegment } from '../types';

	type RenderSegment = TextSegment & { token?: CodeTokenKind };

	let { segments }: { segments: RenderSegment[] } = $props();
</script>

{#each segments as seg, i (i)}
	{#if seg.highlighted}
		<mark class="hl">{seg.text}</mark>
	{:else if seg.token && seg.token !== 'plain'}
		<span class="tok-{seg.token}">{seg.text}</span>
	{:else}
		{seg.text}
	{/if}
{/each}

<style>
	.tok-comment {
		color: var(--syn-comment);
	}
	.tok-keyword {
		color: var(--syn-keyword);
	}
	.tok-string {
		color: var(--syn-string);
	}
	.tok-number {
		color: var(--syn-number);
	}
	.tok-type {
		color: var(--syn-type);
	}
</style>
