//! Injected live-browser runtime JavaScript and small script builders.

use std::sync::OnceLock;

use super::KOTOBA_FAST_CURSOR_ENV;

/// Same-origin localStorage key mirrored by the BrowserPane fast-cursor pill
/// so the flag survives a WebView navigation.
const FAST_CURSOR_STORAGE_KEY: &str = "kotoba-fast-cursor";

/// True for `1`, `true`, `yes` and `on`; false for empty / `0` / `false` /
/// `no` / `off`. Shared by the environment flag and the in-page flag.
pub(super) fn env_flag_enabled(value: &str) -> bool {
    !matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "" | "0" | "false" | "no" | "off"
    )
}

/// Process-wide fast-cursor option, read once from `KOTOBA_FAST_CURSOR`.
pub(super) fn fast_cursor_env_enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var(KOTOBA_FAST_CURSOR_ENV)
            .map(|value| env_flag_enabled(&value))
            .unwrap_or(false)
    })
}

/// Script that mirrors the fast-cursor option into the native WebView before
/// the live runtime is injected. The runtime reads this flag synchronously.
pub(crate) fn fast_cursor_script(enabled: bool) -> String {
    format!(
        "(() => {{ window.__kotobaFastCursor = {enabled}; \
         try {{ window.localStorage?.setItem('{FAST_CURSOR_STORAGE_KEY}', {enabled} ? '1' : '0'); }} catch (_) {{}} \
         window.dispatchEvent(new CustomEvent('kotoba-fast-cursor', {{ detail: {enabled} }})); \
         return true; }})()"
    )
}

/// Script that invalidates all numbered refs after navigation or a user
/// takeover. `doc_generation` is stored in sessionStorage so it stays
/// monotonic across WebView navigations; stale `@eN` refs are rejected.
pub(crate) fn ref_invalidation_script(reason: &str) -> String {
    let reason_json = serde_json::to_string(reason).unwrap_or_else(|_| "\"navigation\"".to_string());
    format!(
        "(() => {{ window.__invalidateKotobaRefs?.({reason_json}); \
         window.__kotobaAgent?.invalidateRefs?.({reason_json}); return true; }})()"
    )
}

