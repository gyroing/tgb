use servo::WebView;

pub fn js_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

/// Non-destructive page bridge:
/// - ZERO color/background modifications (preserves 100% original site colors)
/// - Blocks unsolicited popup tabs (`window.open` no longer spawns spurious tabs!)
/// - Mobile-ready viewport meta + responsive media max-width + strong cosmetic AdBlocker
pub fn install_page_bridge(webview: &WebView, mobile_ua: bool, txt_mode: bool, tui_widgets: bool, cols: usize, view_rows: usize) {
    let txt_flag = if txt_mode { "true" } else { "false" };
    let tui_flag = if tui_widgets { "true" } else { "false" };
    let t_cols = cols.max(10);
    let t_rows = view_rows.max(4);
    let ua_str = if mobile_ua {
        "Mozilla/5.0 (Linux; Android 14; Mobile) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Mobile Safari/537.36"
    } else {
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
    };
    let js = format!(
        r#"(() => {{
            try {{
                Object.defineProperty(navigator, 'userAgent', {{ get: () => '{ua_str}', configurable: true }});
                Object.defineProperty(navigator, 'maxTouchPoints', {{ get: () => 5, configurable: true }});
            }} catch (_) {{}}

            if (document.head && !document.querySelector('meta[name="viewport"]')) {{
                const mv = document.createElement('meta');
                mv.name = 'viewport';
                mv.content = 'width=device-width, initial-scale=1.0';
                document.head.appendChild(mv);
            }}

            if (!document.getElementById('__tgb_adblock_fit') && document.head) {{
                const st = document.createElement('style');
                st.id = '__tgb_adblock_fit';
                st.textContent = `
                  html, body {{ max-width: 100vw !important; overflow-x: hidden !important; box-sizing: border-box !important; }}
                  img, video, picture, canvas {{ max-width: 100% !important; height: auto !important; }}
                  iframe {{ max-width: 100% !important; }}
                  ins.adsbygoogle, [id^="google_ads"], [id*="div-gpt-ad"], [class*="adsbygoogle"],
                  [class*="ad-banner"], [class*="ad_banner"], [class*="ad-container"], [class*="ad-slot"],
                  [class*="sponsored-"], [data-ad], [data-ad-slot], [aria-label*="advertisement" i],
                  iframe[src*="doubleclick"], iframe[src*="googlesyndication"], iframe[src*="taboola"],
                  iframe[src*="outbrain"], iframe[src*="yektanet"], iframe[src*="sabavision"],
                  iframe[src*="mediaad"], iframe[src*="kaprila"], iframe[src*="tapsell"],
                  [id*="yektanet"], [class*="yektanet"], [id*="sabavision"], [class*="sabavision"],
                  [id*="mediaad"], [class*="mediaad"], [id*="taboola"], [class*="taboola"], [class*="outbrain"] {{
                    display: none !important; visibility: hidden !important; height: 0 !important; width: 0 !important;
                  }}
                `;
                document.head.appendChild(st);
            }}

            // Shim HTMLMediaElement.canPlayType so sites expose <video>/<source> instead of "browser not supported"
            try {{
                if (typeof HTMLMediaElement !== 'undefined' && !HTMLMediaElement.prototype.__tgb_patched) {{
                    HTMLMediaElement.prototype.__tgb_patched = true;
                    const origCanPlay = HTMLMediaElement.prototype.canPlayType;
                    HTMLMediaElement.prototype.canPlayType = function(type) {{
                        const t = String(type || '').toLowerCase();
                        if (/mp4|webm|mpegurl|hls|ogg|avc1|h264|vp8|vp9/.test(t)) return 'probably';
                        return origCanPlay ? origCanPlay.call(this, type) : '';
                    }};
                }}
            }} catch (_) {{}}

            // Sync text-overlay mode flag IMMEDIATELY on page load so Servo NEVER flashes pixel text first!
            window.__tgb_txt_active = {txt_flag};
            window.__tgb_tui_active = {tui_flag};
            function applyTxtStylesNow() {{
                const root = document.head || document.documentElement;
                if (!root) return;
                if (!window.__tgb_txt_active) {{
                    for (const id of ['__tgb_txt_style', '__tgb_txt_metrics', '__tgb_tui_style']) {{
                        const s = document.getElementById(id);
                        if (s) s.remove();
                    }}
                    return;
                }}
                const vw = Math.max(1, window.innerWidth || document.documentElement.clientWidth || 390);
                const vh = Math.max(1, window.innerHeight || document.documentElement.clientHeight || 640);
                const fontPx = Math.max(4.6, Math.min(20, (vw / {t_cols}) / 0.48)).toFixed(2);
                const linePx = Math.max(5.6, Math.min(26, (vh / {t_rows}) * 1.08)).toFixed(2);
                const gridKey = `{t_cols}x{t_rows}_${{Math.round(vw)}}x${{Math.round(vh)}}`;
                let tm = document.getElementById('__tgb_txt_metrics');
                if (!tm) {{
                    tm = document.createElement('style');
                    tm.id = '__tgb_txt_metrics';
                    root.appendChild(tm);
                }}
                if (tm.getAttribute('data-g') !== gridKey) {{
                    tm.setAttribute('data-g', gridKey);
                    tm.textContent = `
                      html:not(#_a):not(#_b):not(#_c) body,
                      html:not(#_a):not(#_b):not(#_c) p,
                      html:not(#_a):not(#_b):not(#_c) div,
                      html:not(#_a):not(#_b):not(#_c) span,
                      html:not(#_a):not(#_b):not(#_c) a,
                      html:not(#_a):not(#_b):not(#_c) li,
                      html:not(#_a):not(#_b):not(#_c) td,
                      html:not(#_a):not(#_b):not(#_c) th,
                      html:not(#_a):not(#_b):not(#_c) h1,
                      html:not(#_a):not(#_b):not(#_c) h2,
                      html:not(#_a):not(#_b):not(#_c) h3,
                      html:not(#_a):not(#_b):not(#_c) h4,
                      html:not(#_a):not(#_b):not(#_c) h5,
                      html:not(#_a):not(#_b):not(#_c) h6,
                      html:not(#_a):not(#_b):not(#_c) article,
                      html:not(#_a):not(#_b):not(#_c) section,
                      html:not(#_a):not(#_b):not(#_c) blockquote,
                      html:not(#_a):not(#_b):not(#_c) figcaption,
                      html:not(#_a):not(#_b):not(#_c) dd,
                      html:not(#_a):not(#_b):not(#_c) dt,
                      html:not(#_a):not(#_b):not(#_c) pre,
                      html:not(#_a):not(#_b):not(#_c) code,
                      html:not(#_a):not(#_b):not(#_c) label,
                      html:not(#_a):not(#_b):not(#_c) strong,
                      html:not(#_a):not(#_b):not(#_c) b,
                      html:not(#_a):not(#_b):not(#_c) em,
                      html:not(#_a):not(#_b):not(#_c) small,
                      html:not(#_a):not(#_b):not(#_c) time {{
                        font-size: ${{fontPx}}px !important;
                        line-height: ${{linePx}}px !important;
                      }}
                    `;
                }}
                let ts = document.getElementById('__tgb_txt_style');
                if (!ts) {{
                    ts = document.createElement('style');
                    ts.id = '__tgb_txt_style';
                    ts.textContent = `
                      html:not(#_a):not(#_b):not(#_c) *,
                      html:not(#_a):not(#_b):not(#_c) *::before,
                      html:not(#_a):not(#_b):not(#_c) *::after,
                      html:not(#_a):not(#_b):not(#_c) ::placeholder {{
                        color: transparent !important;
                        -webkit-text-fill-color: transparent !important;
                        -webkit-text-stroke-color: transparent !important;
                        text-shadow: none !important;
                        text-decoration: none !important;
                        text-decoration-color: transparent !important;
                        caret-color: transparent !important;
                      }}
                      html:not(#_a):not(#_b):not(#_c) ul,
                      html:not(#_a):not(#_b):not(#_c) ol,
                      html:not(#_a):not(#_b):not(#_c) li {{
                        list-style-type: none !important;
                        list-style-image: none !important;
                      }}
                    `;
                    root.appendChild(ts);
                }}
                let tw = document.getElementById('__tgb_tui_style');
                if (window.__tgb_tui_active) {{
                    if (!tw) {{
                        tw = document.createElement('style');
                        tw.id = '__tgb_tui_style';
                        tw.textContent = `
                          html:not(#_a):not(#_b):not(#_c) [data-tgb-w="1"] {{
                            border-color: transparent !important;
                            box-shadow: none !important;
                            outline: none !important;
                            background-image: none !important;
                          }}
                          html:not(#_a):not(#_b):not(#_c) hr,
                          html:not(#_a):not(#_b):not(#_c) [role="separator"] {{
                            border-color: transparent !important;
                            background: transparent !important;
                          }}
                        `;
                        root.appendChild(tw);
                    }}
                }} else if (tw) {{
                    tw.remove();
                }}
            }}
            applyTxtStylesNow();
            if (!window.__tgb_dcl_hook) {{
                window.__tgb_dcl_hook = true;
                document.addEventListener('DOMContentLoaded', applyTxtStylesNow);
            }}

            for (const v of document.querySelectorAll('video')) {{
                v.playsInline = true;
                if (!v.preload || v.preload === 'none') v.preload = 'metadata';
            }}

            if (!window.__tgb_bridge_installed) {{
                window.__tgb_bridge_installed = true;
                window.__tgb_queue = [];
                window.alert = (msg) => {{
                    window.__tgb_queue.push('DIALOG|ALERT|' + String(msg || '').replace(/[\r\n|]/g, ' '));
                }};
                window.confirm = (msg) => {{
                    window.__tgb_queue.push('DIALOG|CONFIRM|' + String(msg || '').replace(/[\r\n|]/g, ' '));
                    return true;
                }};
                window.prompt = (msg, defVal) => {{
                    window.__tgb_queue.push('DIALOG|PROMPT|' + String(msg || '').replace(/[\r\n|]/g, ' ') + '|' + String(defVal || '').replace(/[\r\n|]/g, ' '));
                    return defVal || '';
                }};
                // Block unsolicited popup tabs (zero spurious tabs!)
                window.open = () => null;
            }}
        }})()"#
    );
    webview.evaluate_javascript(js, |_| {});
}

