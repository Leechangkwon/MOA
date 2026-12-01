/**
 * MOA Rust client runtime (strict CSP, zero inline/eval, textContent only).
 * - IME-safe Enter handling (Korean composition keyCode 229 / isComposing guard)
 * - Accessible validation announcements + focus on first invalid control
 * - M1 auth/TOTP/settings/activity + M2 folders/files/streaming-upload/preview/trash/share + theme polish
 */

let cachedCsrfToken = null;

async function ensureCsrfToken() {
  if (cachedCsrfToken) {
    return cachedCsrfToken;
  }
  const resp = await fetch('/tbox/api/me', { credentials: 'same-origin' });
  if (!resp.ok) {
    return null;
  }
  const data = await resp.json();
  cachedCsrfToken = data.csrf_token || null;
  return cachedCsrfToken;
}

function setMsg(text, isError = true) {
  const msg = document.getElementById('msg');
  if (!msg) return;
  msg.textContent = text || '';
  msg.dataset.kind = isError ? 'err' : 'ok';
}

function setFilesOk(text) {
  const okEl = document.getElementById('files-ok');
  if (!okEl) {
    if (text) setMsg(text, false);
    return;
  }
  okEl.textContent = text || '';
  okEl.hidden = !text;
}

function clearFeedback() {
  setMsg('', false);
  setFilesOk('');
}

async function withSubmitting(form, fn) {
  const submitBtn = form?.querySelector('button[type="submit"]');
  if (submitBtn) {
    submitBtn.disabled = true;
    submitBtn.setAttribute('aria-busy', 'true');
  }
  try {
    await fn();
  } finally {
    if (submitBtn) {
      submitBtn.disabled = false;
      submitBtn.removeAttribute('aria-busy');
    }
  }
}

function setFieldError(input, message) {
  const errEl = document.getElementById(`${input.id}-error`);
  input.setAttribute('aria-invalid', 'true');
  if (errEl) {
    errEl.textContent = message;
  }
}

function clearFieldError(input) {
  const errEl = document.getElementById(`${input.id}-error`);
  input.removeAttribute('aria-invalid');
  if (errEl) {
    errEl.textContent = '';
  }
}

function attachImeGuard(form) {
  let composing = false;
  form.addEventListener('compositionstart', () => {
    composing = true;
  });
  form.addEventListener('compositionend', () => {
    composing = false;
  });
  form.addEventListener('keydown', (event) => {
    if (event.key !== 'Enter') return;
    if (composing || event.isComposing || event.keyCode === 229) {
      event.preventDefault();
    }
  });
}

function validateFormControls(form) {
  const controls = Array.from(form.querySelectorAll('input, select, textarea'));
  let firstInvalid = null;
  for (const control of controls) {
    if (control.closest('[hidden]')) continue;
    if (!control.checkValidity()) {
      setFieldError(control, control.validationMessage || '입력 값을 확인해 주세요.');
      if (!firstInvalid) firstInvalid = control;
    } else {
      clearFieldError(control);
    }
  }
  if (firstInvalid) {
    firstInvalid.focus();
    setMsg('입력 오류가 있는 항목을 확인해 주세요.', true);
    return false;
  }
  return true;
}

function safeNextPath(raw) {
  if (typeof raw === 'string' && raw.startsWith('/') && !raw.startsWith('//')) {
    return raw;
  }
  return '/';
}

function initThemeToggles() {
  const buttons = Array.from(document.querySelectorAll('[data-moa-theme-toggle]'));
  if (buttons.length === 0) return;

  const isDarkNow = () => {
    const attr = document.documentElement.dataset.theme;
    if (attr === 'dark') return true;
    if (attr === 'light') return false;
    return window.matchMedia && window.matchMedia('(prefers-color-scheme: dark)').matches;
  };

  const syncLabels = () => {
    const dark = isDarkNow();
    for (const btn of buttons) {
      btn.textContent = dark ? '밝은 화면' : '어두운 화면';
    }
  };

  syncLabels();
  for (const btn of buttons) {
    btn.addEventListener('click', () => {
      const next = isDarkNow() ? 'light' : 'dark';
      document.documentElement.dataset.theme = next;
      const secureFlag = window.location.protocol === 'https:' ? '; Secure' : '';
      document.cookie = `qaredi_theme=${next}; Path=/; Max-Age=31536000; SameSite=Lax${secureFlag}`;
      syncLabels();
    });
  }
}

async function handleLoginSubmit(form) {
  if (!validateFormControls(form)) return;
  const username = form.elements.username.value.trim();
  const password = form.elements.password.value;
  const otpField = document.getElementById('otp-field');
  const otpInput = document.getElementById('otp');
  const otp = otpField && !otpField.hidden && otpInput ? otpInput.value.trim() : '';

  setMsg('', false);
  const body = otp ? { username, password, otp } : { username, password };
  const resp = await fetch('/tbox/api/login', {
    method: 'POST',
    credentials: 'same-origin',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(body),
  });
  const data = await resp.json().catch(() => ({ error: '응답을 처리할 수 없습니다' }));

  if (!resp.ok) {
    if (data.mfa_required && otpField && otpInput) {
      otpField.hidden = false;
      otpInput.required = true;
      otpInput.focus();
      setMsg(data.error || '2단계 인증 코드를 입력해 주세요.', true);
      return;
    }
    setMsg(data.error || '로그인에 실패했습니다.', true);
    return;
  }

  cachedCsrfToken = data.csrf_token || null;
  if (data.next === 'password_change' || data.next === 'mfa_setup') {
    window.location.assign('/tbox/settings');
    return;
  }
  const nextVal = form.elements.next ? form.elements.next.value : '/';
  window.location.assign(safeNextPath(nextVal));
}

