/**
 * Dynamic edge-fade mask action for scrollable containers.
 *
 * Uses CSS `mask-image` driven by registered `@property --fade-{top,bottom,left,right}`
 * so the dissolve works on every surface (solid white light theme, translucent
 * dark Smoked Mica with backdrop blur, recessed code wells, etc.) and smoothly
 * interpolates as the user scrolls — fading in once scrolled away from an edge,
 * and disappearing cleanly when the edge item is in view.
 */
export interface ScrollFadeState {
	canScrollTop: boolean;
	canScrollBottom: boolean;
	canScrollLeft: boolean;
	canScrollRight: boolean;
}

export interface ScrollFadeOptions {
	axis?: 'y' | 'x' | 'both';
	topSize?: number;
	bottomSize?: number;
	leftSize?: number;
	rightSize?: number;
	threshold?: number;
	/** Re-run measurement whenever this value changes (e.g. tab switch or list change). */
	key?: unknown;
	onstate?: (state: ScrollFadeState) => void;
}

export function scrollFade(node: HTMLElement, options: ScrollFadeOptions = {}) {
	let opts = options;
	let rafId: number | null = null;
	let lastTop = false;
	let lastBottom = false;
	let lastLeft = false;
	let lastRight = false;
	let observedChild: Element | null = null;
	let activeClass = '';

	function resolveClass(): string {
		const axis = opts.axis ?? 'y';
		if (axis === 'x') return 'scroll-fade-x';
		if (axis === 'both') return 'scroll-fade-both';
		return 'scroll-fade';
	}

	function applyClassAndSizes() {
		const nextClass = resolveClass();
		if (activeClass && activeClass !== nextClass) {
			node.classList.remove(activeClass);
		}
		activeClass = nextClass;
		node.classList.add(activeClass);

		node.style.setProperty('--scroll-fade-top-size', `${opts.topSize ?? 20}px`);
		node.style.setProperty('--scroll-fade-bottom-size', `${opts.bottomSize ?? 34}px`);
		node.style.setProperty('--scroll-fade-left-size', `${opts.leftSize ?? 14}px`);
		node.style.setProperty('--scroll-fade-right-size', `${opts.rightSize ?? 28}px`);
	}

	const resizeObserver =
		typeof ResizeObserver !== 'undefined' ? new ResizeObserver(scheduleMeasure) : null;
	resizeObserver?.observe(node);

	function syncObservedChild() {
		if (!resizeObserver) return;
		const nextChild = node.firstElementChild;
		if (nextChild === observedChild) return;
		if (observedChild) resizeObserver.unobserve(observedChild);
		observedChild = nextChild;
		if (observedChild) resizeObserver.observe(observedChild);
	}

	function measure() {
		rafId = null;
		syncObservedChild();
		const threshold = opts.threshold ?? 2;
		const axis = opts.axis ?? 'y';
		const checkY = axis === 'y' || axis === 'both';
		const checkX = axis === 'x' || axis === 'both';

		const maxScrollY = Math.max(0, node.scrollHeight - node.clientHeight);
		const canScrollTop = checkY && maxScrollY > threshold && node.scrollTop > threshold;
		const canScrollBottom =
			checkY && maxScrollY > threshold && node.scrollTop < maxScrollY - threshold;

		const maxScrollX = Math.max(0, node.scrollWidth - node.clientWidth);
		const canScrollLeft = checkX && maxScrollX > threshold && node.scrollLeft > threshold;
		const canScrollRight =
			checkX && maxScrollX > threshold && node.scrollLeft < maxScrollX - threshold;

		if (canScrollTop !== lastTop) {
			lastTop = canScrollTop;
			node.classList.toggle('is-scroll-top', canScrollTop);
		}
		if (canScrollBottom !== lastBottom) {
			lastBottom = canScrollBottom;
			node.classList.toggle('is-scroll-bottom', canScrollBottom);
		}
		if (canScrollLeft !== lastLeft) {
			lastLeft = canScrollLeft;
			node.classList.toggle('is-scroll-left', canScrollLeft);
		}
		if (canScrollRight !== lastRight) {
			lastRight = canScrollRight;
			node.classList.toggle('is-scroll-right', canScrollRight);
		}

		opts.onstate?.({ canScrollTop, canScrollBottom, canScrollLeft, canScrollRight });
	}

	function scheduleMeasure() {
		if (rafId !== null) return;
		rafId = requestAnimationFrame(measure);
	}

	// Ignore class mutations on the host node itself so toggling fade classes never loops.
	const mutationObserver =
		typeof MutationObserver !== 'undefined'
			? new MutationObserver((records) => {
					for (const rec of records) {
						if (rec.type === 'attributes' && rec.target === node && rec.attributeName === 'class') {
							continue;
						}
						scheduleMeasure();
						return;
					}
				})
			: null;
	mutationObserver?.observe(node, {
		childList: true,
		subtree: true,
		characterData: true,
		attributes: true,
		attributeFilter: ['open', 'class', 'hidden']
	});

	node.addEventListener('scroll', scheduleMeasure, { passive: true });
	node.addEventListener('transitionend', scheduleMeasure, { passive: true });
	node.addEventListener('animationend', scheduleMeasure, { passive: true });

	applyClassAndSizes();
	measure();
	scheduleMeasure();

	return {
		update(next: ScrollFadeOptions = {}) {
			opts = next;
			applyClassAndSizes();
			measure();
			scheduleMeasure();
		},
		destroy() {
			if (rafId !== null) cancelAnimationFrame(rafId);
			node.removeEventListener('scroll', scheduleMeasure);
			node.removeEventListener('transitionend', scheduleMeasure);
			node.removeEventListener('animationend', scheduleMeasure);
			resizeObserver?.disconnect();
			mutationObserver?.disconnect();
			node.classList.remove(
				'scroll-fade',
				'scroll-fade-x',
				'scroll-fade-both',
				'is-scroll-top',
				'is-scroll-bottom',
				'is-scroll-left',
				'is-scroll-right'
			);
		}
	};
}
