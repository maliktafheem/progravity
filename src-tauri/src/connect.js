// Steps of the custom-app connect flow, run inside Gemini's page by connect.rs.
// A step returns { click: [x, y] } when the next action needs a trusted click, other data, or throws.
async (step, a) => {
  const sleep = ms => new Promise(r => setTimeout(r, ms));
  const until = async (what, f, ms = 20000) => {
    for (const end = Date.now() + ms; Date.now() < end; await sleep(250)) { const v = f(); if (v) return v; }
    throw new Error('timed out waiting for ' + what);
  };
  const center = e => { const r = e.getBoundingClientRect(); return [r.x + r.width / 2, r.y + r.height / 2]; };
  // A control's words without its leading icon name: since 2026-12-19 Gemini writes the Material
  // icon as text before the label ("delete Delete", "add_2 Custom").
  const label = e => { const s = (e.innerText || '').trim(); return /^[a-z][a-z0-9_]*\s+(\S[\s\S]*)$/.exec(s)?.[1] ?? s; };
  const btn = (root, text) => [...root.querySelectorAll('button')].find(b => b.innerText.trim() === text || label(b) === text);
  const scrollDown = root => [document.scrollingElement, ...root.querySelectorAll('*')].forEach(e => {
    if (e && e.scrollHeight > e.clientHeight + 10) e.scrollTop = e.scrollHeight;
  });
  const type = (input, v) => { input.focus(); input.select(); document.execCommand('insertText', false, v); return input.value === v; };
  // Every card on the connectors page, as its title and menu button: the old cards (`customize-card`, until 2026-12)
  // and the rebuilt page's (an h3 title and "More options for <name>", 2026-12-19). The chats in Gemini's sidebar have
  // such a button too but no h3, and one of them can have the name of our entry.
  const cards = () => {
    const titles = new Set([...document.querySelectorAll('h3')].map(h => label(h)));
    return [
      ...[...document.querySelectorAll('customize-card')].map(c => [c.querySelector('.title-text')?.textContent.trim(), c.querySelector('button[aria-label="More options"]')]),
      ...[...document.querySelectorAll('button[aria-label]')].map(b => [/^More options for ([\s\S]+)$/.exec(b.getAttribute('aria-label'))?.[1].trim(), b]).filter(([name]) => titles.has(name)),
    ].filter(([name, button]) => name && button);
  };
  const ours = () => cards().filter(([name]) => name === a.name).map(([, button]) => button);
  // Gemini shows its buttons before they work, and then a click is lost without a sign. So click until it shows.
  const press = async (what, button, shows) => {
    let clicked = 0;
    return until(what, () => {
      const done = shows();
      if (done) return done;
      if (Date.now() - clicked >= 3000 && live(button())) { clicked = Date.now(); button().click(); }
    }, 30000);
  };
  const riskDialog = () => [...document.querySelectorAll('[role=dialog]')].reverse()
    .find(d => d.querySelector('input[type=checkbox]') && btn(d, 'Connect'));
  // The review before saving: its own element until 2026-12, a plain dialog headed "Save your
  // custom app" (with the tool list and Connect) on the rebuilt page, 2026-12-19.
  const review = () => document.querySelector('custom-mcp-app-review-dialog')
    || [...document.querySelectorAll('[role=dialog]')].find(d => d.getClientRects().length
      && [...d.querySelectorAll('h1,h2,h3')].some(h => h.innerText.trim() === 'Save your custom app'));
  // Seen 2026-11-30: a click on a button that is not enabled yet does nothing.
  const live = b => b && !b.disabled && b.getAttribute('aria-disabled') !== 'true' && b;
  const connectorRefused = () => location.origin === 'https://gemini.google.com'
    && [...document.querySelectorAll('[role=dialog],[role=alertdialog],mat-snack-bar-container')]
      .some(e => e.getClientRects().length && (
        e.innerText.includes('We had trouble connecting to this server')
        || e.innerText.includes('The MCP server could not be reached')
        || e.innerText.includes('Account linking is required to use this custom app. Please try again.')
      ));
  const linkFrame = () => [...document.querySelectorAll('iframe')]
    .find(f => f.src.includes('/accountlinking/') && f.getBoundingClientRect().height > 0);

  switch (step) {
    case 'ready': {
      if (location.protocol === 'chrome-error:') return { failed: true };
      // Google's own error page ("500. That’s an error. … Please try again later.", title "Error 500 (Server Error)!!1").
      if (/^Error \d{3}\b/.test(document.title) && /That.s an error/.test(document.body?.innerText || '')) {
        return { signedIn: false, serverError: true };
      }
      const account = document.querySelector('a[aria-label^="Google Account"]');
      // Google's "unusual traffic" check (google.com/sorry, reCAPTCHA): only the user can answer it.
      if (location.pathname.startsWith('/sorry') || (!account && /unusual traffic/i.test(document.body?.innerText || ''))) {
        return { signedIn: false, robotCheck: true };
      }
      const gemini = location.origin === 'https://gemini.google.com';
      const signInUrl = gemini && !account && document.querySelector('a[href^="https://accounts.google.com/ServiceLogin"], a[href^="https://accounts.google.com/signin/"], a[href^="https://accounts.google.com/v3/signin/"]')?.href;
      const chat = gemini && (location.pathname === '/app' || location.pathname.startsWith('/app/'));
      const language = document.documentElement?.lang || '';
      return {
        // The composer is there and nobody is asked to sign in, but every label is in another language.
        otherLanguage: chat && !account && !signInUrl && !!language && !/^en\b/i.test(language) && !!document.querySelector('rich-textarea'),
        signedIn: chat
          && !!account && !!(document.querySelector('rich-textarea')
            || document.querySelector('[role="textbox"][contenteditable="true"][aria-label="Ask Gemini"]')),
        googleAccounts: location.origin === 'https://accounts.google.com',
        accountLabel: gemini ? account?.getAttribute('aria-label') : undefined,
        signInUrl,
      };
    }
    case 'open_connectors': {
      if (!location.pathname.startsWith('/customize/connectors')) {
        // The page is replaced, and this step runs again on the new one (gemini.rs `cdp_request`). Until 1.2.0 it went
        // through Gemini's Settings menu, whose first click was often lost.
        location.href = 'https://gemini.google.com/customize/connectors?hl=en';
        await until('connectors address', () => false);
      }
      const create = await until('connectors page', () => document.querySelector('[aria-label="Create custom app"]'))
        .catch(error => {
          const create = document.querySelector('[aria-label="Create custom app"]');
          if (create) return create;
          // Existing cards prove the catalog rendered; an empty or broken document proves nothing.
          if (location.origin === 'https://gemini.google.com' && location.pathname === '/customize/connectors' && cards().length) return null;
          throw error;
        });
      if (!create) return { problem: 'custom_apps_unavailable' };
      // The cards come after the button, custom apps last. An old one that is missed keeps its address, and Gemini
      // refuses to add that again.
      let count = 0, since = 0;
      await until('connectors list', () => {
        const n = cards().length;
        if (n !== count) { count = n; since = Date.now(); }
        return n && Date.now() - since >= 1500;
      }).catch(() => {}); // an account without a single connector
      return {};
    }
    case 'remove_old': {
      let n = 0;
      for (let more; (more = ours()[0]); n++) {
        if (n >= 5) throw new Error('old entries keep coming back');
        more.scrollIntoView({ block: 'center' });
        await sleep(300);
        const open = () => more.closest('[aria-expanded]')?.getAttribute('aria-expanded') === 'true';
        (await press('Delete item', () => open() ? null : more, () => [...document.querySelectorAll('[role=menuitem]')].find(e => label(e) === 'Delete'))).click();
        const confirm = x => btn(x, 'Remove') || btn(x, 'Delete');
        const d = await until('remove dialog', () => [...document.querySelectorAll('[role=dialog],[role=alertdialog]')].find(confirm));
        confirm(d).click();
        await until('entry to disappear', () => !document.contains(more), 15000);
        await until('dialog to close', () => !document.contains(d), 5000).catch(() => {});
      }
      return { removed: n };
    }
    case 'fill_form': {
      const d = await press('custom app form', () => [...document.querySelectorAll('[role=dialog]')].some(d => d.getClientRects().length) ? null : document.querySelector('[aria-label="Create custom app"]'),
        () => document.querySelector('input[name=url]')?.closest('[role=dialog]'));
      // Each credential field by its name (until 2026-12), its placeholder or its label's `for`
      // (2026-12-19: no names, "OAuth client ID" and "OAuth client secret", under "Additional settings").
      const field = (name, placeholder, label) => d.querySelector(`input[name=${name}]`)
        || [...d.querySelectorAll('input')].find(i => i.getAttribute('placeholder') === placeholder)
        || [...d.querySelectorAll('label')].filter(l => l.innerText.trim() === label && l.htmlFor)
          .map(l => d.querySelector(`input[id="${l.htmlFor}"]`)).find(Boolean) || null;
      const id = () => field('clientId', 'OAuth client ID', 'Client ID');
      const secret = () => field('clientSecret', 'OAuth client secret', 'Client secret');
      // A folded section keeps its fields in the page with no height, where they take no typing
      // (2026-12-19), so open it whenever it is folded, then wait for the fields to have a size.
      const shown = e => e && e.getBoundingClientRect().height > 0;
      ([...d.querySelectorAll('button[aria-expanded="false"]')].find(b => /Show more|Additional settings/.test(b.innerText))
        || (!shown(secret()) && [...d.querySelectorAll('div,button')].find(e => e.innerText?.trim() === 'Show more')))?.click?.();
      await until('credential fields', () => shown(id()) && shown(secret()));
      const url = d.querySelector('input[name=url]');
      if (new Set([url, id(), secret()]).size !== 3) throw new Error('step failed: the credential fields are not separate fields');
      if (!type(url, a.url)) throw new Error('step failed: Gemini did not accept the typed address');
      if (!type(id(), a.clientId)) throw new Error('step failed: Gemini did not accept the typed client ID');
      if (!type(secret(), a.clientSecret)) throw new Error('step failed: Gemini did not accept the typed client secret');
      return { click: center(btn(d, 'Next')) };
    }
    case 'next': { // after clicking Next: the risk dialog, or Next again (a click can land before the form is ready)
      if (await until('risk dialog', riskDialog, 8000).catch(() => null)) return { done: true };
      const d = document.querySelector('input[name=url]')?.closest('[role=dialog]');
      if (!d || !btn(d, 'Next')) throw new Error('custom app form closed without the risk dialog');
      return { click: center(btn(d, 'Next')) };
    }
    case 'accept_risks': {
      const d = await until('risk dialog', riskDialog, 30000);
      scrollDown(d);
      await sleep(600);
      const box = d.querySelector('input[type=checkbox]');
      return box.checked ? {} : { click: center(box) };
    }
    case 'risk_connect': {
      const d = riskDialog();
      if (!d?.querySelector('input[type=checkbox]').checked) throw new Error('risk checkbox did not tick');
      return { click: center(await until('Connect to enable', () => !btn(d, 'Connect').disabled && btn(d, 'Connect'), 5000)) };
    }
    case 'link_or_save': {
      // Google's consent frame, the review dialog, or (rarely) our entry already saved.
      const saved = () => !riskDialog() && !document.querySelector('[role=dialog]') && ours().length;
      const next = await until('Google account linking', () => (
        linkFrame() || review() || saved() ? 'continue' : connectorRefused() && 'refused'
      ), 30000);
      if (next === 'refused') return { problem: 'custom_app_refused' };
      const f = linkFrame();
      if (!f) return {};
      const r = f.getBoundingClientRect();
      return { frame: [r.x + f.clientLeft, r.y + f.clientTop] };
    }
    case 'agree': { // runs inside Google's account-linking frame
      // The page re-renders while it loads, so keep scrolling until the button sits fully on
      // screen at the same spot for over a second. Fall back to the primary submit/confirm
      // button when the account-linking iframe is localized outside English.
      let last = '', same = 0;
      const agreeBtn = () => btn(document, 'Agree and continue')
        || [...document.querySelectorAll('button[type="submit"], button[data-idom-class]')].reverse().find(b => live(b));
      const b = await until('Agree and continue', () => {
        const b = agreeBtn();
        if (!b) return null;
        document.scrollingElement.scrollTop = document.scrollingElement.scrollHeight;
        const r = b.getBoundingClientRect(), key = `${r.x},${r.y}`;
        same = key === last ? same + 1 : 0;
        last = key;
        return r.height > 0 && r.top >= 0 && r.bottom <= innerHeight && same >= 5 && b;
      });
      return { click: center(b) };
    }
    case 'linked': {
      const refused = await until('Google to accept', () => (
        review() ? 'continue' : connectorRefused() ? 'refused' : !linkFrame() && 'continue'
      ), 20000);
      return refused === 'refused' ? { problem: 'custom_app_refused' } : {};
    }
    case 'save': {
      // Usually a review dialog with Connect. Sometimes Gemini saves the entry without it.
      const d = await until('save dialog', () => review()
        || (!linkFrame() && !document.querySelector('[role=dialog]') && ours().length && 'saved')
        || (connectorRefused() && 'refused'), 30000);
      if (d === 'refused') return { problem: 'custom_app_refused' };
      if (d === 'saved') return { saved: true };
      // Gemini reads our tools before it enables the button: 10 to 16 s (2026-12-24).
      return { click: center(await until('save button', () => live(btn(d, 'Connect')), 60000)) };
    }
    case 'finish': { // -> { again, click } when the review dialog ignored Connect
      // Seen 2026-11-30: the dialog once stayed open after the Connect click.
      // Click again only when the dialog looks idle: no progress shown, Connect enabled.
      if (!await until('save dialog to close', () => !review(), 8000).then(() => true, () => false)) {
        const d = review(), busy = d && d.querySelector('[role=progressbar], mat-spinner, mat-progress-spinner, mat-progress-bar');
        const b = d && !busy && live(btn(d, 'Connect'));
        if (b) return { again: true, click: center(b) };
        await until('save dialog to close', () => !review());
      }
      await until('new entry', () => ours().length, 10000);
      // No way back to a chat here: after every successful connect the usage read goes through
      // Settings (also on this page) and ends on a new chat.
      return { entries: ours().length };
    }
  }
  throw new Error('unknown step ' + step);
}