async function handlePasswordSubmit(form) {
  if (!validateFormControls(form)) return;
  const csrf = await ensureCsrfToken();
  if (!csrf) {
    window.location.assign('/tbox/login');
    return;
  }
  const resp = await fetch('/tbox/api/me/password', {
    method: 'POST',
    credentials: 'same-origin',
    headers: {
      'Content-Type': 'application/json',
      'X-CSRF-Token': csrf,
    },
    body: JSON.stringify({
      current_password: form.elements.current_password.value,
      new_password: form.elements.new_password.value,
    }),
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) {
    setMsg(data.error || '비밀번호 변경에 실패했습니다.', true);
    return;
  }
  form.reset();
  setMsg('비밀번호가 변경되었습니다.', false);
}

async function handleMfaConfirmSubmit(form) {
  if (!validateFormControls(form)) return;
  const csrf = await ensureCsrfToken();
  if (!csrf) return;
  const resp = await fetch('/tbox/api/me/mfa/confirm', {
    method: 'POST',
    credentials: 'same-origin',
    headers: {
      'Content-Type': 'application/json',
      'X-CSRF-Token': csrf,
    },
    body: JSON.stringify({ code: form.elements.code.value.trim() }),
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) {
    setMsg(data.error || '2단계 인증 활성화에 실패했습니다.', true);
    return;
  }
  window.location.reload();
}

async function handleMfaDisableSubmit(form) {
  if (!validateFormControls(form)) return;
  const csrf = await ensureCsrfToken();
  if (!csrf) return;
  const resp = await fetch('/tbox/api/me/mfa/disable', {
    method: 'POST',
    credentials: 'same-origin',
    headers: {
      'Content-Type': 'application/json',
      'X-CSRF-Token': csrf,
    },
    body: JSON.stringify({
      password: form.elements.password.value,
      code: form.elements.code.value.trim(),
    }),
  });
  const data = await resp.json().catch(() => ({}));
  if (!resp.ok) {
    setMsg(data.error || '2단계 인증 해제에 실패했습니다.', true);
    return;
  }
  window.location.reload();
}

async function loadActivity(page) {
  const tbody = document.getElementById('activity-tbody');
  const prevBtn = document.getElementById('activity-prev');
  const nextBtn = document.getElementById('activity-next');
  const infoEl = document.getElementById('activity-page-info');
  if (!tbody) return;

  const resp = await fetch(`/tbox/api/activity?page=${page}`, { credentials: 'same-origin' });
  if (!resp.ok) {
    setMsg('활동 기록을 불러오지 못했습니다.', true);
    return;
  }
  const data = await resp.json();
  tbody.textContent = '';

  const items = Array.isArray(data.items) ? data.items : [];
  if (items.length === 0) {
    const tr = document.createElement('tr');
    const td = document.createElement('td');
    td.colSpan = 3;
    td.textContent = '기록된 활동이 없습니다.';
    tr.appendChild(td);
    tbody.appendChild(tr);
  } else {
    for (const item of items) {
      const tr = document.createElement('tr');
      const tdTime = document.createElement('td');
      const tdSummary = document.createElement('td');
      const tdResult = document.createElement('td');
      tdTime.textContent = new Date(item.happened_at).toLocaleString('ko-KR');
      tdSummary.textContent = item.summary || item.action || '';
      tdResult.textContent = item.result === 'allow' ? '성공' : item.result === 'deny' ? '거부' : '오류';
      tr.append(tdTime, tdSummary, tdResult);
      tbody.appendChild(tr);
    }
  }

  const totalPages = Math.max(1, Math.ceil((data.total || 0) / (data.per_page || 20)));
  if (infoEl) infoEl.textContent = `${page} / ${totalPages} 페이지`;
  if (prevBtn) {
    prevBtn.disabled = page <= 1;
    prevBtn.onclick = () => void loadActivity(page - 1);
  }
  if (nextBtn) {
    nextBtn.disabled = page >= totalPages;
    nextBtn.onclick = () => void loadActivity(page + 1);
  }
}

function formatBytes(bytes) {
  if (!Number.isFinite(bytes) || bytes < 0) return '-';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KB', 'MB', 'GB'];
  let val = bytes / 1024;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return `${val.toFixed(1)} ${units[idx]}`;
}

function levelLabel(level, teamName) {
  const map = {
    public: '전체 공개',
    internal: '사내 공유',
    team: teamName ? `팀(${teamName})` : '팀 전용',
    'admin-only': '관리자 전용',
    private: '개인',
  };
  return map[level] || level;
}

function initFilesWorkspace() {
  const filesState = {
    folderId: null,
    view: 'active',
    q: '',
    sort: 'created_at',
    dir: 'desc',
    page: 1,
    folders: [],
    teams: [],
  };

  const dialogIds = ['upload-dialog', 'folder-dialog', 'preview-dialog', 'edit-file-dialog', 'share-dialog'];
  for (const id of dialogIds) {
    const dlg = document.getElementById(id);
    if (!dlg) continue;
    dlg.addEventListener('click', (e) => {
      if (e.target === dlg) dlg.close();
    });
  }
  for (const closeBtn of document.querySelectorAll('[data-close-dialog]')) {
    closeBtn.addEventListener('click', () => {
      const target = document.getElementById(closeBtn.dataset.closeDialog || '');
      if (target) target.close();
    });
  }

  function populateTeamSelect(selectId, fieldId, level) {
    const sel = document.getElementById(selectId);
    const wrap = document.getElementById(fieldId);
    if (!sel || !wrap) return;
    sel.textContent = '';
    for (const t of filesState.teams) {
      const opt = document.createElement('option');
      opt.value = String(t.id);
      opt.textContent = t.name;
      sel.appendChild(opt);
    }
    wrap.hidden = level !== 'team';
  }

  function wireLevelTeamToggle(levelId, teamSelectId, teamFieldId) {
    const lvl = document.getElementById(levelId);
    if (!lvl) return;
    lvl.addEventListener('change', () => {
      populateTeamSelect(teamSelectId, teamFieldId, lvl.value);
    });
  }

  wireLevelTeamToggle('upload-level', 'upload-team', 'upload-team-field');
  wireLevelTeamToggle('folder-level-input', 'folder-team-input', 'folder-team-field');
  wireLevelTeamToggle('edit-file-level', 'edit-file-team', 'edit-file-team-field');

  function currentFolderObj() {
    return filesState.folders.find((f) => f.id === filesState.folderId) || null;
  }

  function renderBreadcrumbs() {
    const crumbsEl = document.getElementById('folder-crumbs');
    const titleEl = document.getElementById('q-location-title');
    if (!crumbsEl) return;
    crumbsEl.textContent = '';

    const chain = [];
    let cur = currentFolderObj();
    while (cur) {
      chain.unshift(cur);
      const pid = cur.parent_id;
      cur = pid ? filesState.folders.find((f) => f.id === pid) || null : null;
    }

    const rootBtn = document.createElement('button');
    rootBtn.type = 'button';
    rootBtn.className = 'btn btn--quiet btn--small';
    rootBtn.textContent = '루트';
    rootBtn.addEventListener('click', () => {
      filesState.folderId = null;
      filesState.page = 1;
      filesState.view = 'active';
      renderFolders();
      void loadFilesView();
    });
    crumbsEl.appendChild(rootBtn);

    for (const f of chain) {
      const sep = document.createElement('span');
      sep.textContent = '›';
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'btn btn--quiet btn--small';
      btn.textContent = f.name;
      btn.addEventListener('click', () => {
        filesState.folderId = f.id;
        filesState.page = 1;
        filesState.view = 'active';
        renderFolders();
        void loadFilesView();
      });
      crumbsEl.append(sep, btn);
    }

    if (titleEl) {
      if (filesState.view === 'trash') titleEl.textContent = '휴지통';
      else if (filesState.view === 'shares') titleEl.textContent = '내 공유 링크';
      else titleEl.textContent = chain.length > 0 ? chain[chain.length - 1].name : '전체 루트';
    }
  }

  function renderFolders() {
    renderBreadcrumbs();
    const listEl = document.getElementById('folder-list');
    const emptyEl = document.getElementById('folder-empty');
    const actionsEl = document.getElementById('folder-actions');
    const editBtn = document.getElementById('folder-edit-btn');
    const delBtn = document.getElementById('folder-delete-btn');
    if (!listEl) return;

    listEl.textContent = '';
    const children = filesState.folders.filter((f) => f.parent_id === filesState.folderId);
    if (emptyEl) emptyEl.hidden = children.length > 0;

    for (const fo of children) {
      const li = document.createElement('li');
      li.className = 'foldertree__item moa-folder-row';
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'btn btn--quiet btn--small moa-folder-btn';
      btn.textContent = `${fo.name} (${levelLabel(fo.access_level, fo.team_name)})`;
      if (fo.id === filesState.folderId) btn.setAttribute('aria-current', 'true');
      btn.addEventListener('click', () => {
        filesState.folderId = fo.id;
        filesState.page = 1;
        filesState.view = 'active';
        renderFolders();
        void loadFilesView();
      });
      li.appendChild(btn);
      listEl.appendChild(li);
    }

    const cur = currentFolderObj();
    if (actionsEl) {
      actionsEl.hidden = !cur || (!cur.can_edit && !cur.can_delete);
      if (editBtn) editBtn.hidden = !(cur && cur.can_edit);
      if (delBtn) delBtn.hidden = !(cur && cur.can_delete);
    }
  }

  async function refreshTeamsAndFolders() {
    const [teamsResp, foldersResp] = await Promise.all([
      fetch('/tbox/api/teams', { credentials: 'same-origin' }),
      fetch('/tbox/api/folders', { credentials: 'same-origin' }),
    ]);
    if (teamsResp.ok) {
      const td = await teamsResp.json();
      filesState.teams = Array.isArray(td.teams) ? td.teams : [];
    }
    if (foldersResp.ok) {
      const fd = await foldersResp.json();
      filesState.folders = Array.isArray(fd.folders) ? fd.folders : [];
    }
    renderFolders();
  }

  function makeActionButton(label, onClick, quiet = true) {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = quiet ? 'btn btn--quiet btn--small' : 'btn btn--small';
    btn.textContent = label;
    btn.addEventListener('click', onClick);
    return btn;
  }

  async function openPreviewModal(item) {
    const dlg = document.getElementById('preview-dialog');
    const titleEl = document.getElementById('preview-dialog-title');
    const box = document.getElementById('preview-content');
    const dlLink = document.getElementById('preview-download-link');
    if (!dlg || !box || !titleEl || !dlLink) return;

    titleEl.textContent = item.original_name;
    dlLink.href = `/tbox/api/files/${encodeURIComponent(item.public_id)}/download`;
    box.textContent = '미리보기를 불러오는 중입니다...';
    dlg.showModal();

    const resp = await fetch(`/tbox/api/files/${encodeURIComponent(item.public_id)}/preview`, {
      credentials: 'same-origin',
    });
    const data = await resp.json().catch(() => ({}));
    box.textContent = '';

    if (!resp.ok) {
      const p = document.createElement('p');
      p.textContent = data.error || '미리보기를 불러오지 못했습니다.';
      box.appendChild(p);
      return;
    }

    if (data.kind === 'image' && data.raw_url) {
      const img = document.createElement('img');
      img.className = 'moa-preview-img';
      img.src = data.raw_url;
      img.alt = item.original_name;
      box.appendChild(img);
    } else if (data.kind === 'pdf' && data.raw_url) {
      const frame = document.createElement('iframe');
      frame.className = 'moa-preview-pdf';
      frame.src = data.raw_url;
      frame.title = item.original_name;
      box.appendChild(frame);
    } else if (data.kind === 'audio' && data.raw_url) {
      const audio = document.createElement('audio');
      audio.className = 'moa-preview-audio';
      audio.controls = true;
      audio.src = data.raw_url;
      box.appendChild(audio);
    } else if (data.kind === 'text') {
      const pre = document.createElement('pre');
      pre.className = 'moa-preview-pre';
      pre.textContent = data.content || '';
      box.appendChild(pre);
    } else if (data.kind === 'table' && Array.isArray(data.rows)) {
      const tbl = document.createElement('table');
      tbl.className = 'moa-rust-table';
      const tbody = document.createElement('tbody');
      for (const row of data.rows) {
        const tr = document.createElement('tr');
        for (const cell of row) {
          const td = document.createElement('td');
          td.textContent = String(cell);
          tr.appendChild(td);
        }
        tbody.appendChild(tr);
      }
      tbl.appendChild(tbody);
      box.appendChild(tbl);
    } else {
      const p = document.createElement('p');
      p.textContent = data.message || '이 형식은 다운로드 후 확인해 주세요.';
      box.appendChild(p);
    }
  }

  function openEditFileModal(item) {
    const dlg = document.getElementById('edit-file-dialog');
    const idEl = document.getElementById('edit-file-id');
    const nameEl = document.getElementById('edit-file-name');
    const descEl = document.getElementById('edit-file-desc');
    const lvlEl = document.getElementById('edit-file-level');
    const folderEl = document.getElementById('edit-file-folder');
    if (!dlg || !idEl || !nameEl || !descEl || !lvlEl || !folderEl) return;

    idEl.value = item.public_id;
    nameEl.value = item.original_name;
    descEl.value = item.description || '';
    lvlEl.value = item.access_level;
    populateTeamSelect('edit-file-team', 'edit-file-team-field', item.access_level);
    const teamSel = document.getElementById('edit-file-team');
    if (teamSel && item.team_id) teamSel.value = String(item.team_id);

    folderEl.textContent = '';
    const rootOpt = document.createElement('option');
    rootOpt.value = '';
    rootOpt.textContent = '루트 (폴더 없음)';
    folderEl.appendChild(rootOpt);
    for (const fo of filesState.folders) {
      const opt = document.createElement('option');
      opt.value = String(fo.id);
      opt.textContent = `${'  '.repeat(Math.max(0, fo.depth - 1))}${fo.name}`;
      folderEl.appendChild(opt);
    }
    folderEl.value = item.folder_id ? String(item.folder_id) : '';
    dlg.showModal();
  }

  function openShareModal(item) {
    const dlg = document.getElementById('share-dialog');
    const idEl = document.getElementById('share-file-id');
    const nameEl = document.getElementById('share-file-name');
    const boxEl = document.getElementById('share-created-box');
    const urlEl = document.getElementById('share-created-url');
    if (!dlg || !idEl || !nameEl) return;

    idEl.value = item.public_id;
    nameEl.textContent = `대상 파일: ${item.original_name}`;
    if (boxEl) boxEl.hidden = true;
    if (urlEl) urlEl.textContent = '';
    dlg.showModal();
  }

  function setTableHeader(headers) {
    const thead = document.getElementById('files-thead');
    if (!thead) return;
    thead.textContent = '';
    const tr = document.createElement('tr');
    for (const text of headers) {
      const th = document.createElement('th');
      th.scope = 'col';
      th.textContent = text;
      tr.appendChild(th);
    }
    thead.appendChild(tr);
  }

  async function loadFilesView() {
    renderBreadcrumbs();
    const tbody = document.getElementById('files-body');
    const countEl = document.getElementById('q-location-count');
    const pageInfo = document.getElementById('page-info');
    const prevBtn = document.getElementById('page-prev');
    const nextBtn = document.getElementById('page-next');
    const searchForm = document.getElementById('search-form');
    if (!tbody) return;

    for (const tabBtn of document.querySelectorAll('[data-files-view]')) {
      const active = tabBtn.dataset.filesView === filesState.view;
      tabBtn.setAttribute('aria-pressed', active ? 'true' : 'false');
      tabBtn.classList.toggle('btn--plain', !active);
    }
    if (searchForm) searchForm.hidden = filesState.view !== 'active';

    if (filesState.view === 'shares') {
      setTableHeader(['파일', '횟수', '만료 시각', '상태', '작업']);
      const resp = await fetch('/tbox/api/shares', { credentials: 'same-origin' });
      const data = await resp.json().catch(() => ({}));
      tbody.textContent = '';
      const shares = Array.isArray(data.shares) ? data.shares : [];
      if (countEl) countEl.textContent = `${shares.length}개`;
      if (pageInfo) pageInfo.textContent = '1 / 1 페이지';
      if (prevBtn) prevBtn.disabled = true;
      if (nextBtn) nextBtn.disabled = true;

      if (shares.length === 0) {
        const tr = document.createElement('tr');
        const td = document.createElement('td');
        td.colSpan = 5;
        td.textContent = '생성한 공유 링크가 없습니다.';
        tr.appendChild(td);
        tbody.appendChild(tr);
        return;
      }

      for (const s of shares) {
        const tr = document.createElement('tr');
        const tdFile = document.createElement('td');
        tdFile.textContent = s.file_name;
        const tdCount = document.createElement('td');
        tdCount.textContent = `${s.download_count} / ${s.max_downloads}`;
        const tdExp = document.createElement('td');
        tdExp.textContent = new Date(s.expires_at).toLocaleString('ko-KR');
        const tdStat = document.createElement('td');
        const expired = new Date(s.expires_at).getTime() <= Date.now();
        tdStat.textContent = s.revoked_at
          ? '회수됨'
          : expired
            ? '만료됨'
            : s.download_count >= s.max_downloads
              ? '소진됨'
              : '사용 가능';
        const tdAct = document.createElement('td');
        if (!s.revoked_at) {
          tdAct.appendChild(
            makeActionButton('회수', async () => {
              const csrf = await ensureCsrfToken();
              if (!csrf) return;
              const r = await fetch(`/tbox/api/shares/${s.id}/revoke`, {
                method: 'POST',
                credentials: 'same-origin',
                headers: { 'X-CSRF-Token': csrf },
              });
              if (r.ok) {
                setFilesOk('공유 링크를 회수했습니다.');
                void loadFilesView();
              } else {
                setMsg('공유 링크 회수에 실패했습니다.', true);
              }
            }),
          );
        }
        tr.append(tdFile, tdCount, tdExp, tdStat, tdAct);
        tbody.appendChild(tr);
      }
      return;
    }

    if (filesState.view === 'trash') {
      setTableHeader(['이름', '크기', '등급', '올린 사람', '삭제 시각', '작업']);
      const resp = await fetch('/tbox/api/files/trash', { credentials: 'same-origin' });
      const data = await resp.json().catch(() => ({}));
      tbody.textContent = '';
      const items = Array.isArray(data.items) ? data.items : [];
      if (countEl) countEl.textContent = `${items.length}개`;
      if (pageInfo) pageInfo.textContent = '1 / 1 페이지';
      if (prevBtn) prevBtn.disabled = true;
      if (nextBtn) nextBtn.disabled = true;

      if (items.length === 0) {
        const tr = document.createElement('tr');
        const td = document.createElement('td');
        td.colSpan = 6;
        td.textContent = '휴지통이 비어 있습니다.';
        tr.appendChild(td);
        tbody.appendChild(tr);
        return;
      }

      for (const item of items) {
        const tr = document.createElement('tr');
        const tdName = document.createElement('td');
        tdName.textContent = item.original_name;
        const tdSize = document.createElement('td');
        tdSize.textContent = formatBytes(item.size_bytes);
        const tdLevel = document.createElement('td');
        tdLevel.textContent = levelLabel(item.access_level, item.team_name);
        const tdUp = document.createElement('td');
        tdUp.textContent = item.uploader_name || '';
        const tdDel = document.createElement('td');
        tdDel.textContent = item.deleted_at ? new Date(item.deleted_at).toLocaleString('ko-KR') : '-';
        const tdAct = document.createElement('td');
        tdAct.appendChild(
          makeActionButton('복구', async () => {
            const csrf = await ensureCsrfToken();
            if (!csrf) return;
            const r = await fetch(`/tbox/api/files/${encodeURIComponent(item.public_id)}/restore`, {
              method: 'POST',
              credentials: 'same-origin',
              headers: { 'X-CSRF-Token': csrf },
            });
            if (r.ok) {
              setFilesOk(`'${item.original_name}' 파일을 복구했습니다.`);
              void loadFilesView();
            } else {
              setMsg('파일 복구에 실패했습니다.', true);
            }
          }),
        );
        tr.append(tdName, tdSize, tdLevel, tdUp, tdDel, tdAct);
        tbody.appendChild(tr);
      }
      return;
    }

    setTableHeader(['이름', '크기', '등급', '올린 사람', '올린 시각', '작업']);
    const params = new URLSearchParams();
    if (filesState.folderId) params.set('folder', String(filesState.folderId));
    if (filesState.q) params.set('q', filesState.q);
    params.set('sort', filesState.sort);
    params.set('dir', filesState.dir);
    params.set('page', String(filesState.page));
    params.set('per_page', '50');

    const resp = await fetch(`/tbox/api/files?${params.toString()}`, { credentials: 'same-origin' });
    if (!resp.ok) {
      setMsg('파일 목록을 불러오지 못했습니다.', true);
      return;
    }
    const data = await resp.json();
    tbody.textContent = '';

    const items = Array.isArray(data.items) ? data.items : [];
    const total = data.total || 0;
    const totalPages = Math.max(1, Math.ceil(total / (data.per_page || 50)));
    if (countEl) countEl.textContent = `${total}개`;
    if (pageInfo) pageInfo.textContent = `${filesState.page} / ${totalPages} 페이지`;
    if (prevBtn) prevBtn.disabled = filesState.page <= 1;
    if (nextBtn) nextBtn.disabled = filesState.page >= totalPages;

    if (items.length === 0) {
      const tr = document.createElement('tr');
      const td = document.createElement('td');
      td.colSpan = 6;
      td.textContent = '표시할 파일이 없습니다.';
      tr.appendChild(td);
      tbody.appendChild(tr);
      return;
    }

    for (const item of items) {
      const tr = document.createElement('tr');
      const tdName = document.createElement('td');
      const strong = document.createElement('strong');
      strong.textContent = item.original_name;
      tdName.appendChild(strong);
      if (item.description) {
        const sub = document.createElement('div');
        sub.className = 'help';
        sub.textContent = item.description;
        tdName.appendChild(sub);
      }

      const tdSize = document.createElement('td');
      tdSize.textContent = formatBytes(item.size_bytes);

      const tdLevel = document.createElement('td');
      const badge = document.createElement('span');
      badge.className = 'moa-badge';
      badge.textContent = levelLabel(item.access_level, item.team_name);
      tdLevel.appendChild(badge);

      const tdUp = document.createElement('td');
      tdUp.textContent = item.uploader_name || '';

      const tdTime = document.createElement('td');
      tdTime.textContent = new Date(item.created_at).toLocaleString('ko-KR');

      const tdAct = document.createElement('td');
      tdAct.className = 'moa-file-actions';

      tdAct.appendChild(makeActionButton('보기', () => void openPreviewModal(item)));

      const dl = document.createElement('a');
      dl.className = 'btn btn--quiet btn--small';
      dl.href = `/tbox/api/files/${encodeURIComponent(item.public_id)}/download`;
      dl.textContent = '받기';
      tdAct.appendChild(dl);

      if (item.can_share) {
        tdAct.appendChild(makeActionButton('공유', () => openShareModal(item)));
      }
      if (item.can_edit) {
        tdAct.appendChild(makeActionButton('수정', () => openEditFileModal(item)));
      }
      if (item.can_delete) {
        tdAct.appendChild(
          makeActionButton('삭제', async () => {
            if (!window.confirm(`'${item.original_name}' 파일을 휴지통으로 옮길까요?`)) return;
            const csrf = await ensureCsrfToken();
            if (!csrf) return;
            const r = await fetch(`/tbox/api/files/${encodeURIComponent(item.public_id)}`, {
              method: 'DELETE',
              credentials: 'same-origin',
              headers: { 'X-CSRF-Token': csrf },
            });
            if (r.ok) {
              setFilesOk(`'${item.original_name}' 파일을 휴지통으로 이동했습니다.`);
              void loadFilesView();
            } else {
              const d = await r.json().catch(() => ({}));
              setMsg(d.error || '파일 삭제에 실패했습니다.', true);
            }
          }),
        );
      }

      tr.append(tdName, tdSize, tdLevel, tdUp, tdTime, tdAct);
      tbody.appendChild(tr);
    }
  }

  for (const tabBtn of document.querySelectorAll('[data-files-view]')) {
    tabBtn.addEventListener('click', () => {
      filesState.view = tabBtn.dataset.filesView || 'active';
      filesState.page = 1;
      clearFeedback();
      void loadFilesView();
    });
  }

  const searchForm = document.getElementById('search-form');
  if (searchForm) {
    searchForm.addEventListener('submit', (e) => {
      e.preventDefault();
      filesState.q = document.getElementById('search-q')?.value?.trim() || '';
      filesState.sort = document.getElementById('search-sort')?.value || 'created_at';
      filesState.dir = document.getElementById('search-dir')?.value || 'desc';
      filesState.page = 1;
      void loadFilesView();
    });
  }

  const prevBtn = document.getElementById('page-prev');
  const nextBtn = document.getElementById('page-next');
  if (prevBtn) {
    prevBtn.addEventListener('click', () => {
      if (filesState.page > 1) {
        filesState.page -= 1;
        void loadFilesView();
      }
    });
  }
  if (nextBtn) {
    nextBtn.addEventListener('click', () => {
      filesState.page += 1;
      void loadFilesView();
    });
  }

  const openUploadBtn = document.getElementById('open-upload-btn');
  if (openUploadBtn) {
    openUploadBtn.addEventListener('click', () => {
      const dlg = document.getElementById('upload-dialog');
      const form = document.getElementById('upload-form');
      const lvl = document.getElementById('upload-level');
      const label = document.getElementById('upload-drop-label');
      const prog = document.getElementById('upload-progress');
      if (form) form.reset();
      if (lvl) {
        const cur = currentFolderObj();
        lvl.value = cur ? cur.access_level : 'internal';
        populateTeamSelect('upload-team', 'upload-team-field', lvl.value);
        if (cur && cur.team_id) {
          const ts = document.getElementById('upload-team');
          if (ts) ts.value = String(cur.team_id);
        }
      }
      if (label) label.textContent = '이곳에 파일을 끌어오거나 클릭해 선택하세요 (최대 100MB).';
      if (prog) {
        prog.hidden = true;
        prog.value = 0;
      }
      if (dlg) dlg.showModal();
    });
  }

  const dropzone = document.getElementById('upload-dropzone');
  const fileInput = document.getElementById('upload-file-input');
  const dropLabel = document.getElementById('upload-drop-label');
  if (dropzone && fileInput) {
    dropzone.addEventListener('click', () => fileInput.click());
    dropzone.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        fileInput.click();
      }
    });
    fileInput.addEventListener('change', () => {
      const f = fileInput.files?.[0];
      if (dropLabel) {
        dropLabel.textContent = f ? `선택됨: ${f.name} (${formatBytes(f.size)})` : '파일을 선택해 주세요.';
      }
    });
    dropzone.addEventListener('dragover', (e) => {
      e.preventDefault();
      dropzone.classList.add('is-dragover');
    });
    dropzone.addEventListener('dragleave', () => {
      dropzone.classList.remove('is-dragover');
    });
    dropzone.addEventListener('drop', (e) => {
      e.preventDefault();
      dropzone.classList.remove('is-dragover');
      const dropped = e.dataTransfer?.files;
      if (dropped && dropped.length > 0) {
        const dt = new DataTransfer();
        dt.items.add(dropped[0]);
        fileInput.files = dt.files;
        if (dropLabel) {
          dropLabel.textContent = `선택됨: ${dropped[0].name} (${formatBytes(dropped[0].size)})`;
        }
      }
    });
  }

  const uploadForm = document.getElementById('upload-form');
  if (uploadForm) {
    attachImeGuard(uploadForm);
    uploadForm.addEventListener('submit', async (e) => {
      e.preventDefault();
      const file = fileInput?.files?.[0];
      if (!file) {
        setMsg('업로드할 파일을 선택해 주세요.', true);
        return;
      }
      const csrf = await ensureCsrfToken();
      if (!csrf) return;

      const fd = new FormData();
      fd.append('access_level', document.getElementById('upload-level')?.value || 'internal');
      const teamField = document.getElementById('upload-team-field');
      if (teamField && !teamField.hidden) {
        fd.append('team_id', document.getElementById('upload-team')?.value || '');
      }
      if (filesState.folderId) fd.append('folder_id', String(filesState.folderId));
      fd.append('description', document.getElementById('upload-desc')?.value?.trim() || '');
      fd.append('file', file);

      const prog = document.getElementById('upload-progress');
      const submitBtn = document.getElementById('upload-submit-btn');
      if (prog) {
        prog.hidden = false;
        prog.value = 0;
      }
      if (submitBtn) {
        submitBtn.disabled = true;
        submitBtn.setAttribute('aria-busy', 'true');
      }

      const xhr = new XMLHttpRequest();
      xhr.open('POST', '/tbox/api/files');
      xhr.withCredentials = true;
      xhr.setRequestHeader('X-CSRF-Token', csrf);
      xhr.upload.addEventListener('progress', (ev) => {
        if (ev.lengthComputable && prog) {
          prog.value = Math.round((ev.loaded / ev.total) * 100);
        }
      });
      xhr.addEventListener('load', () => {
        if (submitBtn) {
          submitBtn.disabled = false;
          submitBtn.removeAttribute('aria-busy');
        }
        let body = {};
        try {
          body = JSON.parse(xhr.responseText || '{}');
        } catch {
          body = {};
        }
        if (xhr.status >= 200 && xhr.status < 300) {
          document.getElementById('upload-dialog')?.close();
          clearFeedback();
          setFilesOk(`'${body.original_name || file.name}' 업로드를 완료했습니다.`);
          void loadFilesView();
        } else {
          setMsg(body.error || '파일 업로드에 실패했습니다.', true);
        }
      });
      xhr.addEventListener('error', () => {
        if (submitBtn) {
          submitBtn.disabled = false;
          submitBtn.removeAttribute('aria-busy');
        }
        setMsg('네트워크 오류로 업로드를 완료하지 못했습니다.', true);
      });
      xhr.send(fd);
    });
  }

  const folderNewBtn = document.getElementById('folder-new-btn');
  if (folderNewBtn) {
    folderNewBtn.addEventListener('click', () => {
      const dlg = document.getElementById('folder-dialog');
      const title = document.getElementById('folder-dialog-title');
      const idEl = document.getElementById('folder-edit-id');
      const nameEl = document.getElementById('folder-name-input');
      const lvlEl = document.getElementById('folder-level-input');
      if (title) title.textContent = '폴더 만들기';
      if (idEl) idEl.value = '';
      if (nameEl) nameEl.value = '';
      const cur = currentFolderObj();
      if (lvlEl) {
        lvlEl.value = cur ? cur.access_level : 'internal';
        populateTeamSelect('folder-team-input', 'folder-team-field', lvlEl.value);
      }
      if (dlg) dlg.showModal();
    });
  }

  const folderEditBtn = document.getElementById('folder-edit-btn');
  if (folderEditBtn) {
    folderEditBtn.addEventListener('click', () => {
      const cur = currentFolderObj();
      if (!cur) return;
      const dlg = document.getElementById('folder-dialog');
      const title = document.getElementById('folder-dialog-title');
      const idEl = document.getElementById('folder-edit-id');
      const nameEl = document.getElementById('folder-name-input');
      const lvlEl = document.getElementById('folder-level-input');
      if (title) title.textContent = '폴더 수정';
      if (idEl) idEl.value = String(cur.id);
      if (nameEl) nameEl.value = cur.name;
      if (lvlEl) {
        lvlEl.value = cur.access_level;
        populateTeamSelect('folder-team-input', 'folder-team-field', cur.access_level);
        if (cur.team_id) {
          const ts = document.getElementById('folder-team-input');
          if (ts) ts.value = String(cur.team_id);
        }
      }
      if (dlg) dlg.showModal();
    });
  }

  const folderDeleteBtn = document.getElementById('folder-delete-btn');
  if (folderDeleteBtn) {
    folderDeleteBtn.addEventListener('click', async () => {
      const cur = currentFolderObj();
      if (!cur) return;
      if (!window.confirm(`'${cur.name}' 빈 폴더를 삭제할까요?`)) return;
      const csrf = await ensureCsrfToken();
      if (!csrf) return;
      const resp = await fetch(`/tbox/api/folders/${cur.id}`, {
        method: 'DELETE',
        credentials: 'same-origin',
        headers: { 'X-CSRF-Token': csrf },
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        setMsg(data.error || '폴더 삭제에 실패했습니다.', true);
        return;
      }
      filesState.folderId = cur.parent_id || null;
      await refreshTeamsAndFolders();
      setFilesOk(`'${cur.name}' 폴더를 삭제했습니다.`);
      void loadFilesView();
    });
  }

  const folderForm = document.getElementById('folder-form');
  if (folderForm) {
    attachImeGuard(folderForm);
    folderForm.addEventListener('submit', async (e) => {
      e.preventDefault();
      await withSubmitting(folderForm, async () => {
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const editId = document.getElementById('folder-edit-id')?.value?.trim() || '';
        const name = document.getElementById('folder-name-input')?.value?.trim() || '';
        const level = document.getElementById('folder-level-input')?.value || 'internal';
        const teamWrap = document.getElementById('folder-team-field');
        const teamId =
          teamWrap && !teamWrap.hidden
            ? Number(document.getElementById('folder-team-input')?.value || '0') || null
            : null;

        const url = editId ? `/tbox/api/folders/${editId}` : '/tbox/api/folders';
        const method = editId ? 'PATCH' : 'POST';
        const payload = editId
          ? { name, access_level: level, team_id: teamId }
          : { parent_id: filesState.folderId, name, access_level: level, team_id: teamId };

        const resp = await fetch(url, {
          method,
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify(payload),
        });
        const data = await resp.json().catch(() => ({}));
        if (!resp.ok) {
          setMsg(data.error || '폴더 저장에 실패했습니다.', true);
          return;
        }
        document.getElementById('folder-dialog')?.close();
        await refreshTeamsAndFolders();
        setFilesOk(editId ? '폴더를 수정했습니다.' : '새 폴더를 만들었습니다.');
      });
    });
  }

  const editFileForm = document.getElementById('edit-file-form');
  if (editFileForm) {
    attachImeGuard(editFileForm);
    editFileForm.addEventListener('submit', async (e) => {
      e.preventDefault();
      await withSubmitting(editFileForm, async () => {
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const pid = document.getElementById('edit-file-id')?.value || '';
        const original_name = document.getElementById('edit-file-name')?.value?.trim() || '';
        const description = document.getElementById('edit-file-desc')?.value?.trim() || '';
        const access_level = document.getElementById('edit-file-level')?.value || 'internal';
        const teamWrap = document.getElementById('edit-file-team-field');
        const team_id =
          teamWrap && !teamWrap.hidden
            ? Number(document.getElementById('edit-file-team')?.value || '0') || null
            : null;
        const rawFolder = document.getElementById('edit-file-folder')?.value || '';
        const folder_id = rawFolder ? Number(rawFolder) : null;

        const resp = await fetch(`/tbox/api/files/${encodeURIComponent(pid)}`, {
          method: 'PATCH',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify({ original_name, description, access_level, team_id, folder_id }),
        });
        const data = await resp.json().catch(() => ({}));
        if (!resp.ok) {
          setMsg(data.error || '파일 정보 수정에 실패했습니다.', true);
          return;
        }
        document.getElementById('edit-file-dialog')?.close();
        setFilesOk('파일 정보를 수정했습니다.');
        void loadFilesView();
      });
    });
  }

  const shareForm = document.getElementById('share-form');
  if (shareForm) {
    attachImeGuard(shareForm);
    shareForm.addEventListener('submit', async (e) => {
      e.preventDefault();
      await withSubmitting(shareForm, async () => {
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const pid = document.getElementById('share-file-id')?.value || '';
        const expires_hours = Number(document.getElementById('share-hours')?.value || '24');
        const max_downloads = Number(document.getElementById('share-max-dl')?.value || '3');
        const reason_text = document.getElementById('share-reason')?.value?.trim() || null;

        const resp = await fetch(`/tbox/api/files/${encodeURIComponent(pid)}/share`, {
          method: 'POST',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify({ expires_hours, max_downloads, reason_text }),
        });
        const data = await resp.json().catch(() => ({}));
        if (!resp.ok) {
          setMsg(data.error || '공유 링크 발급에 실패했습니다.', true);
          return;
        }
        const box = document.getElementById('share-created-box');
        const urlEl = document.getElementById('share-created-url');
        if (urlEl) urlEl.textContent = data.share_url || data.share_path || '';
        if (box) box.hidden = false;
      });
    });
  }

  const shareCopyBtn = document.getElementById('share-copy-btn');
  if (shareCopyBtn) {
    shareCopyBtn.addEventListener('click', async () => {
      const url = document.getElementById('share-created-url')?.textContent?.trim() || '';
      if (!url || !navigator.clipboard?.writeText) {
        setMsg('공유 주소를 직접 선택해 복사해 주세요.', true);
        return;
      }
      try {
        await navigator.clipboard.writeText(url);
        setFilesOk('공유 링크를 클립보드에 복사했습니다.');
      } catch {
        setMsg('클립보드 복사에 실패했습니다.', true);
      }
    });
  }

  void (async () => {
    await refreshTeamsAndFolders();
    await loadFilesView();
  })();
}

