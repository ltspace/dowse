(() => {
  const isZh = (document.documentElement.lang || "").toLowerCase().startsWith("zh");
  const reducedMotion = matchMedia("(prefers-reduced-motion: reduce)").matches;

  // 0. Subtle scroll-settle motion on architectural surfaces (always legible; never starts hidden)
  const motionTargets = Array.from(
    document.querySelectorAll(".section-head, .stage-tabs, .studio-stage, .split-chapter, .keyboard-deck, .unboxed-col, .mcp-manifest, .mcp-terminal, .table-wrap, .compare-footnote, .step-item, .faq, .closing-cta h2, .closing-cta .cta")
  );
  if (!reducedMotion && motionTargets.length > 0 && "IntersectionObserver" in window) {
    document.documentElement.classList.add("js-motion");
    const motionObs = new IntersectionObserver(
      (entries) => {
        for (const entry of entries) {
          if (!entry.isIntersecting) continue;
          entry.target.classList.remove("is-pending");
          entry.target.classList.add("is-settled");
          motionObs.unobserve(entry.target);
        }
      },
      { threshold: 0, rootMargin: "40px 0px 40px 0px" }
    );
    for (const el of motionTargets) {
      el.classList.add("motion-item");
      const r = el.getBoundingClientRect();
      if (r.top < window.innerHeight * 0.9) {
        el.classList.add("is-settled");
      } else {
        el.classList.add("is-pending");
        motionObs.observe(el);
      }
    }
  }

  // 1. Studio Stage Tabs
  const stageTabs = Array.from(document.querySelectorAll("[data-stage-tab]"));
  const stagePanels = Array.from(document.querySelectorAll("[data-stage-panel]"));
  for (const tab of stageTabs) {
    tab.addEventListener("click", () => {
      const target = tab.dataset.stageTab;
      for (const t of stageTabs) {
        const active = t === tab;
        t.classList.toggle("is-active", active);
        t.setAttribute("aria-selected", String(active));
      }
      for (const panel of stagePanels) {
        panel.hidden = panel.dataset.stagePanel !== target;
      }
    });
  }

  // 2. Interactive OCR Optical Scan Toggle
  const ocrWrap = document.querySelector("[data-ocr-stage]");
  const ocrToggle = document.querySelector("[data-ocr-toggle]");
  const ocrReadout = document.querySelector("[data-ocr-readout]");
  if (ocrWrap && ocrToggle && ocrReadout) {
    let highlighted = true;
    const syncOcr = (triggerBeam) => {
      ocrToggle.setAttribute("aria-pressed", String(highlighted));
      ocrToggle.textContent = highlighted
        ? (isZh ? "再扫一次识别词" : "Run OCR highlight pass")
        : (isZh ? "查看 OCR 高亮" : "Show OCR highlights");
      ocrReadout.textContent = highlighted
        ? (isZh
            ? "Windows.Media.Ocr 已提取图中 4 行文字，侧边抽屉可直接复制关键词"
            : "Windows.Media.Ocr extracted 4 lines locally; click highlighted terms in the drawer to copy")
        : (isZh
            ? "点击放大后可在 1%–800% 查看器中逐行核对截图细节"
            : "Zoom from 1% to 800% to inspect fine print on dense screenshots");
      if (triggerBeam && !reducedMotion) {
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
        { threshold: 0.2 }
      );
      ocrObs.observe(ocrWrap);
    }
  }

  // 3. Tactile Keyboard Keycap Readout
  const keycaps = Array.from(document.querySelectorAll("[data-hotkey]"));
  const keyTitle = document.querySelector("[data-key-title]");
  const keyDesc = document.querySelector("[data-key-desc]");
  if (keycaps.length > 0 && keyTitle && keyDesc) {
    const activateKey = (cap) => {
      for (const k of keycaps) k.classList.toggle("is-active", k === cap);
      keyTitle.textContent = cap.dataset.keyTitle || cap.textContent;
      keyDesc.textContent = cap.dataset.keyDesc || "";
    };
    for (const cap of keycaps) {
      cap.addEventListener("click", () => activateKey(cap));
      cap.addEventListener("focus", () => activateKey(cap));
    }
  }

  // 4. Unified MCP Terminal Tabs & Clipboard Copy
  const mcpTabs = Array.from(document.querySelectorAll("[data-mcp-tab]"));
  const mcpPanes = Array.from(document.querySelectorAll("[data-mcp-pane]"));
  const copyBtn = document.querySelector("[data-copy-active]");
  let activeMcpTarget = "mcp-claude";

  for (const tab of mcpTabs) {
    tab.addEventListener("click", () => {
      const target = tab.dataset.mcpTab;
      for (const t of mcpTabs) {
        const active = t === tab;
        t.classList.toggle("is-active", active);
        t.setAttribute("aria-selected", String(active));
      }
      for (const pane of mcpPanes) {
        const show = pane.dataset.mcpPane === target;
        pane.hidden = !show;
        if (show) {
          const code = pane.querySelector("code");
          if (code && code.id) activeMcpTarget = code.id;
        }
      }
    });
  }

  if (copyBtn) {
    copyBtn.addEventListener("click", async () => {
      const codeEl = document.getElementById(activeMcpTarget);
      if (!codeEl) return;
      try {
        await navigator.clipboard.writeText(codeEl.textContent || "");
        const prev = copyBtn.textContent;
        copyBtn.textContent = isZh ? "已复制" : "Copied";
        setTimeout(() => { copyBtn.textContent = prev; }, 1600);
      } catch (_) {}
    });
  }

  // Annotate wide comparison tables for clean mobile stacked rendering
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

  // Fallback per-block copy buttons if used on Guide / SEO pages
  for (const btn of document.querySelectorAll("[data-copy]")) {
    btn.addEventListener("click", async () => {
      const codeEl = btn.dataset.copy ? document.getElementById(btn.dataset.copy) : null;
      if (!codeEl) return;
      try {
        await navigator.clipboard.writeText(codeEl.textContent || "");
        const prev = btn.textContent;
        btn.textContent = isZh ? "已复制" : "Copied";
        setTimeout(() => { btn.textContent = prev; }, 1600);
      } catch (_) {}
    });
  }

  // 5. Floating Hero Dowse Command Window ([data-ui="dowse-demo"])
  const demo = document.querySelector('[data-ui="dowse-demo"]');
  if (!demo) return;

  const corpus = isZh
    ? [
        {
          name: "微信截图_报销驳回说明.png",
          ext: "PNG",
          path: "D:\\WeChat\\Screenshots\\微信截图_报销驳回说明.png",
          kind: "ocr",
          ocrBadge: "Windows.Media.Ocr 本地识别",
          ocrVisual: "企业微信财务审批驳回：发票抬头需填写公司全称，错误码 ERR_TAX_403，请在周五 18:00 前补传电子发票 PDF",
          snippet: "财务审核驳回 · 发票抬头需填写全称 · 错误码 ERR_TAX_403 · 请在周五 18:00 前补传电子发票 PDF",
          preview: "企业微信 · 报销审批通知\n财务审核驳回 · 发票抬头需填写全称\n错误码 ERR_TAX_403 · 请在周五 18:00 前补传电子发票 PDF\n报销单号：BX-2026-0418 · 金额：¥1,480.00",
          meta: ["PNG · 312 KB", "已跳过云盘占位", "命中：图片 OCR"]
        },
        {
          name: "2026差旅与报销规范.pdf",
          ext: "PDF",
          path: "D:\\Work\\财务制度\\2026差旅与报销规范.pdf",
          kind: "doc",
          snippet: "第 4.2 条 报销凭证与电子发票要求：提交报销须上传增值税电子发票 PDF，错误码 ERR_TAX_403 对应税号缺失。",
          preview: "第 4.2 条 报销凭证与电子发票要求\n\n1. 提交差旅或办公报销单时，必须上传完整的增值税电子发票 PDF 原件。\n2. 发票抬头须与公司工商注册全称一致；若系统提示 ERR_TAX_403，请核对纳税人识别号后重开。",
          meta: ["PDF 文本层 · 1.4 MB", "jieba + BM25", "2026-11-18"]
        },
        {
          name: "网关504报错截图.png",
          ext: "PNG",
          path: "D:\\Logs\\排障\\网关504报错截图.png",
          kind: "ocr",
          ocrBadge: "Windows.Media.Ocr 本地识别",
          ocrVisual: "504 Gateway Timeout /api/v1/invoice/verify upstream timed out after 30000ms",
          snippet: "504 Gateway Timeout on /api/v1/invoice/verify · 报销发票校验接口超时",
          preview: "GET /api/v1/invoice/verify 504 Gateway Timeout\nupstream timed out (10060) after 30000ms\nrequest_id=req_89a4f · retry_after=5s",
          meta: ["PNG · 480 KB", "已跳过云盘占位", "命中：图片 OCR"]
        },
        {
          name: "2024合同补充协议_GBK.txt",
          ext: "TXT",
          path: "D:\\Docs\\归档_GBK\\2024合同补充协议_GBK.txt",
          kind: "doc",
          snippet: "关于年度差旅服务结算与增值税电子发票开具周期的补充条款：收到发票后 15 个工作日内结算。",
          preview: "【chardetng 自动识别为 GBK】\n\n第 2 条 费用结算周期\n甲方应在收到乙方合规增值税电子发票及报销明细清单后 15 个工作日内完成对公付款。",
          meta: ["TXT (GBK) · 28 KB", "chardetng 识别", "2024-09-02"]
        },
        {
          name: "search.rs",
          ext: "RS",
          path: "C:\\Code\\dowse\\crates\\dowse-core\\src\\search.rs",
          kind: "code",
          snippet: "pub fn search_index(query: &str, mode: SearchMode) -> Result<SearchResponse> // text:/content: body-only filter",
          preview: "pub fn parse_query_modifiers(raw: &str) -> ParsedQuery {\n    // comma & whitespace both split AND terms unless quoted\n    // text:/content: limits matching to body + ocr_text\n}",
          meta: ["Rust · 19 KB", "37 种代码格式", "本地索引"]
        }
      ]
    : [
        {
          name: "slack-expense-rejection.png",
          ext: "PNG",
          path: "D:\\Screenshots\\slack-expense-rejection.png",
          kind: "ocr",
          ocrBadge: "Windows.Media.Ocr local text",
          ocrVisual: "Finance thread: expense rejected with ERR_TAX_403. Re-upload e-invoice PDF with full legal entity title before Friday 18:00.",
          snippet: "Finance bot: rejected · error ERR_TAX_403 · re-upload PDF invoice with full company name",
          preview: "Finance Ops · Slack screenshot\nStatus: Rejected · Reason: Tax ID mismatch\nCode: ERR_TAX_403 · Claim: BX-2026-0418 ($1,480.00)\nAction: Attach VAT PDF invoice before Friday 18:00",
          meta: ["PNG · 312 KB", "Cloud placeholder safe", "Hit: Screenshot OCR"]
        },
        {
          name: "2026-travel-expense-policy.pdf",
          ext: "PDF",
          path: "D:\\Work\\Finance\\2026-travel-expense-policy.pdf",
          kind: "doc",
          snippet: "Section 4.2 Reimbursement & VAT Invoices: Claims missing legal entity tax ID return ERR_TAX_403 until PDF attachment is updated.",
          preview: "Section 4.2 Reimbursement & VAT Invoices\n\n1. Every travel expense claim must include the full machine-readable e-invoice PDF.\n2. Portal validation error ERR_TAX_403 occurs when the tax registration number is missing.",
          meta: ["PDF text layer · 1.4 MB", "BM25 ranking", "2026-11-18"]
        },
        {
          name: "gateway-504-timeout.png",
          ext: "PNG",
          path: "D:\\Logs\\Incidents\\gateway-504-timeout.png",
          kind: "ocr",
          ocrBadge: "Windows.Media.Ocr local text",
          ocrVisual: "504 Gateway Timeout on /api/v1/invoice/verify upstream timed out after 30000ms request_id=req_89a4f",
          snippet: "504 Gateway Timeout on /api/v1/invoice/verify · upstream timed out after 30000ms",
          preview: "GET /api/v1/invoice/verify -> 504 Gateway Timeout\nupstream timed out after 30000ms\nrequest_id=req_89a4f · invoice validator unreachable",
          meta: ["PNG · 480 KB", "Cloud placeholder safe", "Hit: Screenshot OCR"]
        },
        {
          name: "2024-vendor-addendum-gbk.txt",
          ext: "TXT",
          path: "D:\\Docs\\Legacy\\2024-vendor-addendum-gbk.txt",
          kind: "doc",
          snippet: "Settlement window for travel & invoice batches: net 15 business days after verified PDF receipt.",
          preview: "[Auto-detected legacy encoding via chardetng]\n\nClause 2 — Settlement Schedule\nPayment completes within 15 business days once the compliant invoice PDF clears Finance review.",
          meta: ["TXT · 28 KB", "chardetng", "2024-09-02"]
        },
        {
          name: "search.rs",
          ext: "RS",
          path: "C:\\Code\\dowse\\crates\\dowse-core\\src\\search.rs",
          kind: "code",
          snippet: "pub fn search_index(query: &str, mode: SearchMode) -> Result<SearchResponse> // text:/content: body-only scope",
          preview: "pub fn parse_query_modifiers(raw: &str) -> ParsedQuery {\n    // splits comma/whitespace AND terms while keeping quoted text exact\n    // text:/content: restricts matching to body and ocr_text\n}",
          meta: ["Rust · 19 KB", "37 code formats", "Local Tantivy index"]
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

    const bodyHtml =
      item.kind === "ocr"
        ? `
          <div class="cmd-ocr-card">
            <span class="cmd-ocr-badge">${escapeHtml(item.ocrBadge)}</span>
            <div class="cmd-ocr-mock">${highlightText(item.ocrVisual, terms)}</div>
          </div>
          <div class="cmd-ocr-drawer">
            <div class="cmd-ocr-label">${isZh ? "图中文字（OCR 提取结果）" : "Extracted OCR text"}</div>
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

  // Cyclical auto-typing showcase that stops cleanly on user interaction or reduced-motion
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

  if (!reducedMotion && presets.length >= 2) {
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
          autoTimer = setTimeout(stepType, 55);
        } else {
          autoTimer = setTimeout(typeNextQuery, 3800);
        }
      };
      stepType();
    };

    autoTimer = setTimeout(typeNextQuery, 1100);
  }

  render();
})();