pub(super) const LIVE_BROWSER_RUNTIME: &str = r###"
if (!window.__kotobaAgent) {
  window.__kotobaAgent = (() => {
    const interactive = 'a[href], button, input:not([type="hidden"]), textarea, select, [role="button"], [role="link"], [role="tab"], [role="checkbox"], [role="radio"], [role="option"], [role="menuitem"], [role="listbox"], [role="switch"], [role="slider"], [role="combobox"], summary, [contenteditable="true"], [tabindex]:not([tabindex="-1"]), [onclick]';
    // Cookie/consent walls are REAL page controls, not ads. They stay visible
    // and are surfaced as explicit @e accept/reject refs below.
    const skip = 'nav, header, footer, aside, script, style, noscript, svg, iframe, [hidden], [aria-hidden="true"], [id*="ad-slot"], [class*="ad-slot"], [id*="ad-container"], [class*="ad-container"], [id*="ad-banner"], [class*="ad-banner"], [id*="advert"], [class*="advert"], [id*="sponsored"], [class*="sponsored"], [id*="taboola"], [class*="taboola"], [id*="outbrain"], [class*="outbrain"], [id*="criteo"], [class*="criteo"], [id*="newsletter"], [class*="newsletter"]';
    const skipMinimal = 'script, style, noscript, svg, iframe, [hidden], [aria-hidden="true"], [id*="ad-slot"], [class*="ad-slot"], [id*="ad-container"], [class*="ad-container"], [id*="ad-banner"], [class*="ad-banner"], [id*="advert"], [class*="advert"], [id*="sponsored"], [class*="sponsored"], [id*="taboola"], [class*="taboola"], [id*="outbrain"], [class*="outbrain"], [id*="criteo"], [class*="criteo"]';
    const textInput = 'textarea, input:not([type]), input:is([type="text"], [type="search"], [type="email"], [type="url"], [type="tel"], [type="number"])';
    const SETTLE_BUDGET_MS = 1200;
    const clean = text => String(text || '').replace(/\s+/g, ' ').trim();
    // Cosmetic ad-hiding: pure ad/tracker containers only. Never hide a
    // cookie/consent banner — hiding the accept/reject controls was the
    // self-defeating bug that trapped EU pages behind an invisible wall.
    (function injectAdHide(){
      if (document.querySelector('style[data-kotoba-adhide]')) return;
      const style = document.createElement('style');
      style.setAttribute('data-kotoba-adhide', '1');
      style.textContent = '[class*="ad-slot"],[class*="ad-container"],[class*="ad-banner"],[class*="advert"],[class*="sponsored"],[class*="taboola"],[class*="outbrain"],[class*="criteo"],iframe[src*="doubleclick"],iframe[src*="googlesyndication"],iframe[src*="taboola"],iframe[src*="outbrain"]{display:none!important;visibility:hidden!important;height:0!important;min-height:0!important;overflow:hidden!important}';
      (document.head || document.documentElement).appendChild(style);
    })();
    const content = () => document.querySelector('article, main, [role="main"]') || document.body;
    const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
    // KOTOBA_FAST_CURSOR (Rust env/option) is mirrored into the WebView by
    // fast_cursor_script(); the BrowserPane pill can flip it at any time.
    const fastCursor = {
      value: (() => {
        try {
          if (window.__kotobaFastCursor === true || window.localStorage?.getItem('kotoba-fast-cursor') === '1') return true;
        } catch (_) {}
        return false;
      })()
    };
    window.addEventListener('kotoba-fast-cursor', event => {
      fastCursor.value = Boolean(event.detail);
      const el = document.getElementById('__kotoba_cursor__');
      if (el) el.style.transition = fastCursor.value ? 'none' : 'transform 420ms cubic-bezier(0.22, 1, 0.36, 1)';
    });
    const cosmetic = ms => fastCursor.value ? Promise.resolve() : delay(ms);

    // Numbered refs are bound to a monotonic document generation and snapshot
    // id. Navigation (including SPA history) and user takeover bump the
    // generation and clear every @e ref; stale refs are rejected by find().
    const counter = key => { try { return Number(window.sessionStorage?.getItem(key) || 0) || 0; } catch (_) { return 0; } };
    const storeCounter = (key, value) => { try { window.sessionStorage?.setItem(key, String(value)); } catch (_) {} };
    let docGeneration = counter('kotoba-doc-generation');
    let snapshotId = counter('kotoba-snapshot-id');
    let lastInvalidation = 'init';
    let references = [];
    function bumpGeneration(reason) {
      docGeneration += 1;
      snapshotId += 1;
      storeCounter('kotoba-doc-generation', docGeneration);
      storeCounter('kotoba-snapshot-id', snapshotId);
      lastInvalidation = String(reason || 'navigation');
      for (const binding of references) {
        try { binding.el.removeAttribute('data-kotoba-ref'); } catch (_) {}
      }
      references = [];
      return { doc_generation: docGeneration, snapshot_id: snapshotId, reason: lastInvalidation };
    }
    function nextSnapshotId() {
      snapshotId += 1;
      storeCounter('kotoba-snapshot-id', snapshotId);
      return snapshotId;
    }
    const invalidateRefs = reason => bumpGeneration(reason);
    window.__invalidateKotobaRefs = invalidateRefs;
    for (const eventName of ['pageshow', 'hashchange', 'popstate']) {
      window.addEventListener(eventName, () => invalidateRefs(eventName));
    }
    bumpGeneration('init');

    // Event-driven settlement: MutationObserver signals DOM churn, patched
    // fetch + ResourceTiming signal network activity. No blind 1800/400/430ms
    // sleeps remain; fast mode resolves immediately with waited_ms = 0.
    const pendingNetwork = new Set();
    if (!window.__kotobaFetchPatched && typeof window.fetch === 'function') {
      const originalFetch = window.fetch;
      window.fetch = function (...args) {
        const token = Symbol('kotoba-fetch');
        pendingNetwork.add(token);
        try {
          return Promise.resolve(originalFetch.apply(this, args)).finally(() => pendingNetwork.delete(token));
        } catch (error) { pendingNetwork.delete(token); throw error; }
      };
      window.__kotobaFetchPatched = true;
    }
    function networkIdle() {
      if (pendingNetwork.size) return false;
      if (document.readyState !== 'complete') return false;
      try {
        const now = performance.now();
        const busy = performance.getEntriesByType('resource').some(entry =>
          entry.responseEnd > 0 && entry.responseEnd > now - 90);
        if (busy) return false;
      } catch (_) {}
      return true;
    }
    function settleAndObserve(maxWaitMs) {
      const budget = Math.max(0, Math.min(4000, Number(maxWaitMs) || 0));
      const started = performance.now();
      if (fastCursor.value) {
        return Promise.resolve({ settled: true, waited_ms: 0, reason: 'fast-cursor', doc_generation: docGeneration, snapshot_id: snapshotId });
      }
      return new Promise(resolve => {
        let lastMutation = started;
        let observer = null;
        let timer = null;
        const finish = reason => {
          if (timer !== null) clearTimeout(timer);
          try { observer?.disconnect(); } catch (_) {}
          resolve({
            settled: reason === 'network-idle',
            waited_ms: Math.round(performance.now() - started),
            reason, doc_generation: docGeneration, snapshot_id: snapshotId
          });
        };
        try {
          observer = new MutationObserver(() => { lastMutation = performance.now(); });
          observer.observe(document.documentElement || document, {
            subtree: true, childList: true, attributes: true, characterData: true
          });
        } catch (_) {}
        const tick = () => {
          if (networkIdle() && performance.now() - lastMutation >= 110) finish('network-idle');
          else if (performance.now() - started >= budget) finish('max-wait');
          else timer = setTimeout(tick, 25);
        };
        timer = setTimeout(tick, 0);
      });
    }
    window.__settleAndObserve = settleAndObserve;
    const settleResults = new Map();
    window.__beginSettle = (id, maxWaitMs) => {
      settleResults.set(id, { state: 'pending' });
      settleAndObserve(maxWaitMs).then(
        value => settleResults.set(id, { state: 'done', value }),
        error => settleResults.set(id, { state: 'error', error: String(error?.message || error) })
      );
      return true;
    };
    window.__takeSettle = id => {
      const result = settleResults.get(id);
      if (result && (result.state === 'done' || result.state === 'error')) settleResults.delete(id);
      return result || null;
    };
    const inViewport = rect => rect.bottom > 0 && rect.top < innerHeight && rect.right > 0 && rect.left < innerWidth;
    const visible = el => el?.isConnected && !el.closest('[inert]') &&
      el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true }) &&
      el.getBoundingClientRect().width > 0 && el.getBoundingClientRect().height > 0;
    const enabled = el => visible(el) && !el.matches(':disabled, [aria-disabled="true"]');
    const labels = el => [
      el.getAttribute('aria-label'), el.innerText, (el.matches('input[type="checkbox"],input[type="radio"]') ? (el.labels?.[0]?.innerText || el.closest('label')?.innerText || el.parentElement?.innerText || '') : ''), el.getAttribute('placeholder'),
      el.matches('input[type="submit"],input[type="button"]') ? el.value : '',
      el.getAttribute('title'), el.getAttribute('name')
    ].map(clean).filter(Boolean);
    const labelFor = el => labels(el)[0] || el.localName;
    const styles = (el, values) => Object.assign(el.style, values);
    const waitForScroll = async position => {
      let previous = position();
      let stable = 0;
      for (let elapsed = 0; elapsed < 1200; elapsed += 50) {
        await delay(50);
        const next = position();
        stable = next === previous ? stable + 1 : 0;
        if (stable >= 3) break;
        previous = next;
      }
    };

    const cursor = document.createElement('div');
    cursor.id = '__kotoba_cursor__';
    cursor.setAttribute('aria-hidden', 'true');
    cursor.setAttribute('popover', 'manual');
    styles(cursor, {
      all: 'initial', position: 'fixed', inset: '0 auto auto 0', zIndex: '2147483647',
      margin: '0', padding: '0', border: '0', overflow: 'visible', background: 'transparent',
      pointerEvents: 'none', transform: 'translate(24px, 24px)',
      transition: 'transform 420ms cubic-bezier(0.22, 1, 0.36, 1)'
    });
    const shadow = cursor.attachShadow({ mode: 'closed' });
    const svg = document.createElementNS('http://www.w3.org/2000/svg', 'svg');
    svg.setAttribute('width', '24');
    svg.setAttribute('height', '28');
    svg.setAttribute('viewBox', '0 0 24 28');
    const pointer = document.createElementNS(svg.namespaceURI, 'path');
    pointer.setAttribute('d', 'M2 2 L2 22 L8 17 L12 26 L16 24 L12 15 L21 14 Z');
    pointer.setAttribute('fill', '#B982F6');
    pointer.setAttribute('stroke', '#11192B');
    pointer.setAttribute('stroke-width', '1.5');
    pointer.setAttribute('stroke-linejoin', 'round');
    svg.append(pointer);
    const badge = document.createElement('span');
    styles(badge, {
      position: 'absolute', left: '20px', top: '18px', borderRadius: '4px',
      background: '#11192B', color: '#B982F6', border: '1px solid #B982F6',
      padding: '3px 6px', whiteSpace: 'nowrap', font: '600 11px system-ui'
    });
    shadow.append(svg, badge);

    async function moveTo(x, y, label) {
      if (!cursor.isConnected) {
        document.documentElement.append(cursor);
        // The top layer keeps the cursor visible over modal cookie dialogs.
        cursor.showPopover();
        // Give the first move a rendered starting position (0 ms in fast mode).
        cursor.getBoundingClientRect();
        await cosmetic(30);
      }
      x = Math.max(0, Math.min(innerWidth - 4, x));
      y = Math.max(0, Math.min(innerHeight - 4, y));
      badge.textContent = 'Kotoba · ' + label;
      if (x > innerWidth - 142) {
        badge.style.left = 'auto';
        badge.style.right = '2px';
      } else {
        badge.style.left = '20px';
        badge.style.right = 'auto';
      }
      badge.style.top = y > innerHeight - 42 ? '-24px' : '18px';
      cursor.style.transform = `translate(${x}px, ${y}px)`;
      // Fast mode skips the 430 ms cosmetic glide entirely.
      await cosmetic(430);
    }

    async function pointAt(rect, label) {
      const left = Math.max(0, rect.left);
      const right = Math.min(innerWidth, rect.right);
      const top = Math.max(0, rect.top);
      const bottom = Math.min(innerHeight, rect.bottom);
      await moveTo((left + right) / 2, (top + bottom) / 2, label);
    }

    function ripple() {
      const ring = document.createElement('span');
      styles(ring, {
        position: 'fixed', left: '2px', top: '2px', width: '26px', height: '26px',
        boxSizing: 'border-box', border: '2px solid #B982F6', borderRadius: '50%'
      });
      shadow.prepend(ring);
      const animation = ring.animate([
        { transform: 'translate(-50%, -50%) scale(.35)', opacity: 1 },
        { transform: 'translate(-50%, -50%) scale(1.4)', opacity: 0 }
      ], 350);
      animation.onfinish = () => ring.remove();
    }

    // Pierce open Shadow DOM roots and same-origin iframes. Cross-origin
    // frames are intentionally skipped: contentDocument throws by design.
    function* documentRoots(root = document, frameDepth = 0) {
      if (!root) return;
      yield root;
      try {
        for (const el of root.querySelectorAll('*')) {
          if (el.shadowRoot) {
            yield el.shadowRoot;
            yield* documentRoots(el.shadowRoot, frameDepth);
          }
        }
      } catch (_) {}
      if (frameDepth >= 4) return;
      let frames = [];
      try { frames = Array.from(root.querySelectorAll('iframe')); } catch (_) {}
      for (const frame of frames.slice(0, 8)) {
        try {
          const frameDoc = frame.contentDocument;
          if (frameDoc && frameDoc.readyState !== 'loading') {
            yield* documentRoots(frameDoc, frameDepth + 1);
          }
        } catch (_) {}
      }
    }
    function interactiveElements(root = document) {
      const seen = new Set();
      const elements = [];
      for (const docRoot of documentRoots(root)) {
        let found = [];
        try { found = Array.from(docRoot.querySelectorAll(interactive)); } catch (_) {}
        for (const el of found) {
          if (!seen.has(el)) { seen.add(el); elements.push(el); }
        }
      }
      return elements;
    }
    function allElements(root = document) {
      const seen = new Set();
      const elements = [];
      for (const docRoot of documentRoots(root)) {
        let found = [];
        try { found = Array.from(docRoot.querySelectorAll(interactive + ', div, span, li, td, th, label')); } catch (_) {}
        for (const el of found) {
          if (!seen.has(el)) { seen.add(el); elements.push(el); }
        }
      }
      return elements;
    }
    function* textNodes(root, includeChrome = false) {
      const skipSelector = includeChrome ? skipMinimal : skip;
      for (const docRoot of documentRoots(root)) {
        const walker = document.createTreeWalker(docRoot, NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT, {
          acceptNode(node) {
            if (node.nodeType === Node.TEXT_NODE) return NodeFilter.FILTER_ACCEPT;
            if (node.matches?.(skipSelector) || getComputedStyle(node).display === 'none') return NodeFilter.FILTER_REJECT;
            return NodeFilter.FILTER_SKIP;
          }
        });
        while (walker.nextNode()) {
          const node = walker.currentNode;
          const parent = node.parentElement;
          if (node.data.trim() && parent?.checkVisibility({
            checkOpacity: true, checkVisibilityCSS: true, contentVisibilityAuto: false
          })) yield node;
        }
      }
    }
    // Consent banners are classified, never hidden: accept/reject/manage
    // controls become high-priority @e refs and a compact consent_banner
    // summary so the agent can act explicitly instead of fighting a wall.
    const consentHint = /cookie|consent|gdpr|ccpa|privacy|data protection|tracking preferences/i;
    function consentContainer(el) {
      let node = el;
      for (let depth = 0; node && depth < 6; depth += 1) {
        const attrs = [node.getAttribute?.('id'), node.getAttribute?.('class'),
          node.getAttribute?.('role'), node.getAttribute?.('aria-label')].filter(Boolean).join(' ');
        if (consentHint.test(attrs)) return node;
        node = node.parentElement || node.host;
      }
      return null;
    }
    function consentKind(el) {
      const container = consentContainer(el);
      if (!container) return null;
      const label = clean([labels(el).join(' '), el.value].join(' ')).toLowerCase();
      if (!label) return null;
      if (/\breject\b|\bdecline\b|\bdeny\b|opt[- ]?out|not now|necessary only|essential only|ablehnen|rechazar|refuser/.test(label)) return 'reject';
      if (/\baccept\b|\bagree\b|\ballow\b|\bcontinue\b|akzeptieren|zustimmen|aceptar|accepter/.test(label)) return 'accept';
      if (/manage|settings|preferences|options|einstellungen|gestionar/.test(label)) return 'manage';
      return null;
    }

    let lastObservedUrl = location.href;
    function extractPage() {
      // SPA pushState navigations do not fire popstate; an observed URL
      // change invalidates every previously issued @e ref.
      if (location.href !== lastObservedUrl) {
        lastObservedUrl = location.href;
        invalidateRefs('url-change');
      }
      const collectText = (rootEl, includeChrome) => {
        const vp = [];
        const bd = [];
        let vpLen = 0;
        let bdLen = 0;
        const range = document.createRange();
        for (const node of textNodes(rootEl, includeChrome)) {
          const text = clean(node.data);
          range.selectNodeContents(node);
          if (Array.from(range.getClientRects()).some(inViewport)) {
            if (vpLen < 10000) {
              vp.push(text);
              vpLen += text.length + 1;
            }
          } else if (bdLen < 10000) {
            bd.push(text);
            bdLen += text.length + 1;
          }
        }
        return { vp, bd, total: vpLen + bdLen };
      };
      let collected = collectText(content(), false);
      if (collected.total < 180 && document.body) {
        const fallback = collectText(document.body, true);
        if (fallback.total > collected.total) collected = fallback;
      }
      const viewport = collected.vp;
      const body = collected.bd;
      const visibleText = viewport.join(' ').slice(0, 10000);
      const candidates = [];
      const seenElements = new Set();
      const viewportArea = Math.max(1, innerWidth * innerHeight);
      const isWrapperNoise = el => {
        if (el.matches('a[href], button, input, textarea, select, summary, [role="button"], [role="link"], [role="tab"], [role="checkbox"], [role="radio"], [role="option"], [role="menuitem"], [role="switch"], [role="combobox"], [role="slider"]')) {
          return false;
        }
        const rect = el.getBoundingClientRect();
        if (rect.width * rect.height > viewportArea * 0.55) return true;
        if (el.querySelector(interactive)) return true;
        const txt = clean(el.innerText);
        if (txt.length > 180) return true;
        return false;
      };
      for (const el of interactiveElements(document)) {
        if (seenElements.has(el) || !enabled(el)) continue;
        if (isWrapperNoise(el)) continue;
        seenElements.add(el);
        candidates.push(el);
      }
      // Visible clickable leaf controls that only signal via computed cursor.
      for (const el of allElements(document)) {
        if (seenElements.has(el) || !enabled(el)) continue;
        if (isWrapperNoise(el)) continue;
        try {
          if (getComputedStyle(el).cursor === 'pointer') {
            const lbl = labels(el)[0];
            if (!lbl) continue;
            seenElements.add(el);
            candidates.push(el);
          }
        } catch (_) {
          // Style access can fail on detached or synthetic nodes.
        }
      }
      const rank = el => {
        if (consentKind(el)) return -1; // consent accept/reject first
        const rect = el.getBoundingClientRect();
        if (!inViewport(rect)) return 2;
        if (el.matches(textInput + ', select')) return 0;
        return el.closest('dialog, [role="dialog"], [aria-modal="true"]') ? 0 : 1;
      };
      const ranked = candidates.map(el => {
        const rect = el.getBoundingClientRect();
        return { el, rank: rank(el), top: Math.round(rect.top), left: Math.round(rect.left) };
      });
      ranked.sort((a, b) => (a.rank - b.rank) || (a.top - b.top) || (a.left - b.left));
      const bindingSnapshot = nextSnapshotId();
      for (const binding of references) {
        try { binding.el.removeAttribute('data-kotoba-ref'); } catch (_) {}
      }
      references = ranked.slice(0, 80).map(({ el }) => ({
        el, generation: docGeneration, snapshot: bindingSnapshot
      }));
      const elements = references.map((binding, index) => {
        const el = binding.el;
        const ref = '@e' + (index + 1);
        el.setAttribute('data-kotoba-ref', String(index + 1));
        const consent = consentKind(el);
        const rect = el.getBoundingClientRect();
        const item = {
          ref, tag: el.localName, text: labelFor(el).slice(0, 140), href: el.href || null,
          role: el.getAttribute('role') || null, consent,
          in_viewport: inViewport(rect),
          checked: el.getAttribute('aria-checked')
            ?? (typeof el.checked === 'boolean' ? String(el.checked) : null),
          pressed: el.getAttribute('aria-pressed')
            ?? (typeof el.pressed === 'boolean' ? String(el.pressed) : null),
          expanded: el.getAttribute('aria-expanded')
            ?? (typeof el.expanded === 'boolean' ? String(el.expanded) : null)
        };
        if (item.in_viewport) {
          item.rect = {
            x: Math.round(rect.left), y: Math.round(rect.top),
            w: Math.round(rect.width), h: Math.round(rect.height)
          };
        }
        if (el instanceof HTMLSelectElement) {
          const selectedOpt = el.options[el.selectedIndex];
          item.value = selectedOpt ? clean(selectedOpt.text || selectedOpt.value) : el.value;
          item.options = Array.from(el.options).slice(0, 16).map(opt => clean(opt.text || opt.value)).filter(Boolean);
        } else if (el instanceof HTMLInputElement || el instanceof HTMLTextAreaElement) {
          if (el.type !== 'password' && el.value) {
            item.value = String(el.value).slice(0, 120);
          }
        }
        return item;
      });
      // Detect visual/embedded surfaces (canvases, cross-origin iframes, large SVGs)
      // so the agent knows when to call browser_screenshot() or open an iframe URL.
      const visual_surfaces = [];
      for (const docRoot of documentRoots(document)) {
        try {
          for (const canvas of docRoot.querySelectorAll('canvas')) {
            if (!visible(canvas)) continue;
            const r = canvas.getBoundingClientRect();
            if (r.width >= 80 && r.height >= 80) {
              visual_surfaces.push({
                kind: 'canvas',
                aria_label: clean(canvas.getAttribute('aria-label') || canvas.getAttribute('title') || ''),
                in_viewport: inViewport(r),
                rect: { x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height) }
              });
            }
          }
          for (const frame of docRoot.querySelectorAll('iframe')) {
            if (!visible(frame)) continue;
            const r = frame.getBoundingClientRect();
            if (r.width < 80 || r.height < 80) continue;
            let crossOrigin = false;
            try { crossOrigin = Boolean(frame.src && !frame.src.startsWith('about:') && !frame.contentDocument); } catch (_) { crossOrigin = true; }
            visual_surfaces.push({
              kind: 'iframe',
              src: frame.src || null,
              title: clean(frame.getAttribute('title') || frame.getAttribute('aria-label') || ''),
              cross_origin: crossOrigin,
              in_viewport: inViewport(r),
              rect: { x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height) }
            });
          }
          for (const svgEl of docRoot.querySelectorAll('svg')) {
            if (!visible(svgEl)) continue;
            const r = svgEl.getBoundingClientRect();
            if (r.width >= 180 && r.height >= 140) {
              visual_surfaces.push({
                kind: 'svg',
                aria_label: clean(svgEl.getAttribute('aria-label') || svgEl.querySelector('title')?.textContent || ''),
                in_viewport: inViewport(r),
                rect: { x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height) }
              });
            }
          }
        } catch (_) {}
        if (visual_surfaces.length >= 12) break;
      }
      const visualHints = [];
      if (visual_surfaces.some(s => s.kind === 'canvas' || s.kind === 'svg')) {
        visualHints.push('Visual widget (<canvas>/SVG) detected — call browser_screenshot() to inspect it visually, and browser_click_at(x, y) in CSS viewport coordinates if you need to click inside it.');
      }
      if (visual_surfaces.some(s => s.kind === 'iframe' && s.cross_origin)) {
        visualHints.push('Cross-origin iframe detected — open its src URL directly with browser_open_and_read(src) when public, or inspect visually with browser_screenshot() + browser_click_at(x, y).');
      }
      const consentRefs = elements.filter(item => item.consent);
      const consentNode = consentRefs.length
        ? consentContainer(references[Number(consentRefs[0].ref.slice(2)) - 1].el)
        : document.querySelector('[class*="cookie"],[id*="cookie"],[class*="consent"],[id*="consent"],[class*="gdpr"],[id*="gdpr"]');
      const consent_banner = {
        detected: Boolean(consentNode || consentRefs.length),
        text: clean(consentNode?.innerText || consentNode?.textContent || '').slice(0, 320),
        accept: consentRefs.find(item => item.consent === 'accept')?.ref ?? null,
        reject: consentRefs.find(item => item.consent === 'reject')?.ref ?? null,
        manage: consentRefs.find(item => item.consent === 'manage')?.ref ?? null
      };
      const fullText = [...viewport, ...body].join(' ').slice(0, 10000);
      const gateText = (document.title + ' ' + fullText).toLowerCase();
      const requires_human_verification = gateText.includes('captcha') || gateText.includes('verify you are human') || gateText.includes('are you human') || gateText.includes('recaptcha') || gateText.includes('hcaptcha') || gateText.includes('turnstile') || gateText.includes('cloudflare') || gateText.includes('checking your browser') || gateText.includes('security check');
      const loginGate = fullText.length < 2000
        && /\b(sign in|log in|two-factor|2fa|one-time code|verification code|authenticator|passkey|enter your password)\b/i.test(fullText);
      const human_help = (requires_human_verification || loginGate) ? {
        needed: true,
        reason: requires_human_verification ? 'Human verification gate (CAPTCHA / bot check)' : 'Login / 2FA / one-time-code gate',
        hint: 'Call browser_request_human_help(reason, url), pause AI and let the user finish in this pane. Never solve or bypass a CAPTCHA.'
      } : null;
      const needs_live_browser = !requires_human_verification && fullText.length < 180;
      const scrollHeight = document.scrollingElement?.scrollHeight || 0;
      const pageOut = {
        url: location.href, title: document.title || location.href,
        scrollY, scrollHeight,
        viewportWidth: innerWidth, viewportHeight: innerHeight,
        devicePixelRatio: Number(window.devicePixelRatio || 1),
        at_bottom: (scrollY + innerHeight) >= (scrollHeight - 8),
        viewportText: visibleText,
        text: fullText, elements, consent_banner, human_help,
        doc_generation: docGeneration, snapshot_id: bindingSnapshot,
        ref_binding: { format: '@eN', doc_generation: docGeneration, snapshot_id: bindingSnapshot },
        needs_live_browser, requires_human_verification
      };
      if (visual_surfaces.length) {
        pageOut.visual_surfaces = visual_surfaces.slice(0, 12);
        if (visualHints.length) pageOut.visual_hint = visualHints.join(' ');
      }
      return pageOut;
    }

    function find(target, selector) {
      const accepts = el => enabled(el) && (!selector || el.matches(selector));
      const raw = clean(String(target || ''));
      const refMatch = /^(?:@e|@|#|e)?([1-9]\d*)$/i.exec(raw);
      if (refMatch) {
        const refNo = Number(refMatch[1]);
        const binding = references[refNo - 1];
        if (!binding || binding.generation !== docGeneration || binding.snapshot !== snapshotId) {
          throw new Error(
            `@e${refNo} is stale (doc_generation ${docGeneration}, snapshot_id ${snapshotId}, `
            + `last invalidation: ${lastInvalidation}). Re-read the page before acting.`
          );
        }
        if (!binding.el.isConnected || !accepts(binding.el)) {
          throw new Error(`@e${refNo} is no longer available. Re-read the page before acting.`);
        }
        return binding.el;
      }
      const name = raw.toLowerCase();
      const candidates = allElements(document).filter(accepts);
      const matches = candidates.map(el => ({ el, labels: labels(el).map(text => text.toLowerCase()) }));
      const exact = matches.find(item => item.labels.includes(name));
      if (exact) return exact.el;
      try {
        const selected = allElements(document).find(el => {
          try { return el.matches(raw) && accepts(el); } catch (_) { return false; }
        });
        if (selected) return selected;
      } catch (_) {
        // Visible text need not be a valid selector.
      }
      const partial = matches.find(item => item.labels.some(text => text.includes(name)))?.el;
      if (partial) return partial;
      if (!selector) {
        const all = allElements(document).filter(el => {
          if (!enabled(el)) return false;
          const txt = clean(el.innerText);
          return txt.length > 0 && txt.length <= 80 && txt.toLowerCase().includes(name);
        });
        all.sort((a, b) => {
          const aExact = clean(a.innerText).toLowerCase() === name ? 0 : 1;
          const bExact = clean(b.innerText).toLowerCase() === name ? 0 : 1;
          if (aExact !== bExact) return aExact - bExact;
          const ra = a.getBoundingClientRect(), rb = b.getBoundingClientRect();
          return (ra.width * ra.height) - (rb.width * rb.height);
        });
        if (all[0]) return all[0];
      }
      return null;
    }

    async function aim(el, label) {
      if (!el) throw new Error('No matching visible element on this page');
      el.scrollIntoView({ behavior: 'smooth', block: 'center', inline: 'nearest' });
      await waitForScroll(() => {
        const rect = el.getBoundingClientRect();
        return `${rect.x},${rect.y}`;
      });
      await pointAt(el.getBoundingClientRect(), label);
    }

    async function read() {
      const root = content();
      const heading = root?.querySelector('h1, h2, [role="heading"]');
      const rect = heading?.getBoundingClientRect();
      if (rect && inViewport(rect)) await pointAt(rect, 'Reading');
      else await moveTo(innerWidth * .55, innerHeight * .25, 'Reading');
      return extractPage();
    }

    async function scroll(direction, amount) {
      await moveTo(innerWidth * .77, innerHeight * .52, 'Scrolling');
      const delta = amount ?? Math.round(innerHeight * .8);
      const beforeY = window.scrollY;
      if (direction === 'top' || direction === 'bottom') {
        const bottom = document.scrollingElement?.scrollHeight || 0;
        window.scrollTo({ top: direction === 'top' ? 0 : bottom, behavior: 'smooth' });
      } else {
        window.scrollBy({ top: direction === 'up' ? -delta : delta, behavior: 'smooth' });
      }
      await waitForScroll(() => window.scrollY);
      if (window.scrollY === beforeY) {
        let best = null;
        let bestArea = 0;
        for (const el of document.querySelectorAll('*')) {
          if (!el.isConnected) continue;
          let overflowY;
          try { overflowY = getComputedStyle(el).overflowY; } catch (_) { continue; }
          if (overflowY !== 'auto' && overflowY !== 'scroll') continue;
          if (!(el.scrollHeight > el.clientHeight + 20)) continue;
          if (!visible(el)) continue;
          const rect = el.getBoundingClientRect();
          if (!inViewport(rect)) continue;
          const area = rect.width * rect.height;
          if (area > bestArea) { bestArea = area; best = el; }
        }
        if (best) {
          if (direction === 'top') {
            best.scrollTo({ top: 0, behavior: 'smooth' });
          } else if (direction === 'bottom') {
            best.scrollTo({ top: best.scrollHeight, behavior: 'smooth' });
          } else {
            best.scrollBy({ top: direction === 'up' ? -delta : delta, behavior: 'smooth' });
          }
          await waitForScroll(() => best.scrollTop);
        }
      }
      return extractPage();
    }

    async function click(target, defer = false) {
      const el = find(target);
      await aim(el, 'Clicking');
      ripple();
      // Let the ring paint before a link can navigate away (0 ms in fast mode).
      await cosmetic(85);
      const commit = () => {
        if (!enabled(el) || typeof el.click !== 'function') throw new Error('The click target is no longer available');
        const label = labelFor(el).slice(0, 160);
        const navigates = (el instanceof HTMLAnchorElement && Boolean(el.href))
          || ((el instanceof HTMLButtonElement || el instanceof HTMLInputElement)
            && el.type === 'submit' && Boolean(el.form));
        el.click();
        // Navigating clicks return immediately so the synchronous take()
        // result is not discarded by the unload; in-page clicks settle via
        // DOM mutation + resource-timing network idle, never a fixed sleep.
        return navigates ? { clicked: true, label } : { clicked: true, label, __settle: true };
      };
      if (!defer) {
        const result = commit();
        if (!result.__settle) return result;
        const { __settle, ...rest } = result;
        await settleAndObserve(SETTLE_BUDGET_MS);
        return { ...rest, page: extractPage() };
      }
      return commit;
    }

    async function clickAt(x, y, defer = false) {
      x = Math.max(0, Math.min(innerWidth - 1, x));
      y = Math.max(0, Math.min(innerHeight - 1, y));
      await moveTo(x, y, 'Clicking');
      ripple();
      await cosmetic(85);
      const commit = () => {
        let el = document.elementFromPoint(x, y);
        let cx = x, cy = y;
        if (el instanceof HTMLIFrameElement) {
          try {
            const fr = el.getBoundingClientRect();
            const fx = x - fr.left, fy = y - fr.top;
            const inner = el.contentDocument?.elementFromPoint(fx, fy);
            if (inner) { el = inner; cx = fx; cy = fy; }
          } catch (_) {}
        }
        if (!el) throw new Error('No element at click coordinates');
        const init = { bubbles: true, cancelable: true, clientX: cx, clientY: cy };
        el.dispatchEvent(new PointerEvent('pointerdown', init));
        el.dispatchEvent(new MouseEvent('mousedown', init));
        el.dispatchEvent(new PointerEvent('pointerup', init));
        el.dispatchEvent(new MouseEvent('mouseup', init));
        el.dispatchEvent(new MouseEvent('click', init));
        el.click?.();
        return { clicked: true, x, y, label: labelFor(el), __settle: true };
      };
      if (!defer) {
        const result = commit();
        if (!result.__settle) return result;
        const { __settle, ...rest } = result;
        await settleAndObserve(SETTLE_BUDGET_MS);
        return { ...rest, page: extractPage() };
      }
      return commit;
    }

    async function type(target, value, submit, defer = false) {
      const el = find(target, textInput);
      await aim(el, 'Typing');
      const commit = () => {
        if (!enabled(el) || el.readOnly) throw new Error('The input is no longer editable');
        const label = labelFor(el).slice(0, 160);
        const prototype = el instanceof HTMLTextAreaElement ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
        el.focus({ preventScroll: true });
        Object.getOwnPropertyDescriptor(prototype, 'value').set.call(el, value);
        el.dispatchEvent(new InputEvent('input', { bubbles: true, composed: true, data: value, inputType: 'insertText' }));
        const lastKey = value.length ? value[value.length - 1] : 'Unidentified';
        el.dispatchEvent(new KeyboardEvent('keydown', { key: lastKey, bubbles: true, composed: true }));
        el.dispatchEvent(new KeyboardEvent('keyup', { key: lastKey, bubbles: true, composed: true }));
        el.dispatchEvent(new Event('change', { bubbles: true }));
        if (submit) {
          const enter = { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true, composed: true };
          const shouldSubmit = el.dispatchEvent(new KeyboardEvent('keydown', enter));
          el.dispatchEvent(new KeyboardEvent('keyup', enter));
          if (shouldSubmit) el.form?.requestSubmit();
        }
        // Submitting forms may navigate away; return immediately so the
        // synchronous take() result survives. Plain typing uses the same
        // event-driven settlement helper as in-page clicks.
        return submit ? { typed: true, label } : { typed: true, label, __settle: true };
      };
      if (!defer) {
        const result = commit();
        if (!result.__settle) return result;
        const { __settle, ...rest } = result;
        await settleAndObserve(SETTLE_BUDGET_MS);
        return { ...rest, page: extractPage() };
      }
      return commit;
    }

    async function wait(seconds) {
      const secs = Math.max(1, Math.min(20, Math.floor(Number(seconds) || 1)));
      await moveTo(innerWidth * .55, innerHeight * .25, `Waiting… ${secs}s`);
      await delay(secs * 1000);
      return extractPage();
    }

    async function highlight(phrase) {
      const escaped = phrase.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
      const pattern = new RegExp(escaped.replace(/\s+/g, '\\s+'), 'iu');
      for (const node of textNodes(content())) {
        const match = pattern.exec(node.data);
        if (!match) continue;
        const range = document.createRange();
        range.setStart(node, match.index);
        range.setEnd(node, match.index + match[0].length);
        node.parentElement.scrollIntoView({ behavior: 'smooth', block: 'center' });
        await waitForScroll(() => {
          const rect = range.getBoundingClientRect();
          return `${rect.x},${rect.y}`;
        });
        await pointAt(range.getBoundingClientRect(), 'Highlighting');
        if (!node.isConnected || pattern.exec(node.data)?.index !== match.index) {
          throw new Error('The matching passage changed before it could be highlighted');
        }
        const mark = document.createElement('mark');
        styles(mark, {
          background: 'rgba(185, 130, 246, 0.28)', outline: '1px solid #B982F6',
          borderRadius: '2px', color: 'inherit'
        });
        range.surroundContents(mark);
        return { highlighted: true, text: clean(match[0]) };
      }
      throw new Error('The phrase was not found in the visible article text');
    }

    async function select(target, optionValue, defer = false) {
      const el = find(target, 'select') || find(target);
      if (!el) throw new Error('No matching select element on this page');
      await aim(el, 'Selecting');
      const commit = () => {
        if (!enabled(el)) throw new Error('The select control is no longer available');
        const label = labelFor(el).slice(0, 160);
        const wanted = clean(String(optionValue ?? ''));
        const wantedLower = wanted.toLowerCase();
        if (el instanceof HTMLSelectElement) {
          const opts = Array.from(el.options);
          const match = opts.find(o => o.value === wanted || clean(o.text) === wanted)
            || opts.find(o => o.value.toLowerCase() === wantedLower || clean(o.text).toLowerCase() === wantedLower)
            || opts.find(o => clean(o.text).toLowerCase().includes(wantedLower) || o.value.toLowerCase().includes(wantedLower));
          if (!match) {
            const available = opts.slice(0, 12).map(o => clean(o.text || o.value)).join(', ');
            throw new Error(`Option '${wanted}' not found in '${label}'. Available: ${available}`);
          }
          el.focus({ preventScroll: true });
          el.value = match.value;
          el.dispatchEvent(new Event('input', { bubbles: true, composed: true }));
          el.dispatchEvent(new Event('change', { bubbles: true, composed: true }));
          return { selected: true, label, value: match.value, text: clean(match.text), __settle: true };
        }
        el.click();
        return { selected: true, label, value: wanted, text: wanted, __settle: true };
      };
      if (!defer) {
        const result = commit();
        if (!result.__settle) return result;
        const { __settle, ...rest } = result;
        await settleAndObserve(SETTLE_BUDGET_MS);
        return { ...rest, page: extractPage() };
      }
      return commit;
    }

    async function pressKey(key, defer = false) {
      const k = String(key || '').trim();
      if (!k) throw new Error('Expected a non-empty key name');
      const commit = () => {
        const targetEl = (document.activeElement && document.activeElement !== document.body)
          ? document.activeElement
          : document.body;
        const init = { key: k, code: k.length === 1 ? 'Key' + k.toUpperCase() : k, bubbles: true, cancelable: true, composed: true };
        const shouldDefault = targetEl.dispatchEvent(new KeyboardEvent('keydown', init));
        if (k.length === 1 || k === 'Enter') {
          targetEl.dispatchEvent(new KeyboardEvent('keypress', init));
        }
        targetEl.dispatchEvent(new KeyboardEvent('keyup', init));
        if (k === 'Enter' && shouldDefault && (targetEl instanceof HTMLInputElement || targetEl instanceof HTMLTextAreaElement)) {
          targetEl.form?.requestSubmit();
        } else if (k === 'Escape' && shouldDefault) {
          const openDialog = document.querySelector('dialog[open]');
          if (openDialog && typeof openDialog.close === 'function') openDialog.close();
        }
        return { pressed: true, key: k, __settle: true };
      };
      if (!defer) {
        const result = commit();
        if (!result.__settle) return result;
        const { __settle, ...rest } = result;
        await settleAndObserve(SETTLE_BUDGET_MS);
        return { ...rest, page: extractPage() };
      }
      return commit;
    }

    async function goBack(defer = false) {
      const commit = () => {
        window.history.back();
        return { backed: true };
      };
      if (!defer) return commit();
      return commit;
    }

    const actions = { read, scroll, click, clickAt, type, select, pressKey, goBack, highlight, wait };
    const results = new Map();
    function failure(error) {
      return { state: 'error', error: String(error?.message || error) };
    }
    function start(id, action, args) {
      if (!Object.hasOwn(actions, action)) return false;
      results.set(id, { state: 'pending' });
      const actionArgs = ['click', 'type', 'clickAt', 'select', 'pressKey', 'goBack'].includes(action) ? [...args, true] : args;
      Promise.resolve().then(() => actions[action](...actionArgs)).then(
        value => results.set(id, { state: 'done', value }),
        error => results.set(id, failure(error))
      );
      setTimeout(() => results.delete(id), 30000);
      return true;
    }
    function take(id) {
      const result = results.get(id);
      if (!result || result.state === 'pending' || result.state === 'settling') {
        // The async settlement promise flips this entry to done; take()
        // itself must stay synchronous for ExecuteScript polling.
        return result && result.state === 'settling' ? { state: 'pending' } : result;
      }
      results.delete(id);
      try {
        if (typeof result.value === 'function') {
          const value = result.value();
          // Deferred SPA commits use the same mutation + resource-timing
          // settlement helper; fast-cursor mode resolves on the next tick.
          if (value && value.__settle) {
            const { __settle, ...rest } = value;
            results.set(id, { state: 'settling' });
            settleAndObserve(SETTLE_BUDGET_MS).then(
              () => {
                if (results.get(id)?.state === 'settling') {
                  results.set(id, { state: 'done', value: { ...rest, page: extractPage() } });
                }
              },
              error => results.set(id, failure(error))
            );
            return { state: 'pending' };
          }
          result.value = value;
        }
        return result;
      } catch (error) {
        return failure(error);
      }
    }
    return {
      moveTo, extractPage, scroll, click, clickAt, type, select, pressKey, goBack, highlight, wait, start, take,
      invalidateRefs, settleAndObserve,
      docGeneration: () => docGeneration, snapshotId: () => snapshotId
    };
  })();
}
"###;