document.addEventListener('DOMContentLoaded', () => {
  initThemeToggles();

  for (const form of document.querySelectorAll('form[data-moa-form]')) {
    const kind = form.dataset.moaForm;
    if (kind === 'upload' || kind === 'folder' || kind === 'edit-file' || kind === 'share') {
      continue;
    }
    attachImeGuard(form);
    for (const control of form.querySelectorAll('input, select, textarea')) {
      control.addEventListener('input', () => {
        if (control.validity.valid) clearFieldError(control);
      });
    }
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      if (kind === 'login') void withSubmitting(form, () => handleLoginSubmit(form));
      else if (kind === 'password') void withSubmitting(form, () => handlePasswordSubmit(form));
      else if (kind === 'mfa-confirm') void withSubmitting(form, () => handleMfaConfirmSubmit(form));
      else if (kind === 'mfa-disable') void withSubmitting(form, () => handleMfaDisableSubmit(form));
    });
  }

  for (const btn of document.querySelectorAll('[data-moa-logout]')) {
    btn.addEventListener('click', async () => {
      const csrf = await ensureCsrfToken();
      if (!csrf) {
        window.location.assign('/');
        return;
      }
      await fetch('/tbox/api/logout', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'X-CSRF-Token': csrf },
      });
      window.location.assign('/');
    });
  }

  const enrollBtn = document.getElementById('mfa-enroll-btn');
  if (enrollBtn) {
    enrollBtn.addEventListener('click', async () => {
      const csrf = await ensureCsrfToken();
      if (!csrf) return;
      const resp = await fetch('/tbox/api/me/mfa/enroll', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'X-CSRF-Token': csrf },
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        setMsg(data.error || '2단계 인증 QR 코드 발급에 실패했습니다.', true);
        return;
      }
      const box = document.getElementById('mfa-enroll-secret');
      const qrImg = document.getElementById('mfa-qr-img');
      const otpLink = document.getElementById('mfa-otpauth-link');
      const secEl = document.getElementById('mfa-secret-text');
      const uriEl = document.getElementById('mfa-uri-text');
      const confCode = document.getElementById('mfa-conf-code');
      if (qrImg && typeof data.qr_data_uri === 'string' && data.qr_data_uri.startsWith('data:image/svg+xml;base64,')) {
        qrImg.src = data.qr_data_uri;
      }
      if (otpLink && typeof data.otpauth_uri === 'string' && data.otpauth_uri.startsWith('otpauth://totp/')) {
        otpLink.href = data.otpauth_uri;
        otpLink.hidden = false;
      }
      if (secEl) secEl.textContent = data.secret || '';
      if (uriEl) uriEl.textContent = data.otpauth_uri || '';
      if (box) box.hidden = false;
      if (confCode) confCode.focus();
    });
  }

  const copySecretBtn = document.getElementById('mfa-copy-secret');
  if (copySecretBtn) {
    copySecretBtn.addEventListener('click', async () => {
      const sec = document.getElementById('mfa-secret-text')?.textContent?.trim() || '';
      if (!sec || !navigator.clipboard?.writeText) {
        setMsg('수동 비밀키를 직접 복사해 주세요.', true);
        return;
      }
      try {
        await navigator.clipboard.writeText(sec);
        setMsg('2단계 인증 비밀키를 클립보드에 복사했습니다.', false);
      } catch {
        setMsg('클립보드 복사에 실패했습니다. 수동 비밀키를 직접 복사해 주세요.', true);
      }
    });
  }

  const hcToggle = document.getElementById('hc-toggle');
  if (hcToggle) {
    hcToggle.addEventListener('change', async () => {
      const csrf = await ensureCsrfToken();
      if (!csrf) return;
      const resp = await fetch('/tbox/api/me/settings', {
        method: 'PATCH',
        credentials: 'same-origin',
        headers: {
          'Content-Type': 'application/json',
          'X-CSRF-Token': csrf,
        },
        body: JSON.stringify({ high_contrast: hcToggle.checked }),
      });
      if (resp.ok) {
        if (hcToggle.checked) {
          document.documentElement.setAttribute('data-contrast', 'high');
        } else {
          document.documentElement.removeAttribute('data-contrast');
        }
        setMsg('화면 설정이 저장되었습니다.', false);
      }
    });
  }

  if (document.body.dataset.page === 'activity') {
    void loadActivity(1);
  } else if (document.body.dataset.page === 'files') {
    initFilesWorkspace();
  } else if (document.body.dataset.page === 'reauth') {
    initReauthPage();
  } else if (document.body.dataset.page === 'admin') {
    initAdminHubPage();
  } else if (document.body.dataset.page === 'users') {
    initUsersPage();
  } else if (document.body.dataset.page === 'org') {
    initOrgPage();
  } else if (document.body.dataset.page === 'permissions') {
    initAdminPermissionsPage();
  } else if (document.body.dataset.page === 'audit') {
    initAuditPage();
  }
});

