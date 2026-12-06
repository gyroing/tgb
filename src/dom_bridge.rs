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

/// Installs non-destructive page bridge:
/// - ZERO color/background modifications (preserves 100% original site colors!)
/// - Strong cosmetic AdBlocker (global & Iranian networks) + horizontal fit
/// - Non-blocking JS dialogs & popup capture
pub fn install_page_bridge(webview: &WebView, mobile_ua: bool) {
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
                  img, video, picture, canvas, iframe {{ max-width: 100% !important; height: auto !important; }}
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
                window.open = (url) => {{
                    if (url) {{
                        try {{
                            const abs = new URL(url, window.location.href).href;
                            window.__tgb_queue.push('POPUP|' + abs);
                        }} catch (_) {{
                            window.__tgb_queue.push('POPUP|' + String(url));
                        }}
                    }}
                    return null;
                }};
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

/// Deep multi-layer click & guaranteed banner close handler:
/// Uses `elementsFromPoint` (including z-index overlays & Shadow DOM), calls native `.click()`,
/// and if an `×`/close button inside a fixed/sticky banner doesn't close itself, cleanly dismisses the overlay.
pub fn build_deep_click_js(px: usize, py: usize) -> String {
    format!(
        r#"(() => {{
            const primarySel = 'a[href], button, [role="button"], input, textarea, select, label, summary, [onclick], [tabindex]:not([tabindex="-1"])';
            const closeSel = '[aria-label*="close" i], [aria-label*="dismiss" i], [title*="close" i], [class*="close" i], [class*="dismiss" i]';
            const probes = [[{0},{1}], [{0}-4,{1}], [{0}+4,{1}], [{0},{1}-4], [{0},{1}+4], [{0}-8,{1}], [{0}+8,{1}]];

            function findTarget(sel) {{
                for (const [qx, qy] of probes) {{
                    const stack = document.elementsFromPoint ? document.elementsFromPoint(qx, qy) : [document.elementFromPoint(qx, qy)];
                    for (let el of stack) {{
                        if (!el || el.id === '__tgb_media_lightbox') continue;
                        while (el && el.shadowRoot) {{
                            const inner = el.shadowRoot.elementFromPoint(qx, qy);
                            if (!inner || inner === el) break;
                            el = inner;
                        }}
                        const cand = el && el.closest ? el.closest(sel) : null;
                        if (cand) return cand;
                    }}
                }}
                return null;
            }}

            let hitEl = findTarget(primarySel) || findTarget(closeSel) || document.elementFromPoint({0}, {1});
            if (!hitEl) return 'NAV';

            const protoA = hitEl.closest ? hitEl.closest('a[href^="mailto:"], a[href^="tel:"]') : null;
            if (protoA) return 'PROTO:' + protoA.getAttribute('href');

            const linkA = hitEl.closest ? hitEl.closest('a[href]') : null;
            if (linkA && linkA.getAttribute('target') === '_blank' && linkA.href) {{
                return 'BLANK:' + linkA.href;
            }}

            const fileInp = hitEl.closest ? hitEl.closest('input[type="file"]') : null;
            if (fileInp) {{ window.__tgb_file_input = fileInp; return 'UPLOAD'; }}

            const opts = {{bubbles:true, cancelable:true, composed:true, view:window, clientX:{0}, clientY:{1}, button:0, buttons:1}};
            try {{ hitEl.dispatchEvent(new PointerEvent('pointerdown', opts)); }} catch(_) {{}}
            hitEl.dispatchEvent(new MouseEvent('mousedown', opts));

            const inp = hitEl.closest ? hitEl.closest('input, textarea, [contenteditable="true"]') : null;
            if (inp && !['checkbox','radio','submit','button','file'].includes((inp.type||'text').toLowerCase())) {{
                inp.focus();
                try {{ hitEl.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch(_) {{}}
                hitEl.dispatchEvent(new MouseEvent('mouseup', opts));
                if (typeof inp.click === 'function') inp.click();
                return 'INPUT';
            }}

            try {{ hitEl.dispatchEvent(new PointerEvent('pointerup', opts)); }} catch(_) {{}}
            hitEl.dispatchEvent(new MouseEvent('mouseup', opts));

            // If normal navigation link, dispatch cancellable click ONCE; only return NAVURL if SPA did not preventDefault
            if (linkA && linkA.href) {{
                const rawHref = (linkA.getAttribute('href') || '').trim();
                const clickEv = new MouseEvent('click', opts);
                const notCanceled = linkA.dispatchEvent(clickEv);
                if (notCanceled && rawHref && !rawHref.startsWith('#') && !rawHref.toLowerCase().startsWith('javascript:')) {{
                    return 'NAVURL:' + linkA.href;
                }}
                return 'NAV';
            }}

            // Non-link buttons/controls/banners: run native .click()
            if (typeof hitEl.click === 'function') {{
                hitEl.click();
            }} else {{
                hitEl.dispatchEvent(new MouseEvent('click', opts));
            }}

            // Guaranteed close for stubborn cookie/ad banner X buttons
            const hint = ((hitEl.getAttribute && (hitEl.getAttribute('aria-label') || hitEl.getAttribute('title') || '')) + ' ' + String(hitEl.className || '') + ' ' + (hitEl.textContent || '')).toLowerCase();
            if (/close|dismiss|cancel|بستن|رد|×|✕|✖/.test(hint)) {{
                let p = hitEl;
                while (p && p !== document.body) {{
                    const st = getComputedStyle(p);
                    if (st.position === 'fixed' || st.position === 'sticky' || p.getAttribute('role') === 'dialog' || /banner|modal|popup|cookie|consent|overlay|notice/i.test(String(p.className || p.id || ''))) {{
                        const targetBanner = p;
                        setTimeout(() => {{
                            if (targetBanner && targetBanner.isConnected && getComputedStyle(targetBanner).display !== 'none') {{
                                targetBanner.style.setProperty('display', 'none', 'important');
                            }}
                        }}, 90);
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
            const old = document.getElementById('__tgb_media_lightbox');
            if (old) old.remove();
            const box = document.createElement('div');
            box.id = '__tgb_media_lightbox';
            box.style.cssText = 'position:fixed;inset:0;z-index:2147483647;background:#000;display:flex;align-items:center;justify-content:center;margin:0;padding:0;overflow:hidden;';
            if (media.tagName === 'VIDEO') {{
                window.__tgb_vid_restore = {{ parent: media.parentNode, next: media.nextSibling, css: media.style.cssText }};
                media.style.cssText = 'max-width:100vw;max-height:100vh;width:100vw;height:100vh;object-fit:contain;background:#000;';
                box.appendChild(media);
            }} else if (media.tagName === 'IMG') {{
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
        if (window.__tgb_vid_restore && box) {
            const v = box.querySelector('video');
            const r = window.__tgb_vid_restore;
            if (v && r.parent) {
                v.style.cssText = r.css || '';
                if (r.next && r.next.parentNode === r.parent) r.parent.insertBefore(v, r.next);
                else r.parent.appendChild(v);
            }
            window.__tgb_vid_restore = null;
        }
        if (box) box.remove();
    })()"#
        .to_string()
}
