import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import ts from 'typescript';

async function loadTransitions() {
	const source = readFileSync(new URL('../src/lib/transitions.ts', import.meta.url), 'utf8');
	const { outputText } = ts.transpileModule(source, {
		compilerOptions: { module: ts.ModuleKind.ESNext, target: ts.ScriptTarget.ES2022 }
	});
	return import(`data:text/javascript;base64,${Buffer.from(outputText).toString('base64')}`);
}

test('easeSpringSettle is continuous at boundaries with gentle overshoot and no wobble', async () => {
	const { easeSpringSettle } = await loadTransitions();

	assert.equal(easeSpringSettle(0), 0);
	assert.equal(easeSpringSettle(1), 1);
	assert.ok(easeSpringSettle(0.001) >= 0 && easeSpringSettle(0.001) < 0.005, 'must not jump at t=0');

	let peak = -Infinity;
	let peakT = 0;
	let minAfterPeak = Infinity;
	for (let i = 0; i <= 1000; i += 1) {
		const t = i / 1000;
		const v = easeSpringSettle(t);
		if (v > peak) {
			peak = v;
			peakT = t;
		}
	}
	for (let i = Math.ceil(peakT * 1000); i <= 1000; i += 1) {
		const v = easeSpringSettle(i / 1000);
		if (v < minAfterPeak) minAfterPeak = v;
	}

	assert.ok(peak > 1.01 && peak < 1.06, `expected subtle 1-6% overshoot, got ${peak.toFixed(4)}`);
	assert.ok(minAfterPeak >= 0.999, `expected no undershoot wobble after peak, got ${minAfterPeak.toFixed(4)}`);
});

test('panelPop and springRise keep opacity clamped while allowing transform overshoot', async () => {
	const { panelPop, springRise } = await loadTransitions();
	const dummy = {};
	const pop = panelPop(dummy, { duration: 250, y: 10, start: 0.96 });
	const rise = springRise(dummy, { duration: 360, delay: 40, y: 10, start: 0.94 });

	assert.match(pop.css(1.03), /opacity:\s*1(\.000)?;/);
	assert.match(pop.css(-0.02), /opacity:\s*0(\.000)?;/);
	assert.match(rise.css(1.03), /opacity:\s*1(\.000)?;/);
	assert.match(rise.css(-0.02), /opacity:\s*0(\.000)?;/);
});
