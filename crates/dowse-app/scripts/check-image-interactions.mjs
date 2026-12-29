import { withBrowser, evaluate, installMockRuntime } from './capture-readme-screenshots.mjs';

await withBrowser(async (client, baseUrl) => {
    await client.call('Page.addScriptToEvaluateOnNewDocument', {source: `(${installMockRuntime.toString()})('en', 'ocr');`});
    await client.call('Page.navigate', {url: baseUrl});
    await evaluate(client, `new Promise(async resolve => {
        const deadline = Date.now() + 10000;
        while (!document.querySelector('.search-input')) {
            if (Date.now() > deadline) throw new Error('Search input did not render');
            await new Promise(r => setTimeout(r,25));
        }
        const input=document.querySelector('.search-input'); input.value='compaction'; input.dispatchEvent(new InputEvent('input',{bubbles:true}));
        await new Promise(r=>setTimeout(r,700)); resolve(true);
    })`);
    const assert = async (expression, label) => {
        for (let attempt = 0; attempt < 40; attempt++) {
            if (await evaluate(client, expression)) { console.log('PASS ' + label); return; }
            await new Promise(resolve => setTimeout(resolve, 50));
        }
        throw new Error(label);
    };
    const staysOpaque = await evaluate(client, `new Promise(resolve => {
        const listener = window.__screenshotCommands.find(x => x.args?.event === 'dowse://shown');
        if (!listener) throw new Error('Missing shown listener');
        let valid = true;
        const start = performance.now();
        window.__TAURI_INTERNALS__.runCallback(listener.args.handler, {event:'dowse://shown', id:1, payload:null});
        const sample = () => {
            const style = getComputedStyle(document.querySelector('.panel'));
            valid &&= style.opacity === '1' && style.transform === 'none';
            if (performance.now() - start < 250) requestAnimationFrame(sample);
            else resolve(valid);
        };
        sample();
    })`);
    if (!staysOpaque) throw new Error('Panel faded or scaled while showing');
    console.log('PASS shown panel stays opaque and stationary');
    await assert(`document.querySelector('.image-preview img').naturalWidth > 0`, 'normal image loaded');
    await assert(`document.querySelector('.image-preview').clientHeight > 260`, 'preview uses available height');
    await evaluate(client, `document.querySelector('.image-preview').focus(); document.querySelector('.image-preview').click()`);
    await new Promise(r=>setTimeout(r,200));
    await assert(`!!document.querySelector('dialog[open]')`, 'viewer opens');
    await assert(`document.querySelector('dialog img').getBoundingClientRect().width <= document.querySelector('.viewport').clientWidth + 1`, 'fit window');
    await evaluate(client, `Array.from(document.querySelectorAll('dialog button')).find(b=>b.textContent==='100%').click()`);
    await new Promise(r=>setTimeout(r,80));
    await assert(`document.querySelector('dialog img').getBoundingClientRect().width === 960`, 'actual size');
    await evaluate(client, `document.querySelector('[aria-label="Zoom in"]').click()`);
    await new Promise(r=>setTimeout(r,80));
    await assert(`document.querySelector('dialog img').getBoundingClientRect().width === 1200`, 'zoom in');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'=',code:'Equal',modifiers:2,windowsVirtualKeyCode:187});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'=',code:'Equal',modifiers:2,windowsVirtualKeyCode:187});
    await new Promise(r=>setTimeout(r,60));
    await assert(`window.__screenshotCommands.filter(x => x.command === 'set_ui_scale').length === 0`, 'Ctrl+= ignored while image viewer dialog is open');
    await client.call('Input.dispatchMouseEvent', {type:'mousePressed', x:420,y:240,button:'left',clickCount:1});
    await client.call('Input.dispatchMouseEvent', {type:'mouseMoved', x:300,y:160,button:'left',buttons:1});
    await client.call('Input.dispatchMouseEvent', {type:'mouseReleased', x:300,y:160,button:'left',clickCount:1});
    await assert(`document.querySelector('.viewport').scrollLeft > 100`, 'drag pan');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await assert(`!document.querySelector('dialog') && document.activeElement.classList.contains('image-preview')`, 'escape restores focus');
    await assert(`!window.__screenshotCommands.some(x=> (typeof x==='string'?x:JSON.stringify(x)).includes('hide_window'))`, 'escape does not hide app');
    await evaluate(client, `document.querySelector('details').open=true`);
    await new Promise(r=>setTimeout(r,80));
    await assert(`document.querySelector('.image-preview').clientHeight > 60 && document.querySelector('.image-body').scrollHeight <= document.querySelector('.image-body').clientHeight+1`, 'OCR expands without overflowing');
    // Reopen with a long screenshot; switching modes must permit scrolling to its bottom.
    await evaluate(client, `window.__TAURI_INTERNALS__.convertFileSrc = () => 'data:image/svg+xml,'+encodeURIComponent('<svg xmlns="http://www.w3.org/2000/svg" width="800" height="4000"><rect width="800" height="4000" fill="lightblue"/><text x="20" y="80" font-size="30">Long screenshot</text></svg>'); document.querySelector('.image-preview').click()`);
    await new Promise(r=>setTimeout(r,100));
    // Snapshot source remains the original image; use its DOM source to exercise the same load handler.
    await evaluate(client, `document.querySelector('dialog img').src=window.__TAURI_INTERNALS__.convertFileSrc();`);
    await new Promise(r=>setTimeout(r,100));
    await evaluate(client, `Array.from(document.querySelectorAll('dialog button')).find(b=>b.textContent==='Fit width').click()`);
    await new Promise(r=>setTimeout(r,100));
    await assert(`document.querySelector('.viewport').scrollHeight > 3000`, 'long image scrolls');
    await client.call('Emulation.setDeviceMetricsOverride',{width:640,height:420,deviceScaleFactor:1,mobile:false});
    await new Promise(r=>setTimeout(r,100));
    await assert(`Math.abs(document.querySelector('dialog img').getBoundingClientRect().width-document.querySelector('.viewport').clientWidth)<1`, 'fit width follows resize');
    await assert(`window.__screenshotErrors.length===0`, 'no browser runtime errors');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    const hideCount = `window.__screenshotCommands.filter(x => (typeof x==='string'?x:JSON.stringify(x)).includes('hide_window')).length`;
    await assert(`!document.querySelector('dialog') && document.activeElement.classList.contains('image-preview')`, 'viewer returns focus to preview');
    await assert(hideCount+'===0', 'closing viewer does not hide main window');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await assert(hideCount+'===1', 'Escape on restored preview focus hides window exactly once');
    await evaluate(client, `document.querySelector('.search-input').focus()`);
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await assert(hideCount+'===2', 'Escape in search input hides window exactly once');
    await evaluate(client, `document.querySelector('.search-input').dispatchEvent(new KeyboardEvent('keydown',{key:',',code:'Comma',ctrlKey:true,bubbles:true}))`);
    await new Promise(r=>setTimeout(r,100));
    await assert(`document.querySelectorAll('.tabs [role="tab"]').length === 3`, 'settings renders 3 tabs');
    await evaluate(client, `(() => {
        const sel = document.querySelector('#set-line-editor');
        if (!sel) throw new Error('Missing #set-line-editor');
        sel.value = 'antigravity-ide';
        sel.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await assert(`window.__screenshotCommands.some(x => x.command === 'set_line_editor' && x.args?.editor === 'antigravity-ide')`, 'selecting line editor invokes set_line_editor');
    await evaluate(client, `(() => {
        const sel = document.querySelector('#set-line-editor');
        sel.value = 'vscode';
        sel.dispatchEvent(new Event('change', { bubbles: true }));
    })()`);
    await assert(`window.__screenshotCommands.some(x => x.command === 'set_line_editor' && x.args?.editor === 'vscode')`, 'restoring line editor invokes set_line_editor');
    await evaluate(client, `Array.from(document.querySelectorAll('button')).find(b => b.textContent.trim() === 'Releases').click()`);
    await assert(`window.__screenshotCommands.some(x => x.command === 'open_external_url' && x.args?.url === 'https://github.com/ltspace/dowse/releases/latest')`, 'releases button opens allowlisted URL');
    await evaluate(client, `document.querySelector('[aria-label="Increase UI scale"]').click()`);
    await assert(`window.__screenshotCommands.some(x => x.command === 'set_ui_scale' && Math.abs(x.args?.scale - 1.1) < 1e-6) && document.querySelector('.scale-value')?.textContent?.trim() === '110%'`, 'settings UI scale increase invokes set_ui_scale and updates readout');
    await assert(`Array.from(document.querySelectorAll('.card button')).some(b => b.textContent.trim() === 'Reset')`, 'settings UI scale reveals Reset button when scaled');
    await evaluate(client, `Array.from(document.querySelectorAll('.card button')).find(b => b.textContent.trim() === 'Reset').click()`);
    await assert(`window.__screenshotCommands.filter(x => x.command === 'set_ui_scale').at(-1)?.args?.scale === 1 && document.querySelector('.scale-value')?.textContent?.trim() === '100%'`, 'settings UI scale Reset restores 100%');
    await evaluate(client, `(() => {
        window.__scaleCountBeforeCapture = window.__screenshotCommands.filter(x => x.command === 'set_ui_scale').length;
        Array.from(document.querySelectorAll('.card button')).find(b => b.textContent.trim() === 'Change').click();
    })()`);
    await new Promise(r => setTimeout(r, 80));
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'=',code:'Equal',modifiers:2,windowsVirtualKeyCode:187});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'=',code:'Equal',modifiers:2,windowsVirtualKeyCode:187});
    await assert(`document.querySelector('.hotkey-chip')?.textContent?.trim() === 'Ctrl+=' && window.__screenshotCommands.filter(x => x.command === 'set_ui_scale').length === window.__scaleCountBeforeCapture`, 'hotkey capture records Ctrl+= without invoking set_ui_scale');
    await evaluate(client, `Array.from(document.querySelectorAll('.card button')).find(b => b.textContent.trim() === 'Cancel').click()`);
    await new Promise(r => setTimeout(r, 60));
    await evaluate(client, `Array.from(document.querySelectorAll('.tabs [role="tab"]')).find(b => b.textContent.includes('Index & Rules')).click()`);
    await assert(`document.querySelectorAll('.root-row').length === 1 && !document.querySelector('button.rebuild').disabled`, 'multi-root manager lists indexed folder and enables Save & rebuild');
    await evaluate(client, `Array.from(document.querySelectorAll('.tabs [role="tab"]')).find(b => b.textContent.includes('AI / MCP')).click()`);
    await assert(`document.querySelector('.code-well')?.textContent?.includes('claude mcp add')`, 'MCP tab renders Claude Code command');
    await assert(`document.querySelector('.mcp-pill.security')?.textContent?.includes('Secret Firewall (.env / .ssh / keys)') && document.querySelectorAll('.mcp-pill').length === 2`, 'MCP tab renders Secret Firewall and architecture status pills');
    await assert(`['multi_search','recent_files','search','preview','read_file_chunk','index_status','inspect-latest-screenshot','weekly-work-digest','deep-doc-research'].every(id => document.querySelector('.mcp-caps')?.textContent?.includes(id))`, 'MCP tab renders capabilities summary strip for tools and prompts');
    await assert(String.raw`document.querySelector('.toml-well')?.textContent?.includes('[mcp_servers.dowse]') && document.querySelector('.toml-well')?.textContent?.includes('command = "C:\\\\Users\\\\dev\\\\AppData\\\\Local\\\\Programs\\\\dowse\\\\dowse.exe"')`, 'MCP tab renders Codex CLI TOML block with escaped Windows path');
    await evaluate(client, `Array.from(document.querySelectorAll('.card button')).find(b => b.textContent.trim() === 'Copy').click()`);
    await assert(`Array.from(document.querySelectorAll('.card button')).some(b => b.textContent.includes('Copied'))`, 'MCP copy button shows copied feedback');
    await evaluate(client, `Array.from(document.querySelectorAll('.card button')).find(b => b.textContent.trim() === 'Copy TOML').click()`);
    await assert(`Array.from(document.querySelectorAll('.card button')).find(b => b.textContent.trim() === 'Copy') !== undefined && Array.from(document.querySelectorAll('.card button')).some(b => b.textContent.includes('Copied'))`, 'Codex TOML copy button switches active copied feedback');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'Escape',code:'Escape',windowsVirtualKeyCode:27});
    await assert(hideCount+'===2 && !document.querySelector(".scrim")', 'settings consumes Escape before window hide');
    await assert(`window.__screenshotErrors.length===0`, 'no runtime errors after settings & MCP interactions');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'=',code:'Equal',modifiers:2,windowsVirtualKeyCode:187});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'=',code:'Equal',modifiers:2,windowsVirtualKeyCode:187});
    await assert(`Math.abs((window.__screenshotCommands.filter(x => x.command === 'set_ui_scale').at(-1)?.args?.scale ?? 0) - 1.1) < 1e-6 && document.querySelector('.toast')?.textContent?.includes('110%')`, 'Ctrl+= zooms in to 110% and shows toast');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'-',code:'Minus',modifiers:2,windowsVirtualKeyCode:189});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'-',code:'Minus',modifiers:2,windowsVirtualKeyCode:189});
    await assert(`window.__screenshotCommands.filter(x => x.command === 'set_ui_scale').at(-1)?.args?.scale === 1`, 'Ctrl+- zooms back out to 100%');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'+',code:'NumpadAdd',modifiers:2,windowsVirtualKeyCode:107});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'+',code:'NumpadAdd',modifiers:2,windowsVirtualKeyCode:107});
    await assert(`Math.abs((window.__screenshotCommands.filter(x => x.command === 'set_ui_scale').at(-1)?.args?.scale ?? 0) - 1.1) < 1e-6`, 'Ctrl+NumpadAdd zooms in to 110%');
    await client.call('Input.dispatchKeyEvent', {type:'keyDown',key:'0',code:'Digit0',modifiers:2,windowsVirtualKeyCode:48});
    await client.call('Input.dispatchKeyEvent', {type:'keyUp',key:'0',code:'Digit0',modifiers:2,windowsVirtualKeyCode:48});
    await assert(`window.__screenshotCommands.filter(x => x.command === 'set_ui_scale').at(-1)?.args?.scale === 1`, 'Ctrl+0 resets UI scale to 100%');

    // Park the virtual mouse outside `.results` and scroll target rows before `mouseenter` so `scrollIntoView` never triggers a stray native mouseenter on Linux Chromium
    await client.call('Input.dispatchMouseEvent', {type:'mouseMoved', x:2, y:2});
    // Verify code preview syntax coloring, multi-match stepper, Alt+ArrowDown navigation, editor line jump, and PDF page badge
    await evaluate(client, `(() => {
        const row = Array.from(document.querySelectorAll('.results .row')).find(r => r.textContent.includes('compaction.ts'));
        row?.scrollIntoView({ block: 'nearest' });
        row?.dispatchEvent(new MouseEvent('mouseenter', { bubbles: false }));
    })()`);
    await assert(`document.querySelector('.loc-jump')?.textContent.includes('Line 14 · VS Code')`, 'code preview renders interactive line jump pill');
    await assert(`document.querySelector('.step-count')?.textContent.trim() === '1 / 2'`, 'multi-match stepper shows 1 / 2');
    await assert(`!!document.querySelector('.context.mono .tok-keyword') && !!document.querySelector('.context.mono mark.hl')`, 'code syntax coloring coexists with search <mark>');
    await evaluate(client, `document.querySelector('.search-input').focus(); document.querySelector('.search-input').dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowDown', code: 'ArrowDown', altKey: true, bubbles: true, cancelable: true }))`);
    await assert(`document.querySelector('.step-count')?.textContent.trim() === '2 / 2' && document.querySelector('.loc-jump')?.textContent.includes('Line 86 · VS Code')`, 'Alt+ArrowDown steps to second match window and updates line number');
    await evaluate(client, `document.querySelector('.loc-jump').click()`);
    await assert(`window.__screenshotCommands.some(x => x.command === 'open_file_at_line' && x.args?.line === 86)`, 'clicking line pill invokes open_file_at_line at active window line');
    await evaluate(client, `(() => {
        const pdfRow = Array.from(document.querySelectorAll('.results .row')).find(r => r.textContent.includes('.pdf'));
        pdfRow?.scrollIntoView({ block: 'center' });
    })()`);
    await new Promise(r => setTimeout(r, 80));
    await client.call('Input.dispatchMouseEvent', {type:'mouseMoved', x:2, y:2});
    await evaluate(client, `(() => {
        const pdfRow = Array.from(document.querySelectorAll('.results .row')).find(r => r.textContent.includes('.pdf'));
        pdfRow?.dispatchEvent(new MouseEvent('mouseenter', { bubbles: false }));
    })()`);
    await assert(`document.querySelector('.loc-badge')?.textContent.trim() === 'Page 4'`, 'PDF preview renders 1-based page badge');
    await client.call('Emulation.setDeviceMetricsOverride',{width:427,height:280,deviceScaleFactor:1,mobile:false});
    await new Promise(r => setTimeout(r, 120));
    await assert(`['.panel','.search-row','.body'].every(sel => { const el = document.querySelector(sel); return el && el.scrollWidth <= el.clientWidth + 1; }) && document.querySelector('.results').getBoundingClientRect().width > 100 && document.querySelector('.preview-col').getBoundingClientRect().width > 100`, 'narrow zoomed viewport (427x280) keeps both panes visible with no horizontal overflow');
    await client.call('Emulation.setDeviceMetricsOverride',{width:860,height:560,deviceScaleFactor:1,mobile:false});
    await new Promise(r => setTimeout(r, 80));

    // Verify cold-start no-index quick-pick chips and 2+ root Settings rebuild enablement.
    await client.call('Page.navigate', {url: 'about:blank'});
    await client.call('Page.addScriptToEvaluateOnNewDocument', {source: `
        (${installMockRuntime.toString()})('en', 'hero');
        const baseInvoke = window.__TAURI_INTERNALS__.invoke.bind(window.__TAURI_INTERNALS__);
        let coldStart = true;
        window.__TAURI_INTERNALS__.invoke = async (cmd, args = {}) => {
            if (cmd === 'index_status' && coldStart) {
                return { has_index: false, num_docs: 0, roots: [] };
            }
            if (cmd === 'rebuild_index') {
                coldStart = false;
                window.__screenshotCommands.push({ command: cmd, args });
                return { indexed: 320, skipped: 0, seconds: 0.4, ocr_pending: 0, skipped_oversize: 0 };
            }
            if (cmd === 'index_status' && !coldStart) {
                return { has_index: true, num_docs: 19200, roots: ['C:\\\\Users\\\\dev\\\\Desktop', 'D:\\\\code\\\\opencode'] };
            }
            if (cmd === 'list_indexed_roots') {
                return [
                    { path: 'C:\\\\Users\\\\dev\\\\Desktop', display_path: 'C:\\\\Users\\\\dev\\\\Desktop', doc_count: 780 },
                    { path: 'D:\\\\code\\\\opencode', display_path: 'D:\\\\code\\\\opencode', doc_count: 18420 }
                ];
            }
            if (cmd === 'get_config') {
                return { hotkey: 'Alt+Backquote', autostart_enabled: true, lang: 'en', theme: 'light', ui_scale: 1.0, pinned: true, window_position: [-1400, 180] };
            }
            return baseInvoke(cmd, args);
        };
    `});
    await client.call('Page.navigate', {url: baseUrl});
    await assert(`document.querySelectorAll('.quick-chip').length === 3`, 'cold-start renders Desktop/Documents/Downloads quick-pick chips immediately');
    await assert(`document.querySelector('[aria-pressed="true"]') !== null`, 'persisted pin state synced on mount');
    await evaluate(client, `Array.from(document.querySelectorAll('.quick-chip')).find(b => b.textContent.includes('Desktop')).click()`);
    await assert(`!!document.querySelector('[data-testid="folder-inspect-modal"]') && !!document.querySelector('[data-testid="inspect-confirm-btn"]') && document.querySelector('[data-testid="folder-inspect-modal"]').textContent.includes('D:\\\\dev\\\\dowse-index')`, 'clicking quick-pick chip opens pre-index estimate modal with storage location');
    await evaluate(client, `document.querySelector('[data-testid="inspect-confirm-btn"]').click()`);
    await assert(`window.__screenshotCommands.some(x => x.command === 'rebuild_index' && x.args?.dir === 'C:\\\\Users\\\\dev\\\\Desktop')`, 'confirming pre-index estimate modal triggers indexing');
    await evaluate(client, `document.querySelector('.search-input').dispatchEvent(new KeyboardEvent('keydown',{key:',',code:'Comma',ctrlKey:true,bubbles:true}))`);
    await assert(`Array.from(document.querySelectorAll('.card button')).some(b => b.textContent.trim() === 'Reset position')`, 'custom window_position reveals Reset position button');
    await evaluate(client, `Array.from(document.querySelectorAll('.tabs [role="tab"]')).find(b => b.textContent.includes('Index & Rules')).click()`);
    await assert(`document.querySelectorAll('.root-row').length === 2 && !document.querySelector('button.rebuild').disabled`, '2+ indexed roots render cleanly and Save & rebuild remains enabled');
    await assert(`window.__screenshotErrors.length===0`, 'no runtime errors in cold-start & multi-root scenario');
});
