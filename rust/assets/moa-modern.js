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
  }
});