pub fn smart_scroll_js(dy: i32, dx: i32) -> String {
    format!(
        r#"(() => {{
            const se = document.scrollingElement || document.documentElement || document.body;
            if (se && (se.scrollHeight > window.innerHeight + 4 || se.scrollWidth > window.innerWidth + 4)) {{
                window.scrollBy({dx}, {dy});
                return;
            }}
            let best = null;
            let bestArea = 0;
            for (const el of document.querySelectorAll('main, section, div, article')) {{
                const st = getComputedStyle(el);
                if ((st.overflowY === 'auto' || st.overflowY === 'scroll') && el.scrollHeight > el.clientHeight + 8) {{
                    const area = el.clientWidth * el.clientHeight;
                    if (area > bestArea) {{ bestArea = area; best = el; }}
                }}
            }}
            if (best) {{ best.scrollTop += {dy}; best.scrollLeft += {dx}; }}
            else {{ window.scrollBy({dx}, {dy}); }}
        }})()"#
    )
}

pub fn smart_scroll_edge_js(to_bottom: bool) -> String {
    let dir = if to_bottom { "true" } else { "false" };
    format!(
        r#"(() => {{
            const toBottom = {dir};
            const se = document.scrollingElement || document.documentElement || document.body;
            if (se && se.scrollHeight > window.innerHeight + 4) {{
                window.scrollTo(0, toBottom ? se.scrollHeight : 0);
                return;
            }}
            let best = null;
            let bestArea = 0;
            for (const el of document.querySelectorAll('main, section, div, article')) {{
                const st = getComputedStyle(el);
                if ((st.overflowY === 'auto' || st.overflowY === 'scroll') && el.scrollHeight > el.clientHeight + 8) {{
                    const area = el.clientWidth * el.clientHeight;
                    if (area > bestArea) {{ bestArea = area; best = el; }}
                }}
            }}
            if (best) {{ best.scrollTop = toBottom ? best.scrollHeight : 0; }}
            else {{ window.scrollTo(0, toBottom ? document.body.scrollHeight : 0); }}
        }})()"#
    )
}