const ROLE_LABELS = {
  Admin: '관리자',
  Manager: '팀장',
  Employee: '직원',
  Guest: '손님',
};

const LEVEL_LABELS = {
  public: '공개',
  internal: '사내',
  team: '팀',
  'admin-only': '관리자',
  private: '개인',
};

function personLabel(displayName, username) {
  const n = typeof displayName === 'string' ? displayName.trim() : '';
  return n ? `${n} (${username || ''})` : String(username || '');
}

function roleLabel(role) {
  return ROLE_LABELS[role] ? `${ROLE_LABELS[role]} (${role})` : String(role || '');
}

function formatDateTime(iso) {
  if (!iso) return '-';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return String(iso);
  return d.toLocaleString('ko-KR');
}

function formatDateOnly(iso) {
  if (!iso) return '-';
  const m = String(iso).match(/^([0-9]{4}-[0-9]{2}-[0-9]{2})/);
  return m ? m[1] : formatDateTime(iso);
}

function bindDialogDismiss(dialogId, closeIds) {
  const dlg = document.getElementById(dialogId);
  if (!dlg) return null;
  dlg.addEventListener('click', (e) => {
    if (e.target === dlg) dlg.close();
  });
  for (const cid of closeIds) {
    document.getElementById(cid)?.addEventListener('click', () => dlg.close());
  }
  return dlg;
}

