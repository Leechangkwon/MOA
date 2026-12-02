(() => {
  'use strict';
  if (window !== window.top || location.origin !== 'https://moa.qaredi.com') return;
  const notify = (type, data = {}) => window.chrome.webview.postMessage({type, ...data});
  const get = async path => {
    const response = await fetch(path, {
      credentials: 'same-origin', cache: 'no-store', redirect: 'error',
      headers: {'X-Qaredi-Background': '1'}, signal: AbortSignal.timeout(8000)
    });
    if (!response.ok) throw Error(String(response.status));
    return response.json();
  };
  let busy = false;
  let composing = false;
  window.chrome.webview.addEventListener('message', async ({data}) => {
    if (data?.type === 'changed') {
      dispatchEvent(new Event('work:changed'));
      return;
    }
    if (data?.type === 'compose' && !composing && location.pathname === '/community/my-tasks') {
      composing = true;
      // The server renders the button before the session check binds its handler.
      for (let step = 0; step < 60; step++) {
        const dialog = document.querySelector('#work-new-task-dialog[open]');
        if (dialog) {
          dialog.addEventListener('close', () => notify('composeClosed'), {once: true});
          return;
        }
        document.querySelector('button#my-tasks-add[data-work-new-task]')?.click();
        await new Promise(resolve => setTimeout(resolve, 200));
      }
      composing = false;
      notify('composeUnavailable');
      return;
    }
    if (data?.type !== 'inbox' || busy || !location.pathname.startsWith('/community/')) return;
    busy = true;
    try {
      const me = await get('/tbox/api/me');
      if (typeof me.username !== 'string' || !me.username) throw Error('session');
      const feed = await get('/community/api/notifications?limit=50');
      const current = await get('/tbox/api/me');
      if (current.username !== me.username) throw Error('session changed');
      if (!Array.isArray(feed.notifications)) throw Error('feed');
      // Only identifiers that the server let this user see cross into the Windows app.
      const items = feed.notifications.slice(0, 50).map(row => ({
        id: row.id, read: row.read === true, page: row.page?.id ?? null,
        comments: Boolean(row.comment_id)
      }));
      notify('inbox', {request: data.request, user: me.username, items});
    } catch {
      notify('inboxUnavailable', {request: data.request});
    } finally { busy = false; }
  });
})();