/// True Browser Multi-Layer Hit-Testing & Realistic Event Dispatch (v6.1):
/// - Uses `elementsFromPoint` to pierce transparent backdrops and overlays.
/// - Descends recursively into open `shadowRoot`s AND same-origin `iframe.contentDocument`s
///   with exact local coordinate translation `(x - rect.left, y - rect.top)`.
/// - Dispatches the full browser event sequence (`pointerover -> mouseover -> pointerenter ->
///   mouseenter -> pointerdown -> mousedown -> focus -> pointerup -> mouseup -> click`)
///   with `pointerId: 1, isPrimary: true, detail: 1` from the target window's own constructors
///   so cookie consent dialogs (OneTrust/Cookiebot/Didomi/Usercentrics), React, and Vue respond reliably!
pub fn build_deep_click_js(px: usize, py: usize) -> String {
    format!(
        r#"(() => {{
            function isInteractive(el, win) {{
                if (!el || el.nodeType !== 1) return false;
                const tag = el.tagName;
                if (tag === 'A' && el.hasAttribute('href')) return true;
                if (tag === 'BUTTON' || tag === 'INPUT' || tag === 'TEXTAREA' || tag === 'SELECT' || tag === 'LABEL' || tag === 'SUMMARY' || tag === 'VIDEO' || tag === 'OPTION') return true;
                const role = (el.getAttribute('role') || '').toLowerCase();
                if (role === 'button' || role === 'link' || role === 'tab' || role === 'menuitem' || role === 'checkbox' || role === 'radio' || role === 'switch' || role === 'option' || role === 'combobox' || role === 'textbox' || role === 'searchbox') return true;
                if (el.hasAttribute('onclick') || el.hasAttribute('jsaction') || el.hasAttribute('ng-click') || el.hasAttribute('@click') || (el.hasAttribute('tabindex') && el.getAttribute('tabindex') !== '-1')) return true;
                const lbl = ((el.getAttribute('aria-label') || '') + ' ' + (el.getAttribute('title') || '') + ' ' + String(el.className || '')).toLowerCase();
                if (/close|dismiss|accept|agree|consent|reject|decline/.test(lbl) && tag !== 'DIV' && tag !== 'SECTION') return true;
                try {{
                    const cs = win.getComputedStyle(el);
                    if (cs.cursor === 'pointer' && tag !== 'BODY' && tag !== 'HTML') return true;
                }} catch (_) {{}}
                return false;
            }}

            function findInnermostInteractive(raw, doc, win) {{
                let p = raw;
                while (p && p !== doc.body && p !== doc.documentElement) {{
                    if (isInteractive(p, win)) return p;
                    const parent = p.parentElement;
                    if (parent) {{
                        p = parent;
                    }} else {{
                        const root = p.getRootNode ? p.getRootNode() : null;
                        p = (root && root.host) ? root.host : null;
                    }}
                }}
                return null;
            }}

            function isOpaqueLayer(el, win) {{
                if (!el || el.nodeType !== 1) return false;
                if (el.tagName === 'BODY' || el.tagName === 'HTML') return false;
                try {{
                    const cs = win.getComputedStyle(el);
                    if (cs.backgroundImage && cs.backgroundImage.includes('url(')) return true;
                    const m = (cs.backgroundColor || '').match(/[\d.]+/g);
                    if (m && m.length >= 3) {{
                        const a = m.length >= 4 ? parseFloat(m[3]) : 1;
                        if (a > 0.78) return true;
                    }}
                }} catch (_) {{}}
                return false;
            }}

            function resolveHit(root, doc, win, x, y, depth) {{
                if (depth > 8 || !root) return null;
                let list = [];
                try {{
                    if (typeof root.elementsFromPoint === 'function') {{
                        list = Array.from(root.elementsFromPoint(x, y) || []);
                    }} else if (typeof root.elementFromPoint === 'function') {{
                        const one = root.elementFromPoint(x, y);
                        if (one) list = [one];
                    }}
                }} catch (_) {{}}
                if (!list.length) return null;

                let fallbackRaw = null;
                for (let i = 0; i < list.length && i < 12; i++) {{
                    const el = list[i];
                    if (!el || el.nodeType !== 1) continue;
                    if (el.id === '__tgb_media_lightbox') continue;

                    // 1. Descend into open Shadow DOM
                    if (el.shadowRoot) {{
                        const inner = resolveHit(el.shadowRoot, doc, win, x, y, depth + 1);
                        if (inner && inner.hitEl) return inner;
                        if (!fallbackRaw && inner && inner.rawEl) fallbackRaw = inner;
                    }}

                    // 2. Descend into same-origin <iframe> with local coordinates
                    if (el.tagName === 'IFRAME') {{
                        try {{
                            const idoc = el.contentDocument;
                            const iwin = el.contentWindow;
                            if (idoc && iwin && idoc.body) {{
                                const ir = el.getBoundingClientRect();
                                const lx = x - ir.left;
                                const ly = y - ir.top;
                                if (lx >= 0 && ly >= 0 && lx <= ir.width && ly <= ir.height) {{
                                    const inner = resolveHit(idoc, idoc, iwin, lx, ly, depth + 1);
                                    if (inner) return inner;
                                }}
                            }} else {{
                                // Cross-origin iframe at point
                                return {{ rawEl: el, hitEl: el, doc, win, cx: x, cy: y, isIframeCrossOrigin: true }};
                            }}
                        }} catch (_) {{
                            return {{ rawEl: el, hitEl: el, doc, win, cx: x, cy: y, isIframeCrossOrigin: true }};
                        }}
                    }}

                    const hit = findInnermostInteractive(el, doc, win);
                    if (hit) {{
                        return {{ rawEl: el, hitEl: hit, doc, win, cx: x, cy: y, isIframeCrossOrigin: false }};
                    }}
                    if (!fallbackRaw) {{
                        fallbackRaw = {{ rawEl: el, hitEl: null, doc, win, cx: x, cy: y, isIframeCrossOrigin: false }};
                    }}
                    // Stop piercing once we hit a solid opaque panel/modal surface (do not click through a dialog onto the page behind it!)
                    if (isOpaqueLayer(el, win)) break;
                }}
                return fallbackRaw;
            }}

            let res = resolveHit(document, document, window, {0}, {1}, 0);
            if (!res || !res.hitEl) {{
                const probes = [[{0}-5,{1}], [{0}+5,{1}], [{0},{1}-5], [{0},{1}+5], [{0}-9,{1}], [{0}+9,{1}]];
                for (const [qx, qy] of probes) {{
                    const cand = resolveHit(document, document, window, qx, qy, 0);
                    if (cand && cand.hitEl) {{ res = cand; break; }}
                }}
            }}
            if (!res) return 'NOHIT';
            const rawEl = res.rawEl;
            const hitEl = res.hitEl || res.rawEl;
            if (!hitEl) return 'NOHIT';

            const targetDoc = res.doc || document;
            const targetWin = res.win || window;
            const cx = res.cx;
            const cy = res.cy;

            if (res.isIframeCrossOrigin) {{
                try {{ hitEl.focus(); }} catch (_) {{}}
                return 'NAV';
            }}

            // Video click: try native play; if Servo cannot decode (readyState===0 or error), hand off stream URL to FFmpeg player!
            const vid = hitEl.tagName === 'VIDEO' ? hitEl : (hitEl.closest ? hitEl.closest('video') : null);
            if (vid) {{
                vid.playsInline = true;
                vid.controls = true;
                const srcEl = vid.querySelector('source[src]');
                const vUrl = vid.currentSrc || vid.src || (srcEl ? srcEl.src : '') || '';
                if (vid.readyState >= 2 && !vid.error) {{
                    if (vid.paused) vid.play().catch(() => {{ vid.muted = true; vid.play().catch(() => {{}}); }});
                    else vid.pause();
                    return 'VIDEO_INLINE';
                }} else if (vUrl && !vUrl.startsWith('blob:')) {{
                    return 'VIDEO_EXT:' + vUrl;
                }} else {{
                    return 'VIDEO_EXT:PAGE:' + window.location.href;
                }}
            }}

            const protoA = hitEl.tagName === 'A' && /^(mailto|tel):/i.test(hitEl.getAttribute('href') || '') ? hitEl : null;
            if (protoA) return 'PROTO:' + protoA.getAttribute('href');

            const fileInp = hitEl.tagName === 'INPUT' && (hitEl.type || '').toLowerCase() === 'file' ? hitEl : null;
            if (fileInp) {{ window.__tgb_file_input = fileInp; return 'UPLOAD'; }}

            const PE = targetWin.PointerEvent || window.PointerEvent;
            const ME = targetWin.MouseEvent || window.MouseEvent;
            const baseOpts = {{
                bubbles: true, cancelable: true, composed: true, view: targetWin,
                clientX: cx, clientY: cy, screenX: cx, screenY: cy,
                button: 0, buttons: 1, detail: 1
            }};
            const pDownOpts = Object.assign({{ pointerId: 1, isPrimary: true, pointerType: 'mouse', width: 1, height: 1, pressure: 0.5 }}, baseOpts);
            const pUpOpts = Object.assign({{ pointerId: 1, isPrimary: true, pointerType: 'mouse', width: 1, height: 1, pressure: 0 }}, baseOpts, {{ buttons: 0 }});
            const mUpOpts = Object.assign({{}}, baseOpts, {{ buttons: 0 }});

            const dispatchOn = rawEl || hitEl;

            // 1. Hover + Press phase
            try {{ dispatchOn.dispatchEvent(new PE('pointerover', pUpOpts)); }} catch(_) {{}}
            try {{ dispatchOn.dispatchEvent(new ME('mouseover', mUpOpts)); }} catch(_) {{}}
            try {{ dispatchOn.dispatchEvent(new PE('pointerenter', Object.assign({{}}, pUpOpts, {{ bubbles: false }}))); }} catch(_) {{}}
            try {{ dispatchOn.dispatchEvent(new ME('mouseenter', Object.assign({{}}, mUpOpts, {{ bubbles: false }}))); }} catch(_) {{}}
            try {{ dispatchOn.dispatchEvent(new PE('pointerdown', pDownOpts)); }} catch(_) {{}}
            try {{ dispatchOn.dispatchEvent(new ME('mousedown', baseOpts)); }} catch(_) {{}}

            const isTextInp = (hitEl.tagName === 'TEXTAREA') || hitEl.isContentEditable
                || (hitEl.tagName === 'INPUT' && !['checkbox','radio','submit','button','file','reset'].includes((hitEl.type || 'text').toLowerCase()));
            if (isTextInp) {{
                try {{ hitEl.focus(); }} catch(_) {{}}
                try {{ dispatchOn.dispatchEvent(new PE('pointerup', pUpOpts)); }} catch(_) {{}}
                try {{ dispatchOn.dispatchEvent(new ME('mouseup', mUpOpts)); }} catch(_) {{}}
                try {{ dispatchOn.dispatchEvent(new ME('click', mUpOpts)); }} catch(_) {{}}
                return 'INPUT';
            }}

            // 2. Focus interactive control before release (required by many CMP & ARIA dialogs)
            try {{ if (typeof hitEl.focus === 'function') hitEl.focus({{ preventScroll: true }}); }} catch(_) {{}}

            // 3. Release phase
            try {{ dispatchOn.dispatchEvent(new PE('pointerup', pUpOpts)); }} catch(_) {{}}
            try {{ dispatchOn.dispatchEvent(new ME('mouseup', mUpOpts)); }} catch(_) {{}}

            // 4. Native toggle/label/summary controls: use native `.click()` so checkbox/radio/details state updates cleanly
            const inpType = hitEl.tagName === 'INPUT' ? (hitEl.type || 'text').toLowerCase() : '';
            if ((hitEl.tagName === 'INPUT' && (inpType === 'checkbox' || inpType === 'radio')) || hitEl.tagName === 'LABEL' || hitEl.tagName === 'SUMMARY') {{
                try {{ hitEl.click(); }} catch(_) {{}}
                return 'NAV';
            }}

            // 5. Links (`<a href>`): dispatch bubbling click with exact coordinates; follow href only if not prevented
            if (hitEl.tagName === 'A' && hitEl.href) {{
                const rawHref = (hitEl.getAttribute('href') || '').trim();
                const clickEv = new ME('click', mUpOpts);
                const notCanceled = dispatchOn.dispatchEvent(clickEv);
                if (notCanceled && rawHref && !rawHref.startsWith('#') && !rawHref.toLowerCase().startsWith('javascript:')) {{
                    if (targetWin === window) return 'NAVURL:' + hitEl.href;
                    try {{ targetWin.location.assign(hitEl.href); }} catch(_) {{}}
                }}
                return 'NAV';
            }}

            // 6. Buttons, React/Vue controls, Cookie Consent Accept/Reject buttons:
            //    Dispatch a single full-coordinate bubbling+composed MouseEvent('click') on `dispatchOn`
            //    so listeners on inner spans, the button, React root, or document all receive real coordinates without double-firing!
            const clickEv = new ME('click', mUpOpts);
            const notCanceled = dispatchOn.dispatchEvent(clickEv);

            // If this is a form submit button and its JS handler did not cancel default, submit the form natively
            if (notCanceled && ((hitEl.tagName === 'BUTTON' && (hitEl.type || 'submit').toLowerCase() === 'submit') || (hitEl.tagName === 'INPUT' && inpType === 'submit'))) {{
                if (hitEl.form) {{
                    try {{
                        if (typeof hitEl.form.requestSubmit === 'function') hitEl.form.requestSubmit(hitEl);
                        else hitEl.form.submit();
                    }} catch(_) {{}}
                }}
            }}

            // 7. Gentle fallback ONLY for stubborn close/dismiss X buttons on floating ad banners (never interferes with Accept/Consent saving!)
            const hint = ((hitEl.getAttribute && (hitEl.getAttribute('aria-label') || hitEl.getAttribute('title') || '')) + ' ' + String(hitEl.className || '') + ' ' + (hitEl.textContent || '')).toLowerCase();
            if (/^\s*(×|✕|✖|x)\s*$|close|dismiss|بستن/.test(hint) && !/accept|agree|allow|consent|تایید|قبول|پذیرش|موافقم/.test(hint)) {{
                let p = hitEl;
                while (p && p !== targetDoc.body) {{
                    let st = null;
                    try {{ st = targetWin.getComputedStyle(p); }} catch(_) {{}}
                    if (st && (st.position === 'fixed' || st.position === 'sticky' || p.getAttribute('role') === 'dialog' || /banner|modal|popup|overlay|notice/i.test(String(p.className || p.id || '')))) {{
                        const targetBanner = p;
                        setTimeout(() => {{
                            try {{
                                if (targetBanner && targetBanner.isConnected && targetWin.getComputedStyle(targetBanner).display !== 'none') {{
                                    targetBanner.style.setProperty('display', 'none', 'important');
                                }}
                            }} catch(_) {{}}
                        }}, 160);
                        break;
                    }}
                    p = p.parentElement;
                }}
            }}
            return 'NAV';
        }})()"#,
        px, py
    )
}