function redirectIfReauth(resp, data, toKey) {
  if (resp.status === 403 && data && data.next === 'reauth') {
    window.location.assign(`/tbox/reauth?to=${encodeURIComponent(toKey || '')}`);
    return true;
  }
  return false;
}

function showInlineMsg(elId, text, isError = true) {
  const el = document.getElementById(elId);
  if (!el) return;
  el.textContent = text || '';
  el.dataset.kind = isError ? 'err' : 'ok';
}

function initReauthPage() {
  const form = document.getElementById('reauth-form');
  if (!form) return;
  attachImeGuard(form);
  const toMap = {
    users: '/tbox/users',
    org: '/tbox/org',
    audit: '/tbox/audit',
    admin: '/tbox/admin',
    admin_permissions: '/tbox/admin/permissions',
  };
  form.addEventListener('submit', (e) => {
    e.preventDefault();
    void withSubmitting(form, async () => {
      showInlineMsg('reauth-msg', '', false);
      const pw = document.getElementById('reauth-password')?.value || '';
      const csrf = await ensureCsrfToken();
      if (!csrf) {
        window.location.assign('/tbox/login');
        return;
      }
      const resp = await fetch('/tbox/api/me/reauth', {
        method: 'POST',
        credentials: 'same-origin',
        headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
        body: JSON.stringify({ password: pw }),
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        showInlineMsg('reauth-msg', data.error || '비밀번호 확인에 실패했습니다.', true);
        return;
      }
      const key = form.dataset.to || '';
      window.location.assign(toMap[key] || '/tbox/admin');
    });
  });
}

function initAdminHubPage() {
  const badge = document.getElementById('admin-reauth');
  const tbody = document.getElementById('admin-shares');
  const empty = document.getElementById('admin-shares-empty');

  void (async () => {
    const meResp = await fetch('/tbox/api/me', { credentials: 'same-origin' });
    if (meResp.ok) {
      const me = await meResp.json().catch(() => ({}));
      if (badge) {
        badge.textContent = me.reauth_fresh ? '재인증 유효 (15분)' : '재인증 필요';
      }
    }

    const resp = await fetch('/tbox/api/admin/shares', { credentials: 'same-origin' });
    const data = await resp.json().catch(() => ({}));
    if (redirectIfReauth(resp, data, 'admin')) return;
    if (!resp.ok) {
      setMsg(data.error || '공유 링크 목록을 불러오지 못했습니다.', true);
      return;
    }
    const links = Array.isArray(data.links) ? data.links : [];
    if (!tbody) return;
    tbody.textContent = '';
    if (empty) empty.hidden = links.length > 0;
    const statusMap = {
      active: '활성',
      revoked: '회수됨',
      expired: '만료됨',
      exhausted: '횟수 소진',
    };
    for (const row of links) {
      const tr = document.createElement('tr');
      const c1 = document.createElement('td');
      const c2 = document.createElement('td');
      const c3 = document.createElement('td');
      const c4 = document.createElement('td');
      const c5 = document.createElement('td');
      c1.textContent = row.file_name || '';
      c2.textContent = row.issued_by || '';
      c3.textContent = statusMap[row.status] || row.status || '';
      c4.textContent = `${row.download_count} / ${row.max_downloads}`;
      c5.textContent = formatDateTime(row.expires_at);
      tr.append(c1, c2, c3, c4, c5);
      tbody.appendChild(tr);
    }
  })();
}

function initUsersPage() {
  const state = { page: 1, teams: [], selectedUser: null, reasonMode: null };

  const createDlg = bindDialogDismiss('user-create-dialog', ['user-create-dialog-x', 'user-create-dialog-close']);
  const manageDlg = bindDialogDismiss('user-manage-dialog', ['um-x', 'um-close']);
  const editDlg = bindDialogDismiss('user-edit', ['ue-x', 'ue-cancel']);
  const renameDlg = bindDialogDismiss('user-rename', ['ur-x', 'ur-cancel']);
  const reasonDlg = bindDialogDismiss('reason-dialog', ['rd-x', 'rd-cancel']);
  const tempPwDlg = bindDialogDismiss('temp-pw-dialog', ['tp-x', 'tp-close']);

  function showTempPasswordModal(val, msg) {
    const valEl = document.getElementById('tp-value');
    if (valEl) valEl.textContent = val || '';
    if (msg) setMsg(msg, false);
    tempPwDlg?.showModal();
  }

  document.getElementById('tp-copy')?.addEventListener('click', async () => {
    const txt = document.getElementById('tp-value')?.textContent?.trim() || '';
    if (!txt || !navigator.clipboard?.writeText) return;
    try {
      await navigator.clipboard.writeText(txt);
      setMsg('임시 비밀번호를 클립보드에 복사했습니다.', false);
    } catch {
      setMsg('복사에 실패했습니다. 직접 선택해 복사하세요.', true);
    }
  });

  function fillTeamSelect(selId, selectedVal) {
    const sel = document.getElementById(selId);
    if (!sel) return;
    sel.textContent = '';
    const none = document.createElement('option');
    none.value = '';
    none.textContent = '— 팀 없음 —';
    sel.appendChild(none);
    for (const t of state.teams) {
      if (t.is_active === false) continue;
      const opt = document.createElement('option');
      opt.value = String(t.id);
      opt.textContent = t.name;
      sel.appendChild(opt);
    }
    sel.value = selectedVal ? String(selectedVal) : '';
  }

  async function loadTeamsAndUsers() {
    const tResp = await fetch('/tbox/api/teams', { credentials: 'same-origin' });
    if (tResp.ok) {
      const tData = await tResp.json().catch(() => ({}));
      state.teams = Array.isArray(tData.teams) ? tData.teams : [];
    }
    const uResp = await fetch(`/tbox/api/users?page=${state.page}`, { credentials: 'same-origin' });
    const uData = await uResp.json().catch(() => ({}));
    if (redirectIfReauth(uResp, uData, 'users')) return;
    if (!uResp.ok) {
      setMsg(uData.error || '계정 목록을 불러오지 못했습니다.', true);
      return;
    }

    const users = Array.isArray(uData.users) ? uData.users : [];
    const tbody = document.getElementById('users-body');
    const empty = document.getElementById('users-empty');
    if (tbody) {
      tbody.textContent = '';
      if (empty) empty.hidden = users.length > 0;
      for (const u of users) {
        const tr = document.createElement('tr');
        const tdId = document.createElement('td');
        const tdName = document.createElement('td');
        const tdRole = document.createElement('td');
        const tdTeam = document.createElement('td');
        const tdActive = document.createElement('td');
        const tdExp = document.createElement('td');
        const tdMfa = document.createElement('td');
        const tdCreated = document.createElement('td');
        const tdAct = document.createElement('td');

        tdId.textContent = String(u.id);
        tdName.textContent = personLabel(u.display_name, u.username) + (u.is_self ? ' (나)' : '');
        tdRole.textContent = roleLabel(u.role);
        tdTeam.textContent = u.team_name || '-';
        tdActive.textContent = u.is_active ? (u.is_locked ? '잠금됨' : '활성') : '비활성';
        tdExp.textContent = u.expires_at ? `${formatDateOnly(u.expires_at)}${u.is_expired ? ' (만료)' : ''}` : '-';
        tdMfa.textContent = u.mfa_enabled ? '켜짐' : '꺼짐';
        tdCreated.textContent = formatDateOnly(u.created_at);

        const manageBtn = document.createElement('button');
        manageBtn.type = 'button';
        manageBtn.className = 'btn btn--quiet btn--small';
        manageBtn.textContent = '관리';
        manageBtn.addEventListener('click', () => openManageDialog(u));
        tdAct.appendChild(manageBtn);

        tr.append(tdId, tdName, tdRole, tdTeam, tdActive, tdExp, tdMfa, tdCreated, tdAct);
        tbody.appendChild(tr);
      }
    }

    const totalPages = Math.max(1, Math.ceil((uData.total || 0) / (uData.per_page || 50)));
    const info = document.getElementById('page-info');
    if (info) info.textContent = `${state.page} / ${totalPages} 페이지 (총 ${uData.total || 0}명)`;
    const prev = document.getElementById('page-prev');
    const next = document.getElementById('page-next');
    if (prev) prev.disabled = state.page <= 1;
    if (next) next.disabled = state.page >= totalPages;
  }

  document.getElementById('page-prev')?.addEventListener('click', () => {
    if (state.page > 1) {
      state.page -= 1;
      void loadTeamsAndUsers();
    }
  });
  document.getElementById('page-next')?.addEventListener('click', () => {
    state.page += 1;
    void loadTeamsAndUsers();
  });

  document.getElementById('user-create-open')?.addEventListener('click', () => {
    document.getElementById('user-create-form')?.reset();
    fillTeamSelect('u-team', '');
    showInlineMsg('user-create-msg', '', false);
    createDlg?.showModal();
  });

  const createForm = document.getElementById('user-create-form');
  if (createForm) {
    attachImeGuard(createForm);
    createForm.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(createForm, async () => {
        showInlineMsg('user-create-msg', '', false);
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const username = document.getElementById('u-username')?.value?.trim() || '';
        const displayNameRaw = document.getElementById('u-name')?.value || '';
        const role = document.getElementById('u-role')?.value || 'Employee';
        const teamRaw = document.getElementById('u-team')?.value || '';
        const expRaw = document.getElementById('u-expires')?.value || '';
        const reason = document.getElementById('u-reason')?.value?.trim() || '';

        const payload = {
          username,
          display_name: displayNameRaw.trim() ? displayNameRaw.trim() : null,
          role,
          team_id: teamRaw ? Number(teamRaw) : null,
          expires_at: expRaw || null,
          reason_text: reason,
        };
        const resp = await fetch('/tbox/api/users', {
          method: 'POST',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify(payload),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'users')) return;
        if (!resp.ok) {
          showInlineMsg('user-create-msg', data.error || '계정 생성에 실패했습니다.', true);
          return;
        }
        createDlg?.close();
        await loadTeamsAndUsers();
        showTempPasswordModal(data.temp_password, `${data.username} 계정을 생성했습니다.`);
      });
    });
  }

  function openManageDialog(u) {
    state.selectedUser = u;
    const sub = document.getElementById('um-sub');
    if (sub) sub.textContent = `${personLabel(u.display_name, u.username)} · ${roleLabel(u.role)}`;
    const facts = document.getElementById('user-manage-facts');
    if (facts) {
      facts.textContent = '';
      const pairs = [
        ['아이디', u.username],
        ['역할', roleLabel(u.role)],
        ['팀', u.team_name || '없음'],
        ['상태', u.is_active ? '활성' : '비활성'],
        ['만료일', u.expires_at ? formatDateOnly(u.expires_at) : '없음'],
        ['2단계 인증', u.mfa_enabled ? '켜짐' : '꺼짐'],
      ];
      for (const [k, v] of pairs) {
        const box = document.createElement('div');
        const dt = document.createElement('span');
        dt.className = 'field__label';
        dt.textContent = k;
        const dd = document.createElement('strong');
        dd.textContent = v;
        box.append(dt, dd);
        facts.appendChild(box);
      }
    }
    const selfNote = document.getElementById('um-self');
    if (selfNote) selfNote.hidden = !u.is_self;
    for (const btn of document.querySelectorAll('[data-user-action]')) {
      btn.hidden = Boolean(u.is_self);
    }
    const activeTitle = document.getElementById('um-active-title');
    const activeDesc = document.getElementById('um-active-desc');
    if (activeTitle) activeTitle.textContent = u.is_active ? '비활성화' : '다시 활성화';
    if (activeDesc) {
      activeDesc.textContent = u.is_active
        ? '그 사람은 바로 로그인할 수 없게 됩니다. 사유가 필요하고, 다시 활성화할 수 있습니다.'
        : '계정을 다시 활성화해 로그인을 허용합니다. 사유가 필요합니다.';
    }
    manageDlg?.showModal();
  }

  for (const btn of document.querySelectorAll('[data-user-action]')) {
    btn.addEventListener('click', () => {
      const u = state.selectedUser;
      if (!u) return;
      manageDlg?.close();
      const action = btn.dataset.userAction;
      if (action === 'edit') {
        document.getElementById('ue-name').value = u.display_name || '';
        document.getElementById('ue-role').value = u.role;
        fillTeamSelect('ue-team', u.team_id);
        document.getElementById('ue-expires').value = u.expires_at ? formatDateOnly(u.expires_at) : '';
        document.getElementById('ue-reason').value = '';
        showInlineMsg('ue-msg', '', false);
        editDlg?.showModal();
      } else if (action === 'username') {
        document.getElementById('ur-username').value = u.username;
        document.getElementById('ur-reason').value = '';
        showInlineMsg('ur-msg', '', false);
        renameDlg?.showModal();
      } else if (action === 'password' || action === 'mfa' || action === 'active') {
        state.reasonMode = action;
        const title = document.getElementById('rd-title');
        const lead = document.getElementById('rd-lead');
        const submit = document.getElementById('rd-submit');
        if (action === 'password') {
          if (title) title.textContent = '임시 비밀번호 재발급';
          if (lead) lead.textContent = `${u.username} 의 새 임시 비밀번호를 만들고 기존 세션을 모두 끊습니다.`;
          if (submit) submit.textContent = '재발급하기';
        } else if (action === 'mfa') {
          if (title) title.textContent = '2단계 인증 초기화';
          if (lead) lead.textContent = `${u.username} 의 2단계 인증을 초기화하고 다음 로그인에서 다시 등록하게 합니다.`;
          if (submit) submit.textContent = '초기화하기';
        } else {
          if (title) title.textContent = u.is_active ? '계정 비활성화' : '계정 활성화';
          if (lead) lead.textContent = u.is_active ? `${u.username} 계정을 비활성화합니다.` : `${u.username} 계정을 다시 활성화합니다.`;
          if (submit) submit.textContent = u.is_active ? '비활성화하기' : '활성화하기';
        }
        document.getElementById('rd-reason').value = '';
        showInlineMsg('rd-msg', '', false);
        reasonDlg?.showModal();
      }
    });
  }

  const editForm = document.getElementById('user-edit-form');
  if (editForm) {
    attachImeGuard(editForm);
    editForm.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(editForm, async () => {
        const u = state.selectedUser;
        if (!u) return;
        showInlineMsg('ue-msg', '', false);
        const reason = document.getElementById('ue-reason')?.value?.trim() || '';
        if (!reason) {
          showInlineMsg('ue-msg', '사유를 입력하세요.', true);
          return;
        }
        const nextName = document.getElementById('ue-name')?.value?.trim() || null;
        const nextRole = document.getElementById('ue-role')?.value || u.role;
        const teamRaw = document.getElementById('ue-team')?.value || '';
        const nextTeam = teamRaw ? Number(teamRaw) : null;
        const expRaw = document.getElementById('ue-expires')?.value || '';
        const payload = { reason_text: reason };
        if ((nextName || null) !== (u.display_name || null)) payload.display_name = nextName;
        if (nextRole !== u.role) payload.role = nextRole;
        if (nextTeam !== (u.team_id || null)) payload.team_id = nextTeam;
        const origExp = u.expires_at ? formatDateOnly(u.expires_at) : '';
        if (expRaw !== origExp) payload.expires_at = expRaw || null;
        if (Object.keys(payload).length <= 1) {
          showInlineMsg('ue-msg', '바뀐 칸이 없습니다.', true);
          return;
        }
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const resp = await fetch(`/tbox/api/users/${u.id}`, {
          method: 'PATCH',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify(payload),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'users')) return;
        if (!resp.ok) {
          showInlineMsg('ue-msg', data.error || '계정 변경에 실패했습니다.', true);
          return;
        }
        editDlg?.close();
        setMsg(`${data.username} 계정을 변경했습니다.`, false);
        await loadTeamsAndUsers();
      });
    });
  }

  const renameForm = document.getElementById('user-rename-form');
  if (renameForm) {
    attachImeGuard(renameForm);
    renameForm.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(renameForm, async () => {
        const u = state.selectedUser;
        if (!u) return;
        showInlineMsg('ur-msg', '', false);
        const newUsername = document.getElementById('ur-username')?.value?.trim() || '';
        const reason = document.getElementById('ur-reason')?.value?.trim() || '';
        if (!newUsername || !reason) {
          showInlineMsg('ur-msg', '새 아이디와 사유를 입력하세요.', true);
          return;
        }
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const resp = await fetch(`/tbox/api/users/${u.id}`, {
          method: 'PATCH',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify({ username: newUsername, reason_text: reason }),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'users')) return;
        if (!resp.ok) {
          showInlineMsg('ur-msg', data.error || '아이디 변경에 실패했습니다.', true);
          return;
        }
        renameDlg?.close();
        setMsg(`아이디를 ${data.username} 로 변경했습니다.`, false);
        await loadTeamsAndUsers();
      });
    });
  }

  const reasonForm = document.getElementById('reason-form');
  if (reasonForm) {
    attachImeGuard(reasonForm);
    reasonForm.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(reasonForm, async () => {
        const u = state.selectedUser;
        const mode = state.reasonMode;
        if (!u || !mode) return;
        showInlineMsg('rd-msg', '', false);
        const reason = document.getElementById('rd-reason')?.value?.trim() || '';
        if (!reason) {
          showInlineMsg('rd-msg', '사유를 입력하세요.', true);
          return;
        }
        const csrf = await ensureCsrfToken();
        if (!csrf) return;

        let url = `/tbox/api/users/${u.id}`;
        let method = 'PATCH';
        let body = { is_active: !u.is_active, reason_text: reason };
        if (mode === 'password') {
          url = `/tbox/api/users/${u.id}/password/reset`;
          method = 'POST';
          body = { reason_text: reason };
        } else if (mode === 'mfa') {
          url = `/tbox/api/users/${u.id}/mfa/reset`;
          method = 'POST';
          body = { reason_text: reason };
        }

        const resp = await fetch(url, {
          method,
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify(body),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'users')) return;
        if (!resp.ok) {
          showInlineMsg('rd-msg', data.error || '요청을 처리하지 못했습니다.', true);
          return;
        }
        reasonDlg?.close();
        await loadTeamsAndUsers();
        if (mode === 'password') {
          showTempPasswordModal(data.temp_password, `${u.username} 의 임시 비밀번호를 재발급했습니다.`);
        } else if (mode === 'mfa') {
          setMsg(`${u.username} 의 2단계 인증을 초기화했습니다.`, false);
        } else {
          setMsg(`${u.username} 계정을 ${u.is_active ? '비활성화' : '활성화'}했습니다.`, false);
        }
      });
    });
  }

  void loadTeamsAndUsers();
}

