import type { TransitionConfig } from 'svelte/transition';

/**
 * Exponential ease-out (0.16, 1, 0.3, 1) — confident, calm deceleration
 * with zero cartoon bounce.
 */
export function easeOutExpo(t: number): number {
	return t === 1 ? 1 : 1 - Math.pow(2, -10 * t);
}

/** Smooth cubic ease-out for gentle micro-transitions. */
export function easeOutCubic(t: number): number {
	return 1 - Math.pow(1 - t, 3);
}

/**
 * Analytical slightly-underdamped spring step response (ζ = 0.75, ωn = 8.2)
 * normalized to [0, 1]. C¹ continuous at t = 0 with a real ~2.8% overshoot
 * peaking around t = 0.58 and zero undershoot wobble — like precision hardware
 * settling into a detent.
 */
const SPRING_ZETA = 0.75;
const SPRING_OMEGA = 8.2;
const SPRING_OMEGA_D = SPRING_OMEGA * Math.sqrt(1 - SPRING_ZETA * SPRING_ZETA);
const SPRING_RATIO = SPRING_ZETA / Math.sqrt(1 - SPRING_ZETA * SPRING_ZETA);

function rawSpring(t: number): number {
	return (
		1 -
		Math.exp(-SPRING_ZETA * SPRING_OMEGA * t) *
			(Math.cos(SPRING_OMEGA_D * t) + SPRING_RATIO * Math.sin(SPRING_OMEGA_D * t))
	);
}

const SPRING_END = rawSpring(1);

export function easeSpringSettle(t: number): number {
	if (t <= 0) return 0;
	if (t >= 1) return 1;
	return rawSpring(t) / SPRING_END;
}

function prefersReducedMotion(): boolean {
	if (typeof window === 'undefined' || !window.matchMedia) return false;
	return window.matchMedia('(prefers-reduced-motion: reduce)').matches;
}

/**
 * Modal / dialog entrance & exit: soft scale settle + vertical drift + opacity.
 * Keeps content legible under prefers-reduced-motion by dropping spatial travel.
 */
export function panelPop(
	_node: Element,
	{
		duration = 280,
		y = 10,
		start = 0.964,
		out = false
	}: { duration?: number; y?: number; start?: number; out?: boolean } = {}
): TransitionConfig {
	const reduced = prefersReducedMotion();
	return {
		duration: reduced ? Math.min(duration, 120) : duration,
		easing: out ? easeOutCubic : easeSpringSettle,
		css: (t) => {
			if (reduced) return `opacity: ${Math.min(1, Math.max(0, t))}`;
			const clamped = Math.min(1, Math.max(0, t));
			const scale = start + (1 - start) * t;
			const ty = (1 - t) * y;
			return `opacity: ${clamped.toFixed(3)}; transform: translate3d(0, ${ty.toFixed(2)}px, 0) scale(${scale.toFixed(4)});`;
		}
	};
}

/**
 * Crisp staggered entrance for focal elements (empty-state hero, chips, reports).
 */
export function springRise(
	_node: Element,
	{
		duration = 360,
		delay = 0,
		y = 12,
		start = 0.95
	}: { duration?: number; delay?: number; y?: number; start?: number } = {}
): TransitionConfig {
	const reduced = prefersReducedMotion();
	return {
		delay: reduced ? 0 : delay,
		duration: reduced ? 100 : duration,
		easing: easeSpringSettle,
		css: (t) => {
			const clamped = Math.min(1, Math.max(0, t));
			if (reduced) return `opacity: ${clamped.toFixed(3)}`;
			const scale = start + (1 - start) * t;
			const ty = (1 - t) * y;
			return `opacity: ${clamped.toFixed(3)}; transform: translate3d(0, ${ty.toFixed(2)}px, 0) scale(${scale.toFixed(4)});`;
		}
	};
}

/**
 * Origin-anchored floating menu (dropdown) transition.
 */
export function menuPop(
	_node: Element,
	{ duration = 175, y = -4, start = 0.96 }: { duration?: number; y?: number; start?: number } = {}
): TransitionConfig {
	const reduced = prefersReducedMotion();
	return {
		duration: reduced ? 100 : duration,
		easing: easeOutExpo,
		css: (t) => {
			if (reduced) return `opacity: ${t}`;
			const scale = start + (1 - start) * t;
			const ty = (1 - t) * y;
			return `opacity: ${t}; transform: translate3d(0, ${ty.toFixed(2)}px, 0) scale(${scale.toFixed(4)});`;
		}
	};
}

/**
 * Subtle directional tab-content cross-fade + horizontal micro-glide.
 */
export function tabSwap(
	_node: Element,
	{ duration = 210, x = 10 }: { duration?: number; x?: number } = {}
): TransitionConfig {
	const reduced = prefersReducedMotion();
	return {
		duration: reduced ? 90 : duration,
		easing: easeOutExpo,
		css: (t) => {
			if (reduced) return `opacity: ${t}`;
			const tx = (1 - t) * x;
			return `opacity: ${t}; transform: translate3d(${tx.toFixed(2)}px, 0, 0);`;
		}
	};
}

/**
 * Calm scrim fade (backdrop opacity).
 */
export function scrimFade(
	_node: Element,
	{ duration = 190 }: { duration?: number } = {}
): TransitionConfig {
	return {
		duration: prefersReducedMotion() ? 100 : duration,
		easing: easeOutCubic,
		css: (t) => `opacity: ${t};`
	};
}