pub fn build_video_find_js() -> String {
    r#"(() => {
        // 1. Try direct progressive video URL first
        let hasBlobVideo = false;
        for (const v of document.querySelectorAll('video')) {
            const s = v.querySelector('source[src]');
            const u = v.currentSrc || v.src || (s ? s.src : '') || '';
            if (u && !u.startsWith('blob:')) return u;
            hasBlobVideo = true;
        }
        // 2. YouTube in-page progressive stream (if available without yt-dlp)
        try {
            const pr = window.ytInitialPlayerResponse;
            if (pr && pr.streamingData && Array.isArray(pr.streamingData.formats)) {
                for (const f of pr.streamingData.formats) {
                    if (f && f.url) return f.url;
                }
            }
        } catch (_) {}
        const og = document.querySelector('meta[property="og:video"], meta[property="og:video:url"], meta[property="og:video:secure_url"]');
        if (og && og.content && !/youtube\.com\/embed/i.test(og.content)) return og.content;
        for (const a of document.querySelectorAll('a[href]')) {
            if (/\.(mp4|webm|m3u8|mkv)(\?|$)/i.test(a.href)) return a.href;
        }
        // 3. YouTube / Aparat / Vimeo / Twitch / blob: MSE video -> resolve via yt-dlp in Rust
        const href = window.location.href || '';
        if (hasBlobVideo || /youtube\.com\/watch|youtube\.com\/shorts|youtu\.be\/|aparat\.com\/v\/|vimeo\.com\//i.test(href)) {
            return 'PAGE:' + href;
        }
        return '';
    })()"#
        .to_string()
}