function initOrgPage() {
  const state = { teams: [], selectedTeamId: null, users: [] };
  const tcDlg = bindDialogDismiss('team-create-dialog', ['tc-x', 'tc-cancel']);
  const trDlg = bindDialogDismiss('team-rename-dialog', ['tr-x', 'tr-cancel']);
  const taDlg = bindDialogDismiss('team-assign-dialog', ['ta-x', 'ta-cancel']);
  const tdDlg = bindDialogDismiss('team-active-dialog', ['td-x', 'td-cancel']);

  function selectedTeam() {
    return state.teams.find((t) => t.id === state.selectedTeamId) || null;
  }

  async function loadOrgData() {
    const [teamsResp, permsResp, usersResp] = await Promise.all([
      fetch('/tbox/api/org/teams', { credentials: 'same-origin' }),
      fetch('/tbox/api/org/permissions', { credentials: 'same-origin' }),
      fetch('/tbox/api/users?page=1', { credentials: 'same-origin' }),
    ]);

    const tData = await teamsResp.json().catch(() => ({}));
    if (redirectIfReauth(teamsResp, tData, 'org')) return;
    if (!teamsResp.ok) {
      setMsg(tData.error || '팀 목록을 불러오지 못했습니다.', true);
      return;
    }
    state.teams = Array.isArray(tData.teams) ? tData.teams : [];

    if (usersResp.ok) {
      const uData = await usersResp.json().catch(() => ({}));
      state.users = Array.isArray(uData.users) ? uData.users : [];
    }

    renderTeamCards();
    if (state.selectedTeamId && selectedTeam()) {
      await loadTeamDetail(state.selectedTeamId);
    } else if (state.teams.length > 0) {
      await loadTeamDetail(state.teams[0].id);
    }

    if (permsResp.ok) {
      const pData = await permsResp.json().catch(() => ({}));
      renderReadonlyMatrix(pData.permissions || [], pData.rules || []);
    }
  }

  function renderTeamCards() {
    const wrap = document.getElementById('org-teams');
    const empty = document.getElementById('org-teams-empty');
    if (!wrap) return;
    wrap.textContent = '';
    if (empty) empty.hidden = state.teams.length > 0;
    for (const t of state.teams) {
      const btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'card card--link';
      if (t.id === state.selectedTeamId) btn.classList.add('moa-team-card-active');
      const body = document.createElement('span');
      body.className = 'card__body';
      const title = document.createElement('strong');
      title.className = 'card__title';
      title.textContent = `${t.name} ${t.is_active ? '(활성)' : '(비활성)'}`;
      const desc = document.createElement('span');
      desc.className = 'card__desc';
      desc.textContent = `구성원 ${t.member_count}명 · 팀장 ${t.manager_count}명 · 파일 ${t.file_count}개`;
      body.append(title, desc);
      btn.appendChild(body);
      btn.addEventListener('click', () => {
        void loadTeamDetail(t.id);
      });
      wrap.appendChild(btn);
    }
  }

  async function loadTeamDetail(teamId) {
    state.selectedTeamId = teamId;
    renderTeamCards();
    const resp = await fetch(`/tbox/api/org/teams/${teamId}/members`, { credentials: 'same-origin' });
    const data = await resp.json().catch(() => ({}));
    if (redirectIfReauth(resp, data, 'org')) return;
    if (!resp.ok) {
      setMsg(data.error || '팀 상세를 불러오지 못했습니다.', true);
      return;
    }
    const t = data.team;
    const none = document.getElementById('org-detail-none');
    const detail = document.getElementById('org-detail');
    if (none) none.hidden = true;
    if (detail) detail.hidden = false;

    const nameEl = document.getElementById('org-detail-name');
    const badgeEl = document.getElementById('org-detail-badge');
    const metaEl = document.getElementById('org-detail-meta');
    const toggleBtn = document.getElementById('org-toggle');
    if (nameEl) nameEl.textContent = t.name;
    if (badgeEl) badgeEl.textContent = t.is_active ? '활성' : '비활성';
    const full = selectedTeam();
    if (metaEl && full) metaEl.textContent = `생성 ${formatDateOnly(full.created_at)} · 변경 ${formatDateOnly(full.updated_at)}`;
    if (toggleBtn) toggleBtn.textContent = t.is_active ? '비활성화' : '재활성화';

    const tbody = document.getElementById('org-members');
    const empty = document.getElementById('org-members-empty');
    const members = Array.isArray(data.members) ? data.members : [];
    if (tbody) {
      tbody.textContent = '';
      if (empty) empty.hidden = members.length > 0;
      for (const m of members) {
        const tr = document.createElement('tr');
        const tdUser = document.createElement('td');
        const tdRole = document.createElement('td');
        const tdStat = document.createElement('td');
        const tdMove = document.createElement('td');
        tdUser.textContent = personLabel(m.display_name, m.username);
        tdRole.textContent = roleLabel(m.role);
        tdStat.textContent = m.is_active ? '활성' : '비활성';

        const moveBtn = document.createElement('button');
        moveBtn.type = 'button';
        moveBtn.className = 'btn btn--quiet btn--small';
        moveBtn.textContent = '다른 팀으로…';
        moveBtn.addEventListener('click', () => openAssignModal(m.id));
        tdMove.appendChild(moveBtn);

        tr.append(tdUser, tdRole, tdStat, tdMove);
        tbody.appendChild(tr);
      }
    }
  }

  function renderReadonlyMatrix(perms, rules) {
    const readBody = document.getElementById('org-matrix-read');
    const upBody = document.getElementById('org-matrix-upload');
    const rulesEl = document.getElementById('org-matrix-rules');
    const roles = ['Admin', 'Manager', 'Employee', 'Guest'];
    const levels = ['public', 'internal', 'team', 'admin-only'];
    const map = new Map();
    for (const p of perms) map.set(`${p.role}|${p.access_level}`, p);

    const fill = (tbody, flag) => {
      if (!tbody) return;
      tbody.textContent = '';
      for (const r of roles) {
        const tr = document.createElement('tr');
        const th = document.createElement('th');
        th.scope = 'row';
        th.textContent = roleLabel(r);
        tr.appendChild(th);
        for (const l of levels) {
          const td = document.createElement('td');
          const cell = map.get(`${r}|${l}`);
          td.textContent = cell && cell[flag] ? '✓' : '—';
          tr.appendChild(td);
        }
        tbody.appendChild(tr);
      }
    };
    fill(readBody, 'can_read');
    fill(upBody, 'can_upload');
    if (rulesEl) {
      rulesEl.textContent = '';
      for (const line of rules) {
        const li = document.createElement('li');
        li.textContent = line;
        rulesEl.appendChild(li);
      }
    }
  }

  function openAssignModal(preselectUserId) {
    const uSel = document.getElementById('ta-user');
    const tSel = document.getElementById('ta-team');
    if (uSel) {
      uSel.textContent = '';
      for (const u of state.users) {
        if (!u.is_active || u.role === 'Guest') continue;
        const opt = document.createElement('option');
        opt.value = String(u.id);
        opt.textContent = `${personLabel(u.display_name, u.username)} (${u.team_name || '팀 없음'})`;
        uSel.appendChild(opt);
      }
      if (preselectUserId) uSel.value = String(preselectUserId);
    }
    if (tSel) {
      tSel.textContent = '';
      const noneOpt = document.createElement('option');
      noneOpt.value = '';
      noneOpt.textContent = '— 팀 없음 —';
      tSel.appendChild(noneOpt);
      for (const t of state.teams) {
        if (!t.is_active) continue;
        const opt = document.createElement('option');
        opt.value = String(t.id);
        opt.textContent = t.name;
        tSel.appendChild(opt);
      }
      if (state.selectedTeamId && selectedTeam()?.is_active) {
        tSel.value = String(state.selectedTeamId);
      }
    }
    document.getElementById('ta-reason').value = '';
    showInlineMsg('ta-msg', '', false);
    taDlg?.showModal();
  }

  document.getElementById('org-team-new')?.addEventListener('click', () => {
    document.getElementById('team-create-form')?.reset();
    showInlineMsg('tc-msg', '', false);
    tcDlg?.showModal();
  });

  document.getElementById('org-rename')?.addEventListener('click', () => {
    const t = selectedTeam();
    if (!t) return;
    document.getElementById('tr-target').textContent = `현재 이름: ${t.name}`;
    document.getElementById('tr-name').value = t.name;
    document.getElementById('tr-reason').value = '';
    showInlineMsg('tr-msg', '', false);
    trDlg?.showModal();
  });

  document.getElementById('org-assign')?.addEventListener('click', () => openAssignModal(null));

  document.getElementById('org-toggle')?.addEventListener('click', () => {
    const t = selectedTeam();
    if (!t) return;
    document.getElementById('td-title').textContent = t.is_active ? '팀 비활성화' : '팀 재활성화';
    document.getElementById('td-note').textContent = t.is_active
      ? `${t.name} 을 비활성화합니다 (활성 구성원이 0명이어야 합니다).`
      : `${t.name} 을 다시 활성화합니다.`;
    document.getElementById('td-submit').textContent = t.is_active ? '비활성화' : '재활성화';
    document.getElementById('td-reason').value = '';
    showInlineMsg('td-msg', '', false);
    tdDlg?.showModal();
  });

  const tcForm = document.getElementById('team-create-form');
  if (tcForm) {
    attachImeGuard(tcForm);
    tcForm.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(tcForm, async () => {
        showInlineMsg('tc-msg', '', false);
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const name = document.getElementById('tc-name')?.value?.trim() || '';
        const reason = document.getElementById('tc-reason')?.value?.trim() || '';
        const resp = await fetch('/tbox/api/org/teams', {
          method: 'POST',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify({ name, reason_text: reason }),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'org')) return;
        if (!resp.ok) {
          showInlineMsg('tc-msg', data.error || '팀 생성에 실패했습니다.', true);
          return;
        }
        tcDlg?.close();
        state.selectedTeamId = data.team?.id || state.selectedTeamId;
        setMsg(`팀 "${data.team?.name || name}" 을 만들었습니다.`, false);
        await loadOrgData();
      });
    });
  }

  const trForm = document.getElementById('team-rename-form');
  if (trForm) {
    attachImeGuard(trForm);
    trForm.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(trForm, async () => {
        const t = selectedTeam();
        if (!t) return;
        showInlineMsg('tr-msg', '', false);
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const name = document.getElementById('tr-name')?.value?.trim() || '';
        const reason = document.getElementById('tr-reason')?.value?.trim() || '';
        const resp = await fetch(`/tbox/api/org/teams/${t.id}`, {
          method: 'PATCH',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify({ name, reason_text: reason }),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'org')) return;
        if (!resp.ok) {
          showInlineMsg('tr-msg', data.error || '팀 이름 변경에 실패했습니다.', true);
          return;
        }
        trDlg?.close();
        setMsg(`팀 이름을 "${data.team?.name || name}" 로 변경했습니다.`, false);
        await loadOrgData();
      });
    });
  }

  const taForm = document.getElementById('team-assign-form');
  if (taForm) {
    attachImeGuard(taForm);
    taForm.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(taForm, async () => {
        showInlineMsg('ta-msg', '', false);
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const uid = document.getElementById('ta-user')?.value || '';
        const teamVal = document.getElementById('ta-team')?.value || '';
        const reason = document.getElementById('ta-reason')?.value?.trim() || '';
        if (!uid) return;
        const resp = await fetch(`/tbox/api/users/${uid}`, {
          method: 'PATCH',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify({ team_id: teamVal ? Number(teamVal) : null, reason_text: reason }),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'org')) return;
        if (!resp.ok) {
          showInlineMsg('ta-msg', data.error || '구성원 배정에 실패했습니다.', true);
          return;
        }
        taDlg?.close();
        setMsg('구성원 팀 배정을 변경했습니다.', false);
        await loadOrgData();
      });
    });
  }

  const tdForm = document.getElementById('team-active-form');
  if (tdForm) {
    attachImeGuard(tdForm);
    tdForm.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(tdForm, async () => {
        const t = selectedTeam();
        if (!t) return;
        showInlineMsg('td-msg', '', false);
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const reason = document.getElementById('td-reason')?.value?.trim() || '';
        const resp = await fetch(`/tbox/api/org/teams/${t.id}`, {
          method: 'PATCH',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify({ is_active: !t.is_active, reason_text: reason }),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'org')) return;
        if (!resp.ok) {
          showInlineMsg('td-msg', data.error || '팀 상태 변경에 실패했습니다.', true);
          return;
        }
        tdDlg?.close();
        setMsg(`팀 "${t.name}" 상태를 변경했습니다.`, false);
        await loadOrgData();
      });
    });
  }

  void loadOrgData();
}

