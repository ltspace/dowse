(() => {
  const isZh = (document.documentElement.lang || "").toLowerCase().startsWith("zh");
  const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const root = document.documentElement;
  const isDarkTheme = () => root.getAttribute("data-theme") === "smoked-mica";

  /* ==========================================================================
   * 0. THEME TOGGLE — Framed Sheet (light default) / Smoked Mica (dark)
   * ========================================================================== */
  const THEME_KEY = "dowse-site-theme";
  const themeBtn = document.querySelector("[data-theme-toggle]");
  const themeMeta = document.querySelector('meta[name="theme-color"]');
  const shaderControllers = [];

  const updateThemeButton = () => {
    const isDark = isDarkTheme();
    if (themeMeta) {
      themeMeta.setAttribute("content", isDark ? "#07080a" : "#f4f6f9");
    }
    if (!themeBtn) return;
    const label = isZh
      ? (isDark ? "切换为浅色主题" : "切换为深色主题")
      : (isDark ? "Switch to light theme" : "Switch to dark theme");
    themeBtn.setAttribute("aria-label", label);
    themeBtn.setAttribute("title", label);
    themeBtn.setAttribute("aria-pressed", String(isDark));
  };
  const applyTheme = (theme, persist = false) => {
    const next = theme === "smoked-mica" ? "smoked-mica" : "framed-sheet";
    root.setAttribute("data-theme", next);
    if (persist) {
      try {
        localStorage.setItem(THEME_KEY, next);
      } catch (_) {}
    }
    updateThemeButton();
    for (const ctrl of shaderControllers) ctrl.syncTheme(next === "smoked-mica");
  };
  const readStoredTheme = () => {
    try {
      const saved = localStorage.getItem(THEME_KEY);
      return saved === "smoked-mica" || saved === "framed-sheet" ? saved : "framed-sheet";
    } catch (_) {
      return isDarkTheme() ? "smoked-mica" : "framed-sheet";
    }
  };
  updateThemeButton();
  if (themeBtn) {
    themeBtn.addEventListener("click", () => {
      applyTheme(isDarkTheme() ? "framed-sheet" : "smoked-mica", true);
    });
  }
  window.addEventListener("storage", (ev) => {
    if (ev.key !== THEME_KEY && ev.key !== null) return;
    applyTheme(readStoredTheme(), false);
  });
  window.addEventListener("pageshow", (ev) => {
    if (ev.persisted) applyTheme(readStoredTheme(), false);
  });

  /* ==========================================================================
   * 1. REAL-TIME 60FPS WEBGL GLSL OBSIDIAN PRISM & ICE-BLUE BEAM SHADER
   *    (Lazily initialized & rendered only in dark "smoked-mica" mode.)
   *    Raycast / Unicorn.Studio architecture:
   *    - Diagonal (-36 deg) machined obsidian louvers with sharp Fresnel bevels
   *    - 4-octave Domain-Warped FBM volumetric light sheets & razor streaks
   *    - Chromatic edge dispersion in Dowse glacial cerulean (#78c8e8 -> #e6f7ff)
   *    - Critically damped cursor light-well refraction (u_mouse)
   *    - Interleaved Gradient Noise dithering + zero-GPU pause when offscreen
   * ========================================================================== */
  const VERT_SRC = `
    attribute vec2 a_pos;
    void main() {
      gl_Position = vec4(a_pos, 0.0, 1.0);
    }
  `;

  const FRAG_SRC = `
    precision highp float;
    uniform vec2 u_res;
    uniform float u_time;
    uniform vec2 u_mouse;
    uniform float u_mouse_power;
    uniform float u_mode;

    float hash21(vec2 p) {
      p = fract(p * vec2(123.34, 456.21));
      p += dot(p, p + 45.32);
      return fract(p.x * p.y);
    }

    float vnoise(vec2 p) {
      vec2 i = floor(p);
      vec2 f = fract(p);
      vec2 u = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
      float a = hash21(i);
      float b = hash21(i + vec2(1.0, 0.0));
      float c = hash21(i + vec2(0.0, 1.0));
      float d = hash21(i + vec2(1.0, 1.0));
      return mix(mix(a, b, u.x), mix(c, d, u.x), u.y);
    }

    float fbm(vec2 p) {
      float v = 0.0;
      float amp = 0.5;
      mat2 rotStep = mat2(0.80, -0.60, 0.60, 0.80);
      for (int i = 0; i < 4; i++) {
        v += amp * vnoise(p);
        p = rotStep * p * 2.03 + vec2(17.1, 31.7);
        amp *= 0.5;
      }
      return v;
    }

    vec3 evalPrismField(vec2 p, vec2 mp, float t, float chromaShift) {
      // -36 degree Raycast architectural diagonal
      const float ca = 0.809017;
      const float sa = -0.587785;
      mat2 rot = mat2(ca, -sa, sa, ca);

      vec2 dVec = p - mp;
      float mDist = length(dVec);
      float mField = exp(-mDist * 3.1) * u_mouse_power;

      // Subtle optical bend under cursor + chromatic dispersion offset
      vec2 warpedP = p + dVec * (mField * -0.055) + vec2(chromaShift, -chromaShift * 0.6);
      vec2 rp = rot * warpedP;

      // Domain-warped FBM fluid light drift along diagonal
      float flow = t * 0.38;
      float q = fbm(vec2(rp.x * 1.45 - flow, rp.y * 2.6 + t * 0.11));
      float r = fbm(vec2(rp.x * 2.6 - flow * 1.55 + q * 1.55, rp.y * 4.0 - q * 0.95));

      // Machined dark obsidian glass louvers / ribs (deep dark channels + razor Fresnel edges)
      float ribPhase = rp.y * 26.0 + q * 0.62;
      float ribWave = sin(ribPhase);
      float ribChannel = pow(0.26 + 0.74 * smoothstep(-0.65, 0.9, ribWave), 1.45);
      float fresnelBevel = pow(max(0.0, cos(ribPhase - 0.42)), 15.0);
      float microBevel = pow(max(0.0, cos(rp.y * 56.0 + r * 1.4 - t * 0.32)), 18.0);

      // Three layered diagonal volumetric beams with visible traveling glints
      float envMain = exp(-pow((rp.y - 0.03 + (q - 0.5) * 0.18) * 2.95, 2.0));
      float envWide = exp(-pow((rp.y + 0.06 + (r - 0.5) * 0.25) * 1.65, 2.0));
      float travelWave = 0.46 + 0.54 * sin(rp.x * 2.3 - t * 1.25 + r * 3.4);
      float travelPulse = pow(max(0.0, sin(rp.x * 3.8 - t * 1.85 + rp.y * 2.6 + q * 2.8)), 3.0);

      // Unicorn-style fine refracted light filaments
      float filaments = pow(max(0.0, 0.5 + 0.5 * sin(rp.y * 36.0 + r * 2.8 - t * 0.68)), 9.0) * envMain;

      float energy = envWide * (0.22 + 0.30 * r) * ribChannel;
      energy += envMain * travelWave * (0.44 * ribChannel + 0.68 * fresnelBevel);
      energy += envMain * travelPulse * (0.34 + 0.64 * fresnelBevel);
      energy += filaments * 0.42 + microBevel * envMain * 0.34;
      energy += mField * (0.28 + 0.72 * fresnelBevel + 0.28 * microBevel);

      // Velvety obsidian text-legibility pocket right behind central copy & secondary buttons
      vec2 copyPocket = vec2(p.x * 1.35, (p.y - 0.02) * 2.1);
      float pocketCalm = 1.0 - 0.52 * exp(-dot(copyPocket, copyPocket) * 3.2);
      energy *= pocketCalm;

      if (u_mode > 0.5) {
        energy *= 0.68;
      }

      // Dowse obsidian -> deep oceanic cobalt -> glacial cerulean (#78c8e8) -> specular ice core
      vec3 cDeep = vec3(0.035, 0.155, 0.275);
      vec3 cMid  = vec3(0.220, 0.610, 0.840);
      vec3 cIce  = vec3(0.471, 0.784, 0.910);
      vec3 cSpec = vec3(0.900, 0.972, 1.000);

      vec3 light = cDeep * smoothstep(0.02, 0.45, energy);
      light = mix(light, cMid, smoothstep(0.18, 0.78, energy));
      light += cIce * pow(max(0.0, energy), 1.65) * 0.68;
      light += cSpec * pow(max(0.0, energy * (0.55 + 0.75 * fresnelBevel)), 3.1) * 0.52;

      // Brushed dark obsidian metallic glint even in low-beam zones
      float darkMetal = fresnelBevel * exp(-pow(rp.y * 1.3, 2.0)) * 0.055;
      light += vec3(0.42, 0.52, 0.66) * darkMetal;

      return light;
    }

    void main() {
      vec2 uv = gl_FragCoord.xy / u_res;
      float minDim = min(u_res.x, u_res.y);
      vec2 p = (gl_FragCoord.xy - 0.5 * u_res) / minDim;
      p.y -= (u_mode > 0.5) ? 0.05 : 0.14;

      vec2 mp = (u_mouse * u_res - 0.5 * u_res) / minDim;
      mp.y -= (u_mode > 0.5) ? 0.05 : 0.14;

      // Subtle RGB prism dispersion across rib edges
      float disp = 0.0038;
      vec3 colR = evalPrismField(p, mp, u_time,  disp);
      vec3 colG = evalPrismField(p, mp, u_time,  0.0);
      vec3 colB = evalPrismField(p, mp, u_time, -disp);
      vec3 beam = vec3(colR.r, colG.g, colB.b);

      // Seamless edge melt into exact #07080a (7, 8, 10)
      float vigX = smoothstep(0.0, 0.22, uv.x) * smoothstep(1.0, 0.78, uv.x);
      float vigY = smoothstep(0.0, 0.28, uv.y) * smoothstep(1.0, 0.86, uv.y);
      float radial = smoothstep(1.05, 0.18, length(vec2((uv.x - 0.5) * 1.25, (uv.y - 0.58) * 1.15)));
      float mask = vigX * vigY * radial;

      vec3 base = vec3(7.0 / 255.0, 8.0 / 255.0, 10.0 / 255.0);
      vec3 col = base + beam * mask;

      // Interleaved Gradient Noise dithering to eliminate 8-bit dark banding
      float ign = fract(52.9829189 * fract(dot(gl_FragCoord.xy, vec2(0.06711056, 0.00583715))));
      col += (ign - 0.5) * (2.2 / 255.0);

      gl_FragColor = vec4(clamp(col, 0.0, 1.0), 1.0);
    }
  `;

  const mountPrismShader = (canvas, mode = 0) => {
    if (!canvas) return null;
    let initialized = false;
    let failed = false;
    let gl = null;
    let uRes = null;
    let uTime = null;
    let uMouse = null;
    let uMousePower = null;
    let uMode = null;
    let width = 0;
    let height = 0;
    let targetX = 0.52;
    let targetY = 0.62;
    let curX = 0.52;
    let curY = 0.62;
    let targetPower = 0.0;
    let curPower = 0.0;
    let inView = true;
    let rafId = 0;
    const t0 = performance.now();
    const host = canvas.parentElement || document.body;

    const resize = () => {
      if (!gl) return;
      const rect = canvas.getBoundingClientRect();
      const dpr = Math.min(window.devicePixelRatio || 1, 1.75);
      const nextW = Math.max(1, Math.round(rect.width * dpr));
      const nextH = Math.max(1, Math.round(rect.height * dpr));
      if (nextW !== width || nextH !== height) {
        width = nextW;
        height = nextH;
        canvas.width = width;
        canvas.height = height;
        gl.viewport(0, 0, width, height);
      }
    };

    const drawFrame = (now) => {
      rafId = 0;
      if (!gl || !isDarkTheme()) return;
      resize();
      if (width < 1 || height < 1) return;
      curX += (targetX - curX) * 0.075;
      curY += (targetY - curY) * 0.075;
      curPower += (targetPower - curPower) * 0.06;

      const timeScale = reducedMotion ? 0.65 : 1.0;
      const elapsed = (now - t0) * 0.001 * timeScale + 1.8;
      gl.uniform2f(uRes, width, height);
      gl.uniform1f(uTime, elapsed);
      gl.uniform2f(uMouse, curX, curY);
      gl.uniform1f(uMousePower, curPower);
      gl.uniform1f(uMode, mode);
      gl.drawArrays(gl.TRIANGLES, 0, 3);

      if (!canvas.classList.contains("is-ready")) {
        canvas.classList.add("is-ready");
        if (host.classList.contains("home-hero")) host.classList.add("has-webgl");
      }

      if (inView && !document.hidden && isDarkTheme()) {
        rafId = requestAnimationFrame(drawFrame);
      }
    };

    const startLoop = () => {
      if (!initialized || failed || !isDarkTheme()) return;
      if (!rafId && inView && !document.hidden) {
        rafId = requestAnimationFrame(drawFrame);
      }
    };

    const stopLoop = () => {
      if (rafId) {
        cancelAnimationFrame(rafId);
        rafId = 0;
      }
    };

    const init = () => {
      if (initialized || failed) return;
      gl =
        canvas.getContext("webgl", { alpha: false, antialias: false, depth: false, stencil: false, powerPreference: "high-performance" }) ||
        canvas.getContext("experimental-webgl", { alpha: false, antialias: false });
      if (!gl) {
        failed = true;
        return;
      }

      const compile = (type, src) => {
        const sh = gl.createShader(type);
        if (!sh) return null;
        gl.shaderSource(sh, src);
        gl.compileShader(sh);
        if (!gl.getShaderParameter(sh, gl.COMPILE_STATUS)) {
          gl.deleteShader(sh);
          return null;
        }
        return sh;
      };

      const vs = compile(gl.VERTEX_SHADER, VERT_SRC);
      const fs = compile(gl.FRAGMENT_SHADER, FRAG_SRC);
      if (!vs || !fs) {
        failed = true;
        gl = null;
        return;
      }

      const prog = gl.createProgram();
      if (!prog) {
        failed = true;
        gl = null;
        return;
      }
      gl.attachShader(prog, vs);
      gl.attachShader(prog, fs);
      gl.linkProgram(prog);
      if (!gl.getProgramParameter(prog, gl.LINK_STATUS)) {
        failed = true;
        gl = null;
        return;
      }
      gl.useProgram(prog);

      const buf = gl.createBuffer();
      gl.bindBuffer(gl.ARRAY_BUFFER, buf);
      gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
      const locPos = gl.getAttribLocation(prog, "a_pos");
      gl.enableVertexAttribArray(locPos);
      gl.vertexAttribPointer(locPos, 2, gl.FLOAT, false, 0, 0);

      uRes = gl.getUniformLocation(prog, "u_res");
      uTime = gl.getUniformLocation(prog, "u_time");
      uMouse = gl.getUniformLocation(prog, "u_mouse");
      uMousePower = gl.getUniformLocation(prog, "u_mouse_power");
      uMode = gl.getUniformLocation(prog, "u_mode");

      host.addEventListener(
        "pointermove",
        (ev) => {
          if (!isDarkTheme()) return;
          const rect = canvas.getBoundingClientRect();
          if (rect.width < 1 || rect.height < 1) return;
          targetX = (ev.clientX - rect.left) / rect.width;
          targetY = 1.0 - (ev.clientY - rect.top) / rect.height;
          targetPower = 1.0;
        },
        { passive: true }
      );
      host.addEventListener("pointerleave", () => { targetPower = 0.0; }, { passive: true });

      if ("IntersectionObserver" in window) {
        const io = new IntersectionObserver(
          (entries) => {
            inView = entries.some((e) => e.isIntersecting);
            if (inView) startLoop();
            else stopLoop();
          },
          { threshold: 0.01 }
        );
        io.observe(canvas);
      }

      document.addEventListener("visibilitychange", () => {
        if (!document.hidden) startLoop();
        else stopLoop();
      });
      window.addEventListener("resize", () => {
        if (!isDarkTheme()) return;
        resize();
        if (reducedMotion) startLoop();
      }, { passive: true });

      initialized = true;
    };

    const syncTheme = (isDark) => {
      if (isDark) {
        init();
        startLoop();
      } else {
        stopLoop();
      }
    };

    syncTheme(isDarkTheme());
    return { syncTheme };
  };

  const heroCtrl = mountPrismShader(document.querySelector("[data-webgl-hero]"), 0);
  if (heroCtrl) shaderControllers.push(heroCtrl);
  const closingCtrl = mountPrismShader(document.querySelector("[data-webgl-closing]"), 1);
  if (closingCtrl) shaderControllers.push(closingCtrl);

  /* ==========================================================================
   * 2. CURSOR-TRACKING 1PX SPECULAR BORDER SPOTLIGHT & FLOATING NAV PILL
   * ========================================================================== */
  const spotlightEls = Array.from(
    document.querySelectorAll(
      ".cmd-shell, .studio-stage, .keyboard-deck, .unboxed-col, .mcp-terminal, .table-wrap, .step-item, .faq details"
    )
  );
  for (const el of spotlightEls) el.setAttribute("data-spotlight", "");

  if (spotlightEls.length > 0 && matchMedia("(hover: hover) and (pointer: fine)").matches) {
    let spotRaf = 0;
    let lastX = 0;
    let lastY = 0;
    window.addEventListener(
      "pointermove",
      (ev) => {
        if (!isDarkTheme()) return;
        lastX = ev.clientX;
        lastY = ev.clientY;
        if (spotRaf) return;
        spotRaf = requestAnimationFrame(() => {
          spotRaf = 0;
          for (const el of spotlightEls) {
            const r = el.getBoundingClientRect();
            if (r.bottom < -120 || r.top > window.innerHeight + 120) continue;
            const near =
              lastX >= r.left - 140 &&
              lastX <= r.right + 140 &&
              lastY >= r.top - 140 &&
              lastY <= r.bottom + 140;
            if (near) {
              el.style.setProperty("--mx", `${(lastX - r.left).toFixed(1)}px`);
              el.style.setProperty("--my", `${(lastY - r.top).toFixed(1)}px`);
              el.style.setProperty("--spot-alpha", "1");
            } else {
              el.style.setProperty("--spot-alpha", "0");
            }
          }
        });
      },
      { passive: true }
    );
  }

  // Fluid Island Navigation Hover Glider
  const navLinksWrap = document.querySelector(".nav-links");
  if (navLinksWrap && matchMedia("(hover: hover) and (pointer: fine)").matches) {
    const hoverPill = document.createElement("span");
    hoverPill.className = "nav-hover-pill";
    hoverPill.setAttribute("aria-hidden", "true");
    navLinksWrap.prepend(hoverPill);

    const links = Array.from(navLinksWrap.querySelectorAll("a:not(.nav-cta)"));
    for (const link of links) {
      link.addEventListener("pointerenter", () => {
        hoverPill.style.width = `${link.offsetWidth}px`;
        hoverPill.style.transform = `translate3d(${link.offsetLeft}px, ${link.offsetTop}px, 0)`;
        hoverPill.style.opacity = "1";
      });
    }
    navLinksWrap.addEventListener("pointerleave", () => {
      hoverPill.style.opacity = "0";
    });
  }

  /* ==========================================================================
   * 3. SCROLL-DRIVEN 3D PERSPECTIVE SETTLE & SECTION ENTRANCE CHOREOGRAPHY
   * ========================================================================== */
  const cmdShell = document.querySelector(".cmd-shell");
  if (cmdShell && !reducedMotion) {
    let tiltRaf = 0;
    const updateTilt = () => {
      tiltRaf = 0;
      if (window.innerWidth <= 640) {
        cmdShell.style.removeProperty("--cmd-rx");
        cmdShell.style.removeProperty("--cmd-ty");
        cmdShell.style.removeProperty("--cmd-sc");
        return;
      }
      const p = Math.min(1, Math.max(0, window.scrollY / 340));
      const ease = 1 - Math.pow(1 - p, 2);
      const rx = (5.5 * (1 - ease)).toFixed(2);
      const ty = (8 * (1 - ease)).toFixed(1);
      const sc = (0.986 + 0.014 * ease).toFixed(4);
      cmdShell.style.setProperty("--cmd-rx", `${rx}deg`);
      cmdShell.style.setProperty("--cmd-ty", `${ty}px`);
      cmdShell.style.setProperty("--cmd-sc", sc);
    };
    updateTilt();
    window.addEventListener(
      "scroll",
      () => {
        if (!tiltRaf) tiltRaf = requestAnimationFrame(updateTilt);
      },
      { passive: true }
    );
    window.addEventListener("resize", updateTilt, { passive: true });
  }

  const motionTargets = Array.from(
    document.querySelectorAll(
      ".section-head, .stage-tabs, .studio-stage, .split-chapter, .keyboard-deck, .unboxed-col, .mcp-manifest, .mcp-terminal, .table-wrap, .compare-footnote, .step-item, .faq, .closing-cta h2, .closing-cta .cta"
    )
  );
  if (!reducedMotion && motionTargets.length > 0 && "IntersectionObserver" in window) {
    document.documentElement.classList.add("js-motion");
    const motionObs = new IntersectionObserver(
      (entries) => {
        let idx = 0;
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          entry.target.style.transitionDelay = `${Math.min(idx, 4) * 55}ms`;
          entry.target.classList.remove("is-pending");
          entry.target.classList.add("is-settled");
          motionObs.unobserve(entry.target);
          idx += 1;
        }
      },
      { threshold: 0.04, rootMargin: "20px 0px -30px 0px" }
    );
    for (const el of motionTargets) {
      el.classList.add("motion-item");
      const r = el.getBoundingClientRect();
      if (r.top < window.innerHeight * 0.92) {
        el.classList.add("is-settled");
      } else {
        el.classList.add("is-pending");
        motionObs.observe(el);
      }
    }
  }

  /* ==========================================================================
   * 4. SPRING-PHYSICS SEGMENTED SLIDING TABS (#stage & #mcp)
   * ========================================================================== */
  const setupSlidingTabs = (containerSel, tabAttr, panelAttr, onSelect) => {
    const container = document.querySelector(containerSel);
    const tabs = Array.from(document.querySelectorAll(`[${tabAttr}]`));
    const panels = Array.from(document.querySelectorAll(`[${panelAttr}]`));
    if (!container || tabs.length === 0) return;

    const glider = document.createElement("span");
    glider.className = "tab-glider";
    glider.setAttribute("aria-hidden", "true");
    container.prepend(glider);

    const moveGlider = (activeTab) => {
      if (!activeTab || window.innerWidth <= 640) {
        container.classList.remove("has-glider");
        return;
      }
      container.classList.add("has-glider");
      glider.style.width = `${activeTab.offsetWidth}px`;
      glider.style.height = `${activeTab.offsetHeight}px`;
      glider.style.transform = `translate3d(${activeTab.offsetLeft}px, ${activeTab.offsetTop - 5}px, 0)`;
    };

    for (const tab of tabs) {
      tab.addEventListener("click", () => {
        const key = tab.getAttribute(tabAttr);
        for (const t of tabs) {
          const active = t === tab;
          t.classList.toggle("is-active", active);
          t.setAttribute("aria-selected", String(active));
        }
        moveGlider(tab);
        for (const panel of panels) {
          const show = panel.getAttribute(panelAttr) === key;
          panel.hidden = !show;
          if (show && onSelect) onSelect(panel, key);
        }
      });
    }

    const initActive = tabs.find((t) => t.classList.contains("is-active")) || tabs[0];
    requestAnimationFrame(() => moveGlider(initActive));
    if (document.fonts && document.fonts.ready) {
      document.fonts.ready.then(() => moveGlider(tabs.find((t) => t.classList.contains("is-active")) || tabs[0]));
    }
    window.addEventListener(
      "resize",
      () => moveGlider(tabs.find((t) => t.classList.contains("is-active")) || tabs[0]),
      { passive: true }
    );
  };

  setupSlidingTabs(".stage-tabs", "data-stage-tab", "data-stage-panel");

  let activeMcpTarget = "mcp-claude";
  setupSlidingTabs(".mcp-tabs", "data-mcp-tab", "data-mcp-pane", (panel) => {
    const code = panel.querySelector("code");
    if (code && code.id) activeMcpTarget = code.id;
  });

  const copyBtn = document.querySelector("[data-copy-active]");
  if (copyBtn) {
    copyBtn.addEventListener("click", async () => {
      const codeEl = document.getElementById(activeMcpTarget);
      if (!codeEl) return;
      try {
        await navigator.clipboard.writeText(codeEl.textContent || "");
        const prev = copyBtn.textContent;
        copyBtn.textContent = isZh ? "已复制 ✓" : "Copied ✓";
        setTimeout(() => { copyBtn.textContent = prev; }, 1600);
      } catch (_) {}
    });
  }

  for (const btn of document.querySelectorAll("[data-copy]")) {
    btn.addEventListener("click", async () => {
      const codeEl = btn.dataset.copy ? document.getElementById(btn.dataset.copy) : null;
      if (!codeEl) return;
      try {
        await navigator.clipboard.writeText(codeEl.textContent || "");
        const prev = btn.textContent;
        btn.textContent = isZh ? "已复制 ✓" : "Copied ✓";
        setTimeout(() => { btn.textContent = prev; }, 1600);
      } catch (_) {}
    });
  }

  /* ==========================================================================
   * 5. INTERACTIVE OCR OPTICAL SCAN BEAM & 3D PHYSICAL KEYBOARD DECK
   * ========================================================================== */
  const ocrWrap = document.querySelector("[data-ocr-stage]");
  const ocrToggle = document.querySelector("[data-ocr-toggle]");
  const ocrReadout = document.querySelector("[data-ocr-readout]");
  if (ocrWrap && ocrToggle && ocrReadout) {
    let highlighted = true;
    const syncOcr = (triggerBeam) => {
      ocrToggle.setAttribute("aria-pressed", String(highlighted));
      ocrToggle.textContent = highlighted
        ? (isZh ? "重播扫描高亮" : "Replay text scan")
        : (isZh ? "显示识别高亮" : "Show text highlights");
      ocrReadout.textContent = highlighted
        ? (isZh
            ? "本机已识别图中 4 行文字，可在侧栏点选复制"
            : "4 lines recognized locally · copy straight from the drawer")
        : (isZh
            ? "支持 1%–800% 无级放大拖拽，密排小字也能逐行核对"
            : "Zoom from 1% to 800% to verify tiny text on dense screenshots");
      if (triggerBeam) {
        ocrWrap.classList.remove("is-scanning");
        void ocrWrap.offsetWidth;
        ocrWrap.classList.add("is-scanning");
      }
    };
    ocrToggle.addEventListener("click", () => {
      highlighted = !highlighted || ocrWrap.classList.contains("is-scanning") ? true : false;
      syncOcr(true);
    });
    if (!reducedMotion && "IntersectionObserver" in window) {
      const ocrObs = new IntersectionObserver(
        (entries) => {
          if (entries.some((e) => e.isIntersecting)) {
            syncOcr(true);
            ocrObs.disconnect();
          }
        },
        { threshold: 0.25 }
      );
      ocrObs.observe(ocrWrap);
    }
  }

  // 3D Machined Keycap Deck + Live Physical Keyboard Feedback
  const keycaps = Array.from(document.querySelectorAll("[data-hotkey]"));
  const keyTitle = document.querySelector(".key-readout-title");
  const keyDesc = document.querySelector(".key-readout-desc");
  if (keycaps.length > 0 && keyTitle && keyDesc) {
    let deckVisible = false;
    const deckEl = document.querySelector(".keyboard-deck");
    if (deckEl && "IntersectionObserver" in window) {
      const deckIo = new IntersectionObserver(
        (entries) => { deckVisible = entries.some((e) => e.isIntersecting); },
        { threshold: 0.2 }
      );
      deckIo.observe(deckEl);
    }

    const activateKey = (cap) => {
      for (const k of keycaps) k.classList.toggle("is-active", k === cap);
      keyTitle.textContent = cap.dataset.keyTitle || cap.textContent;
      keyDesc.textContent = cap.dataset.keyDesc || "";
    };
    for (const cap of keycaps) {
      cap.addEventListener("click", () => activateKey(cap));
      cap.addEventListener("focus", () => activateKey(cap));
    }

    document.addEventListener("keydown", (ev) => {
      if (!deckVisible) return;
      const tag = (ev.target && ev.target.tagName) || "";
      if (/INPUT|TEXTAREA|SELECT/.test(tag)) return;
      let match = null;
      if (ev.altKey && ev.key === "`") match = "Alt+`";
      else if (ev.key === "F11") match = "F11";
      else if (ev.ctrlKey && ev.key === ",") match = "Ctrl+,";
      if (match) {
        const cap = keycaps.find((k) => k.dataset.hotkey === match);
        if (cap) activateKey(cap);
      }
    });
  }

  /* ==========================================================================
   * 6. SMOOTH FAQ ACCORDION DISCLOSURE & RESPONSIVE WIDE TABLES
   * ========================================================================== */
  if (!reducedMotion) {
    for (const det of document.querySelectorAll(".faq details")) {
      const sum = det.querySelector("summary");
      const body = det.querySelector("p");
      if (!sum || !body || !det.animate) continue;
      sum.addEventListener("click", (ev) => {
        ev.preventDefault();
        const startH = det.offsetHeight;
        if (det.open) {
          const endH = sum.offsetHeight;
          const anim = det.animate(
            [{ height: `${startH}px` }, { height: `${endH}px` }],
            { duration: 210, easing: "cubic-bezier(0.22, 1, 0.36, 1)" }
          );
          anim.onfinish = () => { det.open = false; };
        } else {
          det.open = true;
          const endH = det.offsetHeight;
          det.animate(
            [{ height: `${startH}px` }, { height: `${endH}px` }],
            { duration: 250, easing: "cubic-bezier(0.22, 1, 0.36, 1)" }
          );
        }
      });
    }
  }

  for (const tbl of document.querySelectorAll("table")) {
    const headers = Array.from(tbl.querySelectorAll("thead th")).map((th) => (th.textContent || "").trim());
    if (headers.length >= 4) {
      tbl.classList.add("is-wide-table");
      for (const row of tbl.querySelectorAll("tbody tr")) {
        const cells = Array.from(row.children);
        cells.forEach((cell, i) => {
          if (i > 0 && headers[i]) cell.setAttribute("data-col", headers[i]);
        });
      }
    }
  }

  /* ==========================================================================
   * 7. FLOATING HERO DOWSE COMMAND WINDOW ([data-ui="dowse-demo"])
   * ========================================================================== */
  const demo = document.querySelector('[data-ui="dowse-demo"]');
  if (!demo) return;

  const corpus = isZh
    ? [
        {
          name: "微信截图_报销驳回说明.png",
          ext: "PNG",
          path: "D:\\WeChat\\Screenshots\\微信截图_报销驳回说明.png",
          kind: "ocr",
          ocrBadge: "图中文字自动识别",
          ocrVisual: "企业微信财务审批驳回：发票抬头需填写公司全称，错误码 ERR_TAX_403，请在周五 18:00 前补传电子发票 PDF",
          snippet: "财务审核驳回 · 发票抬头需填写全称 · 错误码 ERR_TAX_403 · 请在周五 18:00 前补传电子发票 PDF",
          preview: "企业微信 · 报销审批通知\n财务审核驳回 · 发票抬头需填写全称\n错误码 ERR_TAX_403 · 请在周五 18:00 前补传电子发票 PDF\n报销单号：BX-2026-0418 · 金额：¥1,480.00",
          meta: ["PNG · 312 KB", "本机离线识别", "命中：截图文字"]
        },
        {
          name: "2026差旅与报销规范.pdf",
          ext: "PDF",
          path: "D:\\Work\\财务制度\\2026差旅与报销规范.pdf",
          kind: "doc",
          snippet: "第 4.2 条 报销凭证与电子发票要求：提交报销须上传增值税电子发票 PDF，错误码 ERR_TAX_403 对应税号缺失。",
          preview: "第 4.2 条 报销凭证与电子发票要求\n\n1. 提交差旅或办公报销单时，必须上传完整的增值税电子发票 PDF 原件。\n2. 发票抬头须与公司工商注册全称一致；若系统提示 ERR_TAX_403，请核对纳税人识别号后重开。",
          meta: ["PDF · 1.4 MB", "第 4 页", "2026-11-18"]
        },
        {
          name: "网关504报错截图.png",
          ext: "PNG",
          path: "D:\\Logs\\排障\\网关504报错截图.png",
          kind: "ocr",
          ocrBadge: "图中文字自动识别",
          ocrVisual: "504 Gateway Timeout /api/v1/invoice/verify upstream timed out after 30000ms",
          snippet: "504 Gateway Timeout on /api/v1/invoice/verify · 报销发票校验接口超时",
          preview: "GET /api/v1/invoice/verify 504 Gateway Timeout\nupstream timed out (10060) after 30000ms\nrequest_id=req_89a4f · retry_after=5s",
          meta: ["PNG · 480 KB", "本机离线识别", "命中：截图文字"]
        },
        {
          name: "2024合同补充协议_GBK.txt",
          ext: "TXT",
          path: "D:\\Docs\\归档_GBK\\2024合同补充协议_GBK.txt",
          kind: "doc",
          snippet: "关于年度差旅服务结算与增值税电子发票开具周期的补充条款：收到发票后 15 个工作日内结算。",
          preview: "【自动识别旧版 GBK 编码】\n\n第 2 条 费用结算周期\n甲方应在收到乙方合规增值税电子发票及报销明细清单后 15 个工作日内完成对公付款。",
          meta: ["TXT (GBK) · 28 KB", "GBK 自动识别", "2024-09-02"]
        },
        {
          name: "search.rs",
          ext: "RS",
          path: "C:\\Code\\dowse\\crates\\dowse-core\\src\\search.rs",
          kind: "code",
          snippet: "pub fn search_index(query: &str, mode: SearchMode) -> Result<SearchResponse> // text:/content: body-only filter",
          preview: "pub fn parse_query_modifiers(raw: &str) -> ParsedQuery {\n    // comma & whitespace both split AND terms unless quoted\n    // text:/content: limits matching to body + ocr_text\n}",
          meta: ["Rust · 19 KB", "78 种代码格式", "本地索引"]
        }
      ]
    : [
        {
          name: "slack-expense-rejection.png",
          ext: "PNG",
          path: "D:\\Screenshots\\slack-expense-rejection.png",
          kind: "ocr",
          ocrBadge: "Text recognized from image",
          ocrVisual: "Finance thread: expense rejected with ERR_TAX_403. Re-upload e-invoice PDF with full legal entity title before Friday 18:00.",
          snippet: "Finance bot: rejected · error ERR_TAX_403 · re-upload PDF invoice with full company name",
          preview: "Finance Ops · Slack screenshot\nStatus: Rejected · Reason: Tax ID mismatch\nCode: ERR_TAX_403 · Claim: BX-2026-0418 ($1,480.00)\nAction: Attach VAT PDF invoice before Friday 18:00",
          meta: ["PNG · 312 KB", "Recognized offline", "Match: screenshot text"]
        },
        {
          name: "2026-travel-expense-policy.pdf",
          ext: "PDF",
          path: "D:\\Work\\Finance\\2026-travel-expense-policy.pdf",
          kind: "doc",
          snippet: "Section 4.2 Reimbursement & VAT Invoices: Claims missing legal entity tax ID return ERR_TAX_403 until PDF attachment is updated.",
          preview: "Section 4.2 Reimbursement & VAT Invoices\n\n1. Every travel expense claim must include the full machine-readable e-invoice PDF.\n2. Portal validation error ERR_TAX_403 occurs when the tax registration number is missing.",
          meta: ["PDF · 1.4 MB", "Page 4", "2026-11-18"]
        },
        {
          name: "gateway-504-timeout.png",
          ext: "PNG",
          path: "D:\\Logs\\Incidents\\gateway-504-timeout.png",
          kind: "ocr",
          ocrBadge: "Text recognized from image",
          ocrVisual: "504 Gateway Timeout on /api/v1/invoice/verify upstream timed out after 30000ms request_id=req_89a4f",
          snippet: "504 Gateway Timeout on /api/v1/invoice/verify · upstream timed out after 30000ms",
          preview: "GET /api/v1/invoice/verify -> 504 Gateway Timeout\nupstream timed out after 30000ms\nrequest_id=req_89a4f · invoice validator unreachable",
          meta: ["PNG · 480 KB", "Recognized offline", "Match: screenshot text"]
        },
        {
          name: "2024-vendor-addendum-gbk.txt",
          ext: "TXT",
          path: "D:\\Docs\\Legacy\\2024-vendor-addendum-gbk.txt",
          kind: "doc",
          snippet: "Settlement window for travel & invoice batches: net 15 business days after verified PDF receipt.",
          preview: "[Auto-detected legacy GBK encoding]\n\nClause 2 - Settlement Schedule\nPayment completes within 15 business days once the compliant invoice PDF clears Finance review.",
          meta: ["TXT · 28 KB", "GBK auto-detected", "2024-09-02"]
        },
        {
          name: "search.rs",
          ext: "RS",
          path: "C:\\Code\\dowse\\crates\\dowse-core\\src\\search.rs",
          kind: "code",
          snippet: "pub fn search_index(query: &str, mode: SearchMode) -> Result<SearchResponse> // text:/content: body-only scope",
          preview: "pub fn parse_query_modifiers(raw: &str) -> ParsedQuery {\n    // splits comma/whitespace AND terms while keeping quoted text exact\n    // text:/content: restricts matching to body and ocr_text\n}",
          meta: ["Rust · 19 KB", "78 code formats", "Line 14"]
        }
      ];

  const input = demo.querySelector(".cmd-input");
  const resultsEl = demo.querySelector(".cmd-results");
  const previewEl = demo.querySelector(".cmd-preview");
  const presets = Array.from(demo.querySelectorAll("[data-demo-query]"));
  const countEl = demo.querySelector("[data-demo-count]");

  let currentItems = corpus.slice(0, 4);
  let selectedIdx = 0;
  let activeQuery = input ? input.value : "";
  let lastPreviewKey = "";

  const escapeHtml = (str) =>
    String(str)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");

  const extractTerms = (q) =>
    q
      .replace(/["']/g, " ")
      .split(/[\s,，]+/)
      .map((t) => t.replace(/^(text|content|ext|path|mtime|size):/i, "").trim())
      .filter((t) => t && t.toUpperCase() !== "OR" && !t.startsWith("-"));

  const highlightText = (text, terms) => {
    let out = escapeHtml(text);
    for (const term of terms) {
      if (term.length < 2 && !/[\u4e00-\u9fff]/.test(term)) continue;
      const escaped = term.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
      out = out.replace(new RegExp(`(${escaped})`, "gi"), "<mark>$1</mark>");
    }
    return out;
  };

  const filterCorpus = (raw) => {
    const q = raw.trim();
    if (!q) return corpus.slice(0, 4);
    const tokens = q.split(/[\s,，]+/).filter(Boolean);
    let pool = corpus.slice();
    for (const tok of tokens) {
      const lower = tok.toLowerCase();
      if (lower.startsWith("ext:")) {
        const ext = lower.slice(4);
        if (ext) pool = pool.filter((item) => item.ext.toLowerCase() === ext);
      } else if (lower.startsWith("text:") || lower.startsWith("content:")) {
        const bodyTerm = lower.replace(/^(text|content):/, "");
        if (bodyTerm) {
          pool = pool.filter((item) => `${item.snippet}\n${item.preview}`.toLowerCase().includes(bodyTerm));
        }
      } else if (lower !== "or") {
        pool = pool.filter((item) =>
          `${item.name} ${item.path} ${item.snippet} ${item.preview}`.toLowerCase().includes(lower)
        );
      }
    }
    return pool.length > 0 ? pool : [];
  };

  const renderPreview = (item, terms) => {
    if (!previewEl) return;
    if (!item) {
      previewEl.innerHTML = `<div class="cmd-empty">${
        isZh ? "没有匹配到本地文档。试试下方推荐关键词。" : "No local matches. Try a preset below."
      }</div>`;
      return;
    }

    const nextKey = item.path;
    const changedItem = lastPreviewKey && lastPreviewKey !== nextKey;
    lastPreviewKey = nextKey;

    const bodyHtml =
      item.kind === "ocr"
        ? `
          <div class="cmd-ocr-card">
            <span class="cmd-ocr-badge">${escapeHtml(item.ocrBadge)}</span>
            <div class="cmd-ocr-mock">${highlightText(item.ocrVisual, terms)}</div>
          </div>
          <div class="cmd-ocr-drawer">
            <div class="cmd-ocr-label">${isZh ? "识别出的图中文字" : "Text inside screenshot"}</div>
            <div>${highlightText(item.preview, terms).replace(/\n/g, "<br>")}</div>
          </div>`
        : `<pre class="cmd-code-preview">${highlightText(item.preview, terms)}</pre>`;

    previewEl.innerHTML = `
      <div>
        <div class="cmd-preview-head">
          <div class="cmd-preview-title">${highlightText(item.name, terms)}</div>
          <div class="cmd-preview-sub">${escapeHtml(item.path)}</div>
        </div>
        <div class="cmd-preview-body" style="margin-top:12px;">${bodyHtml}</div>
      </div>
      <div class="cmd-preview-meta">${item.meta.map((m) => `<span>${escapeHtml(m)}</span>`).join("")}</div>
    `;

    if (changedItem && !reducedMotion) {
      previewEl.classList.remove("is-switching");
      void previewEl.offsetWidth;
      previewEl.classList.add("is-switching");
    }
  };

  const render = () => {
    if (!resultsEl) return;
    const terms = extractTerms(activeQuery);
    currentItems = filterCorpus(activeQuery);
    if (selectedIdx >= currentItems.length) selectedIdx = Math.max(0, currentItems.length - 1);

    if (countEl) {
      countEl.textContent = isZh
        ? `${currentItems.length} 条本地命中 · 12 ms`
        : `${currentItems.length} local hits · 12 ms`;
    }

    if (currentItems.length === 0) {
      resultsEl.innerHTML = `<div class="cmd-empty">${
        isZh ? "未命中任何已索引文件。" : "No indexed matches."
      }</div>`;
      renderPreview(null, terms);
      return;
    }

    resultsEl.innerHTML = currentItems
      .map((item, idx) => {
        const selected = idx === selectedIdx;
        return `
          <button type="button" class="cmd-row${selected ? " is-selected" : ""}" role="option" aria-selected="${selected}" data-row-idx="${idx}">
            <div class="cmd-row-top">
              <span class="cmd-name">${highlightText(item.name, terms)}</span>
              <span class="cmd-ext">${escapeHtml(item.ext)}</span>
            </div>
            <div class="cmd-path">${escapeHtml(item.path)}</div>
            <div class="cmd-snippet">${highlightText(item.snippet, terms)}</div>
          </button>`;
      })
      .join("");

    renderPreview(currentItems[selectedIdx], terms);

    for (const row of resultsEl.querySelectorAll(".cmd-row")) {
      row.addEventListener("click", () => {
        stopAutoDemo();
        selectedIdx = Number(row.dataset.rowIdx || "0");
        render();
      });
    }
  };

  let autoTimer = null;
  let userTookControl = false;
  let demoInView = true;

  const stopAutoDemo = () => {
    userTookControl = true;
    if (autoTimer) {
      clearTimeout(autoTimer);
      autoTimer = null;
    }
  };

  const syncPresetState = (q) => {
    for (const p of presets) {
      p.classList.toggle("is-active", p.dataset.demoQuery === q);
    }
  };

  for (const preset of presets) {
    preset.addEventListener("click", () => {
      stopAutoDemo();
      const q = preset.dataset.demoQuery || "";
      activeQuery = q;
      if (input) input.value = q;
      selectedIdx = 0;
      syncPresetState(q);
      render();
    });
  }

  if (input) {
    input.addEventListener("focus", stopAutoDemo);
    input.addEventListener("input", () => {
      stopAutoDemo();
      activeQuery = input.value;
      selectedIdx = 0;
      syncPresetState("");
      render();
    });
    input.addEventListener("keydown", (event) => {
      stopAutoDemo();
      if (event.key === "ArrowDown" && currentItems.length > 0) {
        event.preventDefault();
        selectedIdx = (selectedIdx + 1) % currentItems.length;
        render();
      } else if (event.key === "ArrowUp" && currentItems.length > 0) {
        event.preventDefault();
        selectedIdx = (selectedIdx - 1 + currentItems.length) % currentItems.length;
        render();
      }
    });
  }

  document.addEventListener("keydown", (event) => {
    if (event.key !== "/" || !input) return;
    const tag = (event.target && event.target.tagName) || "";
    if (/INPUT|TEXTAREA|SELECT/.test(tag)) return;
    event.preventDefault();
    stopAutoDemo();
    input.focus();
    input.select();
  });

  if (presets.length >= 2) {
    const sequence = presets.map((p) => p.dataset.demoQuery).filter(Boolean);
    let seqIdx = 0;

    if ("IntersectionObserver" in window) {
      const visObserver = new IntersectionObserver(
        (entries) => { demoInView = entries.some((e) => e.isIntersecting); },
        { threshold: 0.1 }
      );
      visObserver.observe(demo);
    }

    const typeNextQuery = () => {
      if (userTookControl) return;
      if (!demoInView) {
        autoTimer = setTimeout(typeNextQuery, 1500);
        return;
      }
      seqIdx = (seqIdx + 1) % sequence.length;
      const targetQuery = sequence[seqIdx];
      let charPos = 0;
      const stepType = () => {
        if (userTookControl) return;
        charPos += 1;
        activeQuery = targetQuery.slice(0, charPos);
        if (input) input.value = activeQuery;
        selectedIdx = 0;
        syncPresetState(charPos === targetQuery.length ? targetQuery : "");
        render();
        if (charPos < targetQuery.length) {
          autoTimer = setTimeout(stepType, 52);
        } else {
          autoTimer = setTimeout(typeNextQuery, 3400);
        }
      };
      stepType();
    };

    autoTimer = setTimeout(typeNextQuery, 2400);
  }

  render();
})();