pub fn build_album_collect_js() -> String {
    r#"(() => {
        const urls = [];
        const seen = new Set();
        for (const img of document.querySelectorAll('img')) {
            const src = img.currentSrc || img.src || '';
            if (!src || src.startsWith('data:image/svg') || seen.has(src)) continue;
            const r = img.getBoundingClientRect();
            const w = Math.max(img.naturalWidth || 0, r.width || 0);
            const h = Math.max(img.naturalHeight || 0, r.height || 0);
            if (w < 40 || h < 40) continue;
            seen.add(src);
            urls.push(src);
        }
        return urls.join('\n');
    })()"#
        .to_string()
}

pub fn build_album_show_js(url: &str) -> String {
    let esc = js_escape(url);
    format!(
        r#"(() => {{
            let box = document.getElementById('__tgb_media_lightbox');
            if (!box) {{
                box = document.createElement('div');
                box.id = '__tgb_media_lightbox';
                box.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:#000;display:flex;align-items:center;justify-content:center;margin:0;padding:0;overflow:hidden;';
                document.body.appendChild(box);
            }}
            box.innerHTML = '';
            const im = document.createElement('img');
            im.src = '{}';
            im.style.cssText = 'max-width:100vw;max-height:100vh;width:100vw;height:100vh;object-fit:contain;background:#000;';
            box.appendChild(im);
        }})()"#,
        esc
    )
}