function initAdminPermissionsPage() {
  const state = { original: [], current: new Map() };
  const dlg = bindDialogDismiss('perm-dialog', ['perm-dialog-x', 'perm-dialog-close']);

  function cellKey(r, l) {
    return `${r}|${l}`;
  }

  function computeDiffs() {
    const diffs = [];
    for (const orig of state.original) {
      const k = cellKey(orig.role, orig.access_level);
      const cur = state.current.get(k);
      if (!cur) continue;
      if (cur.can_read !== orig.can_read || cur.can_upload !== orig.can_upload) {
        diffs.push({ orig, cur });
      }
    }
    return diffs;
  }

  function renderPreviewAndActions() {
    const diffs = computeDiffs();
    const list = document.getElementById('perm-preview');
    const empty = document.getElementById('perm-preview-empty');
    const applyBtn = document.getElementById('perm-apply-open');
    if (list) {
      list.textContent = '';
      for (const { orig, cur } of diffs) {
        const li = document.createElement('li');
        li.textContent = `${roleLabel(orig.role)} · ${LEVEL_LABELS[orig.access_level] || orig.access_level}: 읽기 ${orig.can_read ? 'O' : 'X'}→${cur.can_read ? 'O' : 'X'}, 올리기 ${orig.can_upload ? 'O' : 'X'}→${cur.can_upload ? 'O' : 'X'}`;
        list.appendChild(li);
      }
    }
    if (empty) empty.hidden = diffs.length > 0;
    if (applyBtn) applyBtn.disabled = diffs.length === 0;
  }

  function renderTable() {
    const tbody = document.getElementById('perm-table');
    if (!tbody) return;
    tbody.textContent = '';
    const roles = ['Admin', 'Manager', 'Employee', 'Guest'];
    const levels = ['public', 'internal', 'team', 'admin-only'];

    for (const role of roles) {
      const tr = document.createElement('tr');
      const th = document.createElement('th');
      th.scope = 'row';
      th.textContent = roleLabel(role);
      tr.appendChild(th);

      for (const lvl of levels) {
        const td = document.createElement('td');
        const cell = state.current.get(cellKey(role, lvl));
        if (cell) {
          const box = document.createElement('div');
          box.className = 'moa-perm-checks';

          const mkCheck = (labelTxt, checked, field) => {
            const lbl = document.createElement('label');
            lbl.className = 'moa-perm-check';
            if (cell.locked_reason) lbl.title = cell.locked_reason;
            const cb = document.createElement('input');
            cb.type = 'checkbox';
            cb.checked = checked;
            cb.disabled = Boolean(cell.locked);
            cb.addEventListener('change', () => {
              cell[field] = cb.checked;
              renderPreviewAndActions();
            });
            const sp = document.createElement('span');
            sp.textContent = labelTxt;
            lbl.append(cb, sp);
            return lbl;
          };

          box.append(mkCheck('읽기', cell.can_read, 'can_read'), mkCheck('올리기', cell.can_upload, 'can_upload'));
          td.appendChild(box);
        }
        tr.appendChild(td);
      }
      tbody.appendChild(tr);
    }
    renderPreviewAndActions();
  }

  async function loadMatrix() {
    const resp = await fetch('/tbox/api/admin/permissions', { credentials: 'same-origin' });
    const data = await resp.json().catch(() => ({}));
    if (redirectIfReauth(resp, data, 'admin_permissions')) return;
    if (!resp.ok) {
      setMsg(data.error || '권한 표를 불러오지 못했습니다.', true);
      return;
    }
    const matrix = Array.isArray(data.matrix) ? data.matrix : [];
    state.original = matrix.map((c) => ({ ...c }));
    state.current = new Map(matrix.map((c) => [cellKey(c.role, c.access_level), { ...c }]));
    const rulesEl = document.getElementById('perm-rules');
    if (rulesEl) {
      rulesEl.textContent = '';
      for (const line of data.rules || []) {
        const li = document.createElement('li');
        li.textContent = line;
        rulesEl.appendChild(li);
      }
    }
    renderTable();
  }

  document.getElementById('perm-reset')?.addEventListener('click', () => {
    state.current = new Map(state.original.map((c) => [cellKey(c.role, c.access_level), { ...c }]));
    renderTable();
  });

  document.getElementById('perm-apply-open')?.addEventListener('click', () => {
    const diffs = computeDiffs();
    document.getElementById('perm-dialog-count').textContent = `변경할 칸 ${diffs.length}개`;
    document.getElementById('perm-form')?.reset();
    showInlineMsg('perm-msg', '', false);
    dlg?.showModal();
  });

  const form = document.getElementById('perm-form');
  if (form) {
    attachImeGuard(form);
    form.addEventListener('submit', (e) => {
      e.preventDefault();
      void withSubmitting(form, async () => {
        showInlineMsg('perm-msg', '', false);
        const diffs = computeDiffs();
        if (diffs.length === 0) return;
        const csrf = await ensureCsrfToken();
        if (!csrf) return;
        const reason = document.getElementById('perm-reason')?.value?.trim() || '';
        const otp = document.getElementById('perm-otp')?.value?.trim() || '';
        const changes = diffs.map(({ cur }) => ({
          role: cur.role,
          access_level: cur.access_level,
          can_read: cur.can_read,
          can_upload: cur.can_upload,
        }));
        const resp = await fetch('/tbox/api/admin/permissions', {
          method: 'PATCH',
          credentials: 'same-origin',
          headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': csrf },
          body: JSON.stringify({ changes, reason_text: reason, otp }),
        });
        const data = await resp.json().catch(() => ({}));
        if (redirectIfReauth(resp, data, 'admin_permissions')) return;
        if (!resp.ok) {
          showInlineMsg('perm-msg', data.error || '권한 매트릭스 저장에 실패했습니다.', true);
          return;
        }
        dlg?.close();
        setMsg(`권한 매트릭스 ${Array.isArray(data.changed) ? data.changed.length : diffs.length}칸을 변경했습니다.`, false);
        await loadMatrix();
      });
    });
  }

  void loadMatrix();
}

