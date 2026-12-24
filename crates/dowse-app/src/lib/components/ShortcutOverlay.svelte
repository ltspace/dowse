<script lang="ts">
	// Ctrl+/ 呼出的快捷键速查——不透明卡片，跟主面板同一视觉语言（--panel-bg /
	// --panel-border / --radius-row），kbd 键帽直接复用 ShortcutBar 的样式。
	// 按任意键或点击（包括点在卡片本身上）即散：键盘那半由父组件
	// （+page.svelte 的 handleKeydown，浮层打开期间拦截所有按键）负责，
	// 这里只处理鼠标点击。

	import { panelPop, scrimFade } from '../transitions';
	import { t } from '../i18n';

	type Row = { label: string; keys: string[] };

	let { hotkey, onclose }: { hotkey: string; onclose: () => void } = $props();

	let columns = $derived<[Row[], Row[]]>([
		[
			{ label: t.soShow, keys: [hotkey] },
			{ label: t.soHide, keys: ['Esc'] },
			{ label: t.soMaximize, keys: ['F11'] },
			{ label: t.soNavigate, keys: ['↑', '↓'] },
			{ label: t.soPreviewMatches, keys: ['Alt', '↑', '↓'] },
			{ label: t.soOpen, keys: ['↵'] },
			{ label: t.soOpenAtLine, keys: ['Ctrl', 'Shift', '↵'] }
		],
		[
			{ label: t.soRevealFolder, keys: ['Ctrl', '↵'] },
			{ label: t.soCopyPath, keys: ['Ctrl', 'C'] },
			{ label: t.soFilterType, keys: ['Ctrl', 'P'] },
			{ label: t.soSort, keys: ['Ctrl', 'S'] },
			{ label: t.soPin, keys: ['Ctrl', 'D'] },
			{ label: t.soUiZoom, keys: ['Ctrl', '+', '-', '0'] },
			{ label: t.soCheatSheet, keys: ['Ctrl', '/'] },
			{ label: t.soSettings, keys: ['Ctrl', ','] }
		]
	]);
</script>

<!-- 用 <button> 而不是带 onclick 的裸 div 包住整块——点哪里都散（含卡片本身），
     跟这个代码库其它可点击元素（GhostDropdown/PinButton/ResultRow）统一走
     真实按钮元素的惯例，不用另外补键盘事件处理器：键盘那半由父组件在浮层
     打开期间拦截输入框的所有按键完成（搜索框全程持有焦点，见 +page.svelte
     的 handleKeydown），这个按钮只负责鼠标点击这一半。 -->
<button
	type="button"
	class="scrim"
	onclick={onclose}
	aria-label={t.soScrimLabel}
	in:scrimFade={{ duration: 200 }}
	out:scrimFade={{ duration: 140 }}
>
	<div
		class="card"
		role="dialog"
		aria-modal="true"
		aria-label={t.soDialogLabel}
		in:panelPop={{ duration: 240, y: 10, start: 0.968 }}
		out:panelPop={{ duration: 140, y: 6, start: 0.978, out: true }}
	>
		<p class="card-title">{t.soCardTitle}</p>
		<div class="columns">
			{#each columns as col, i (i)}
				<ul class="col">
					{#each col as row (row.label)}
						<li class="row">
							<span class="label">{row.label}</span>
							<span class="keys">
								{#each row.keys as k (k)}<kbd>{k}</kbd>{/each}
							</span>
						</li>
					{/each}
				</ul>
			{/each}
		</div>
	</div>
</button>

<style>
	.scrim {
		position: absolute;
		inset: 0;
		z-index: 50;
		display: flex;
		align-items: center;
		justify-content: center;
		border: none;
		margin: 0;
		font: inherit;
		cursor: default;
		background: var(--scrim-bg);
		backdrop-filter: blur(10px);
		-webkit-backdrop-filter: blur(10px);
	}

	.card {
		display: flex;
		flex-direction: column;
		gap: 14px;
		max-width: calc(100% - 24px);
		max-height: calc(100% - 24px);
		overflow: auto;
		padding: 20px 26px;
		text-align: left;
		background: var(--surface-elevated);
		backdrop-filter: var(--surface-backdrop);
		-webkit-backdrop-filter: var(--surface-backdrop);
		border: 1px solid var(--panel-border);
		border-radius: 12px;
		box-shadow: var(--panel-shadow);
	}

	.card-title {
		margin: 0;
		font-size: 11px;
		letter-spacing: 0.04em;
		color: var(--fg-tertiary);
	}

	.columns {
		display: flex;
		gap: 36px;
	}

	.col {
		list-style: none;
		margin: 0;
		padding: 0;
		display: flex;
		flex-direction: column;
		gap: 11px;
		min-width: 168px;
	}

	.row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: 20px;
	}

	.label {
		font-size: 12px;
		color: var(--fg-secondary);
	}

	.keys {
		display: inline-flex;
		gap: 4px;
		flex-shrink: 0;
	}

	@media (max-width: 520px) {
		.card {
			padding: 16px 18px;
		}

		.columns {
			gap: 20px;
		}

		.col {
			min-width: 148px;
		}
	}
</style>