pub fn build_media_lightbox_js(px: usize, py: usize) -> String {
    format!(
        r#"(() => {{
            const probes = [[{0},{1}], [{0}-8,{1}], [{0}+8,{1}], [{0},{1}-8], [{0},{1}+8]];
            let media = null;
            for (const [qx, qy] of probes) {{
                const el = document.elementFromPoint(qx, qy);
                if (!el) continue;
                const hit = el.closest ? el.closest('img, video, picture, canvas') : null;
                if (hit) {{
                    media = hit.tagName === 'PICTURE' ? (hit.querySelector('img') || hit) : hit;
                    break;
                }}
            }}
            if (!media) {{
                const el = document.elementFromPoint({0}, {1});
                if (el) el.dispatchEvent(new MouseEvent('contextmenu', {{bubbles:true, cancelable:true, button:2, clientX:{0}, clientY:{1}}}));
                return 'CTX';
            }}
            if (media.tagName === 'VIDEO') {{
                const s = media.querySelector('source[src]');
                const u = media.currentSrc || media.src || (s ? s.src : '') || '';
                if (u && !u.startsWith('blob:')) return 'VIDEO_EXT:' + u;
            }}
            const old = document.getElementById('__tgb_media_lightbox');
            if (old) old.remove();
            const box = document.createElement('div');
            box.id = '__tgb_media_lightbox';
            box.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:#000;display:flex;align-items:center;justify-content:center;margin:0;padding:0;overflow:hidden;';
            if (media.tagName === 'IMG') {{
                const im = document.createElement('img');
                im.src = media.currentSrc || media.src;
                im.style.cssText = 'max-width:100vw;max-height:100vh;width:100vw;height:100vh;object-fit:contain;background:#000;';
                box.appendChild(im);
            }} else if (media.tagName === 'CANVAS') {{
                try {{
                    const im = document.createElement('img');
                    im.src = media.toDataURL('image/png');
                    im.style.cssText = 'max-width:100vw;max-height:100vh;width:100vw;height:100vh;object-fit:contain;background:#000;';
                    box.appendChild(im);
                }} catch (_) {{ return 'CTX'; }}
            }}
            document.body.appendChild(box);
            return 'MEDIA';
        }})()"#,
        px, py
    )
}

pub fn build_close_lightbox_js() -> String {
    r#"(() => {
        const box = document.getElementById('__tgb_media_lightbox');
        if (box) box.remove();
    })()"#
        .to_string()
}