function initAuditPage() {
  let page = 1;
  const form = document.getElementById('audit-filter');
  if (form) attachImeGuard(form);

  function buildQueryParams(targetPage) {
    const params = new URLSearchParams();
    params.set('page', String(targetPage));
    const map = [
      ['actor', 'f-actor'],
      ['from', 'f-from'],
      ['to', 'f-to'],
      ['ip', 'f-ip'],
      ['target', 'f-target'],
      ['level', 'f-level'],
      ['action', 'f-action'],
      ['result', 'f-result'],
      ['reason', 'f-reason'],
      ['granted_by', 'f-granted'],
    ];
    for (const [k, id] of map) {
      const val = document.getElementById(id)?.value?.trim();
      if (val) params.set(k, val);
    }
    return params.toString();
  }

  async function loadAudit(targetPage) {
    page = Math.max(1, targetPage);
    const resp = await fetch(`/tbox/api/audit?${buildQueryParams(page)}`, {
      credentials: 'same-origin',
    });
    const data = await resp.json().catch(() => ({}));
    if (redirectIfReauth(resp, data, 'audit')) return;
    if (!resp.ok) {
      setMsg(data.error || '감사 로그를 불러오지 못했습니다.', true);
      return;
    }

    const rows = Array.isArray(data.rows) ? data.rows : [];
    const tbody = document.getElementById('audit-body');
    const empty = document.getElementById('audit-empty');
    if (tbody) {
      tbody.textContent = '';
      if (empty) empty.hidden = rows.length > 0;
      for (const r of rows) {
        const tr = document.createElement('tr');
        const cells = [
          formatDateTime(r.happened_at),
          (r.actor_name || '-') + (r.origin === 'claude-review' ? ' [Claude]' : r.origin_hint === 'partial' ? ' [확인 필요]' : ''),
          r.actor_role || '-',
          r.action || '-',
          r.target_name ? `${r.target_name}${r.target_type ? ` (${r.target_type})` : ''}` : r.target_type || '-',
          r.access_level ? LEVEL_LABELS[r.access_level] || r.access_level : '-',
          r.result === 'allow' ? '허용' : r.result === 'deny' ? '거부' : r.result || '-',
          r.reason || r.detail?.granted_by || '-',
          r.ip || '-',
          r.summary || '-',
          r.detail ? JSON.stringify(r.detail) : '-',
        ];
        for (const txt of cells) {
          const td = document.createElement('td');
          td.textContent = txt;
          tr.appendChild(td);
        }
        tbody.appendChild(tr);
      }
    }

    const totalPages = Math.max(1, Math.ceil((data.total || 0) / (data.per_page || 20)));
    const info = document.getElementById('page-info');
    if (info) info.textContent = `${page} / ${totalPages} 페이지 (총 ${data.total || 0}건)`;
    const prev = document.getElementById('page-prev');
    const next = document.getElementById('page-next');
    if (prev) prev.disabled = page <= 1;
    if (next) next.disabled = page >= totalPages;
  }

  form?.addEventListener('submit', (e) => {
    e.preventDefault();
    void loadAudit(1);
  });

  document.getElementById('audit-reset')?.addEventListener('click', () => {
    form?.reset();
    void loadAudit(1);
  });

  document.getElementById('page-prev')?.addEventListener('click', () => {
    if (page > 1) void loadAudit(page - 1);
  });
  document.getElementById('page-next')?.addEventListener('click', () => {
    void loadAudit(page + 1);
  });

  void loadAudit(1);
}
