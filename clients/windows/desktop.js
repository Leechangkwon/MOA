(() => {
  'use strict';
  if (window !== window.top || location.origin !== 'https://moa.qaredi.com') return;
  const notify = (type, data = {}) => window.chrome.webview.postMessage({type, ...data});
  const get = async (path, background = true) => {
    const headers = background ? {'X-Qaredi-Background': '1'} : {};
    const response = await fetch(path, {
      credentials: 'same-origin', cache: 'no-store', redirect: 'error',
      headers, signal: AbortSignal.timeout(8000)
    });
    if (!response.ok) throw Error(String(response.status));
    return response.json();
  };
  const postSync = detail => {
    try {
      window.dispatchEvent(new CustomEvent('work:changed', {detail}));
      if (typeof BroadcastChannel === 'function') {
        const ch = new BroadcastChannel('moa:work-sync');
        ch.postMessage(Object.assign({ts: Date.now()}, detail || {}));
        ch.close();
      }
    } catch {}
  };
  let busy = false;
  let composing = false;
  window.chrome.webview.addEventListener('message', async ({data}) => {
    if (data?.type === 'changed') {
      window.dispatchEvent(new Event('work:changed'));
      return;
    }
    if (data?.type === 'compose' && !composing && location.pathname === '/community/my-tasks') {
      composing = true;
      for (let step = 0; step < 60; step++) {
        let dialog = document.querySelector('#work-new-task-dialog[open]');
        if (!dialog) {
          document.querySelector('button#my-tasks-add[data-work-new-task]')?.click();
          dialog = document.querySelector('#work-new-task-dialog[open]');
        }
        if (dialog) {
          dialog.addEventListener('close', () => { composing = false; notify('composeClosed'); }, {once: true});
          return;
        }
        await new Promise(resolve => setTimeout(resolve, 100));
      }
      composing = false;
      notify('composeUnavailable');
      return;
    }
    if (data?.type === 'trayCreateTask') {
      try {
        const me = await get('/tbox/api/me', false);
        if (typeof me.username !== 'string' || !me.username || typeof me.csrf_token !== 'string' || !me.csrf_token) {
          throw Error('로그인이 필요합니다.');
        }
        const payload = {my_tasks: true, title: String(data.title || '').trim()};
        if (data.due) payload.due = String(data.due);
        const headers = {'Content-Type': 'application/json', 'X-CSRF-Token': me.csrf_token};
        if (data.idempotencyKey) headers['X-Idempotency-Key'] = String(data.idempotencyKey);
        const res = await fetch('/community/api/pages', {
          method: 'POST', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
          headers, body: JSON.stringify(payload), signal: AbortSignal.timeout(10000)
        });
        const body = await res.json().catch(() => ({}));
        if (!res.ok) throw Error(body?.error || ('HTTP ' + res.status));
        const createdId = body?.page?.id ?? null;
        postSync({taskId: createdId});
        notify('trayTaskResult', {request: data.request, ok: true, createdId});
      } catch (err) {
        notify('trayTaskResult', {request: data.request, ok: false, error: err?.message || '작업을 저장하지 못했습니다.'});
      }
      return;
    }
    if (data?.type === 'trayCompleteTask') {
      try {
        const me = await get('/tbox/api/me', false);
        if (typeof me.username !== 'string' || !me.username || typeof me.csrf_token !== 'string' || !me.csrf_token) {
          throw Error('로그인이 필요합니다.');
        }
        const taskId = encodeURIComponent(String(data.taskId || ''));
        const res = await fetch('/community/api/pages/' + taskId + '/properties', {
          method: 'PATCH', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
          headers: {'Content-Type': 'application/json', 'X-CSRF-Token': me.csrf_token},
          body: JSON.stringify({status: 'done'}), signal: AbortSignal.timeout(10000)
        });
        const body = await res.json().catch(() => ({}));
        if (!res.ok) throw Error(body?.error || ('HTTP ' + res.status));
        postSync({taskId: data.taskId});
        notify('trayCompleteResult', {request: data.request, ok: true});
      } catch (err) {
        notify('trayCompleteResult', {request: data.request, ok: false, error: err?.message || '완료 처리하지 못했습니다.'});
      }
      return;
    }
    if (data?.type === 'markRead') {
      try {
        const id = Number(data.id);
        if (!Number.isInteger(id) || id <= 0) return;
        const me = await get('/tbox/api/me', false);
        if (typeof me.csrf_token !== 'string' || !me.csrf_token) return;
        await fetch('/community/api/notifications/' + encodeURIComponent(String(id)), {
          method: 'PATCH', credentials: 'same-origin', cache: 'no-store', redirect: 'error',
          headers: {'Content-Type': 'application/json', 'X-CSRF-Token': me.csrf_token},
          body: JSON.stringify({read: true}), signal: AbortSignal.timeout(5000)
        });
      } catch {}
      return;
    }
    if (data?.type !== 'inbox' || busy || !location.pathname.startsWith('/community')) return;
    busy = true;
    try {
      const me = await get('/tbox/api/me');
      if (typeof me.username !== 'string' || !me.username) throw Error('session');
      const reqs = [get('/community/api/notifications?limit=50')];
      if (data.includeTasks === true) reqs.push(get('/community/api/my-tasks?done=0').catch(() => null));
      const [feed, myTasks] = await Promise.all(reqs);
      const current = await get('/tbox/api/me');
      if (current.username !== me.username) throw Error('session changed');
      if (!Array.isArray(feed.notifications)) throw Error('feed');
      const items = feed.notifications.slice(0, 50).map(row => ({
        id: row.id,
        read: row.read === true,
        page: row.page?.id ?? null,
        comments: Boolean(row.comment_id),
        title: typeof row.page?.title === 'string' ? row.page.title : null
      }));
      const tasks = [];
      if (myTasks && Array.isArray(myTasks.buckets)) {
        for (const bucket of myTasks.buckets) {
          const bName = typeof bucket.name === 'string' && bucket.name ? bucket.name : (bucket.key || '');
          for (const row of (Array.isArray(bucket.items) ? bucket.items : [])) {
            const tid = row.public_id || row.id;
            if (!tid || tasks.length >= 30) continue;
            tasks.push({
              id: tid,
              title: String(row.title || '제목 없는 작업'),
              due: typeof row.due === 'string' ? row.due : null,
              bucket: String(bName),
              projectTitle: typeof row.project_title === 'string' ? row.project_title : (row.project?.title ?? null),
              status: typeof row.status === 'string' ? row.status : null
            });
          }
          if (tasks.length >= 30) break;
        }
      }
      notify('inbox', {request: data.request, user: me.username, items, tasks});
    } catch {
      notify('inboxUnavailable', {request: data.request});
    } finally { busy = false; }
  });
})();
