<script lang="ts">
	// 目录同步和 OCR 回填阶段的常驻进度条——跟文本阶段的"建索引"引导层不同，这一条
	// **不遮挡搜索结果**：文本已经 commit 的内容立刻可搜，图片在后台慢慢
	// 识别，用户应该能一边搜一边看着这行数字往下走（症状 3/4 的验收场景）。
	//
	// 视觉红线：全程无 emoji/感叹号/spinner；除这条水蓝发丝进度条本身，
	// 其余都是灰阶；这是全流程唯一一处进度条——因为只有这里总量是真实已知
	// 的（文本阶段总量未知，装作知道进度是廉价感的重灾区，见 EmptyState）。
	import { fly } from 'svelte/transition';
	import { easeOutCubic, easeOutExpo } from '../transitions';
	import AnimatedNumber from './AnimatedNumber.svelte';

	let {
		badge,
		label,
		processed,
		total,
		suffix = '',
		hint = ''
	}: {
		badge: string;
		label: string;
		processed: number;
		/** null 表示总数未知：只显示数量，不画进度条。 */
		total: number | null;
		suffix?: string;
		hint?: string;
	} = $props();

	let percent = $derived(total ? Math.min(100, Math.max(0, (processed / total) * 100)) : 0);
</script>

<div
	class="strip"
	in:fly={{ y: 8, duration: 240, easing: easeOutExpo }}
	out:fly={{ y: 6, duration: 150, easing: easeOutCubic }}
>
	<p class="line mono">
		<span class="step-tag">{badge}</span>
		<span class="label">{label}</span>
		<span class="count">
			<AnimatedNumber value={processed} />{#if total !== null}{' / '}{total.toLocaleString('en-US')}{/if}
			{suffix}
		</span>
		<span class="bg-hint">{hint}</span>
	</p>
	{#if total !== null}
		<div class="track">
			<div class="fill" class:active={percent < 100} style="width: {percent}%"></div>
		</div>
	{/if}
</div>

<style>
	.strip {
		flex-shrink: 0;
		padding: 8px 24px 10px;
		background: var(--footer-bg);
	}

	.line {
		margin: 0 0 6px;
		display: flex;
		align-items: center;
		gap: 8px;
		font-size: 11px;
		color: var(--fg-tertiary);
		white-space: nowrap;
		overflow: hidden;
	}

	.step-tag {
		flex-shrink: 0;
		padding: 1px 6px;
		border-radius: 999px;
		background: var(--accent-soft);
		border: 1px solid var(--accent-border);
		color: var(--accent-strong);
		font-size: 10px;
		font-weight: 500;
	}

	.label {
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
	}

	.count {
		flex-shrink: 0;
	}

	.bg-hint {
		margin-left: auto;
		min-width: 0;
		overflow: hidden;
		text-overflow: ellipsis;
		opacity: 0.85;
	}

	.mono {
		font-variant-numeric: tabular-nums;
	}

	.track {
		height: 2px;
		border-radius: 1px;
		background: var(--divider);
		overflow: hidden;
	}

	.fill {
		position: relative;
		height: 100%;
		border-radius: 1px;
		background: var(--accent-caret);
		transition: width 360ms var(--ease-out);
		overflow: hidden;
	}

	.fill.active::after {
		content: '';
		position: absolute;
		inset: 0;
		background: linear-gradient(
			90deg,
			transparent 0%,
			rgba(255, 255, 255, 0.42) 50%,
			transparent 100%
		);
		transform: translateX(-100%);
		animation: ocr-sheen 2.4s var(--ease-out) infinite;
	}

	@keyframes ocr-sheen {
		0% {
			transform: translateX(-100%);
		}
		60%,
		100% {
			transform: translateX(100%);
		}
	}
</style>
