<script lang="ts">
	import '../app.css';
	import { onMount } from 'svelte';
	import { getConfig } from '../lib/api';
	import { initializeLanguage } from '../lib/i18n';
	import { initializeTheme } from '../lib/theme';

	let { children } = $props();
	let languageReady = $state(false);

	onMount(() => {
		let cleanupTheme = initializeTheme();
		getConfig()
			.then((config) => {
				initializeLanguage(config.lang);
				cleanupTheme = initializeTheme(config.theme ?? 'auto');
			})
			.catch((error) => console.error('Could not load startup config', error))
			.finally(() => {
				languageReady = true;
			});

		return () => cleanupTheme();
	});
</script>

{#if languageReady}
	{@render children()}
{/if}
