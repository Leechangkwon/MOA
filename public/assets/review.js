/* MOA Document Review Index UI (/review/) */
(function () {
  'use strict';

  var ROOT = document.getElementById('review-index-app');
  if (!ROOT) {
    return;
  }

  var CSRF = ROOT.getAttribute('data-csrf') || '';
  var USER_ID = Number(ROOT.getAttribute('data-user-id') || '0');
  var USER_ROLE = ROOT.getAttribute('data-role') || 'Guest';
  var CAN_WRITE = ROOT.getAttribute('data-can-write') === '1';

  var UUID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;
  var KIND_LABELS = {
    html: 'HTML',
    pdf: 'PDF',
    pptx: 'PPTX',
    ppt: 'PPT',
    image: 'IMG'
  };
  var VIS_LABELS = {
    private: '나만 보기',
    team: '팀 공개',
    company: '전사 공유'
  };

  var state = {
    docs: [],
    teams: [],
    user: { id: USER_ID, role: USER_ROLE, team_id: null, can_write: CAN_WRITE },
    scope: 'all',
    search: '',
    loading: true,
    importing: false,
    archiveTarget: null,
    metaTarget: null
  };

  function el(tag, cls, text) {
    var node = document.createElement(tag);
    if (cls) {
      node.className = cls;
    }
    if (text !== undefined && text !== null) {
      node.textContent = String(text);
    }
    return node;
  }

  function formatWhen(iso) {
    if (!iso) {
      return '';
    }
    try {
      var d = new Date(iso);
      if (Number.isNaN(d.getTime())) {
        return String(iso);
      }
      return d.toLocaleString('ko-KR', {
        month: 'short',
        day: 'numeric',
        hour: '2-digit',
        minute: '2-digit'
      });
    } catch (_) {
      return String(iso);
    }
  }

  function apiFetch(url, opts) {
    var options = opts || {};
    var headers = new Headers(options.headers || {});
    var method = String(options.method || 'GET').toUpperCase();
    if (method !== 'GET' && method !== 'HEAD') {
      headers.set('X-CSRF-Token', CSRF);
    }
    return fetch(url, {
      method: method,
      headers: headers,
      body: options.body,
      credentials: 'same-origin',
      cache: 'no-store'
    }).then(function (res) {
      if (res.status === 401) {
        location.href = '/tbox/login?to=' + encodeURIComponent(location.pathname + location.search);
        throw new Error('로그인이 필요합니다');
      }
      return res
        .json()
        .catch(function () {
          return {};
        })
        .then(function (data) {
          if (!res.ok) {
            throw new Error((data && data.error) || '요청을 처리하지 못했습니다');
          }
          return data;
        });
    });
  }

  function filterDocs() {
    var q = state.search.trim().toLowerCase();
    return state.docs.filter(function (d) {
      if (state.scope === 'mine' && d.created_by !== state.user.id) {
        return false;
      }
      if (state.scope === 'team' && d.visibility !== 'team') {
        return false;
      }
      if (state.scope === 'company' && d.visibility !== 'company') {
        return false;
      }
      if (q !== '') {
        var hay = (
          String(d.title || '') +
          ' ' +
          String(d.description || '') +
          ' ' +
          String(d.owner_display_name || d.owner_username || '')
        ).toLowerCase();
        if (hay.indexOf(q) === -1) {
          return false;
        }
      }
      return true;
    });
  }

  function buildCard(doc) {
    var card = el('article', 'review-card');

    var top = el('div', 'review-card__top');
    var kindKey = KIND_LABELS[doc.latest_file_kind] ? doc.latest_file_kind : 'pdf';
    var kindBadge = el(
      'span',
      'review-kind review-kind--' + kindKey,
      KIND_LABELS[doc.latest_file_kind] || String(doc.latest_file_kind || '').toUpperCase()
    );
    var visText =
      doc.visibility === 'team' && doc.team_name
        ? '팀: ' + doc.team_name
        : VIS_LABELS[doc.visibility] || doc.visibility;
    var visBadge = el('span', 'review-pill', visText);
    top.appendChild(kindBadge);
    top.appendChild(visBadge);
    card.appendChild(top);

    var docUrl = '/review/' + encodeURIComponent(doc.public_id);
    var title = el('h2', 'review-card__title');
    var titleLink = el('a', 'review-card__title-link', doc.title || '제목 없음');
    titleLink.setAttribute('href', docUrl);
    title.appendChild(titleLink);
    card.appendChild(title);

    if (doc.description) {
      card.appendChild(el('p', 'review-card__desc', doc.description));
    }

    var stats = el('div', 'review-card__stats');
    stats.appendChild(el('span', 'review-pill', String(doc.latest_page_count || 1) + '페이지'));
    if (Number(doc.feedback_pages || 0) > 0) {
      stats.appendChild(
        el('span', 'review-pill review-pill--warn', '피드백 ' + String(doc.feedback_pages) + 'p')
      );
    }
    if (Number(doc.open_comments || 0) > 0) {
      stats.appendChild(
        el('span', 'review-pill review-pill--danger', '미해결 댓글 ' + String(doc.open_comments))
      );
    }
    if (doc.latest_render_status === 'partial') {
      stats.appendChild(el('span', 'review-pill', '텍스트/미리보기 모드'));
    }
    card.appendChild(stats);

    var ownerLabel = doc.owner_display_name || doc.owner_username || '작성자';
    card.appendChild(
      el(
        'div',
        'review-card__meta',
        'v' + String(doc.current_version || 1) + ' · ' + ownerLabel + ' · ' + formatWhen(doc.updated_at)
      )
    );

    var foot = el('div', 'review-card__foot');
    var openLink = el('a', 'btn btn--primary', '리뷰 열기');
    openLink.setAttribute('href', docUrl);
    foot.appendChild(openLink);

    card.addEventListener('click', function (ev) {
      if (ev.defaultPrevented) return;
      if (ev.target && typeof ev.target.closest === 'function' && ev.target.closest('a, button, input, select, textarea')) return;
      if (window.getSelection && String(window.getSelection()).trim()) return;
      if (window.location && typeof window.location.assign === 'function') {
        window.location.assign(docUrl);
      } else if (window.location) {
        window.location.href = docUrl;
      }
    });

    if (doc.created_by === state.user.id || state.user.role === 'Admin') {
      var act = el('div', 'review-card__actions');
      var editBtn = el('button', 'btn btn--quiet btn--small', '설정');
      editBtn.type = 'button';
      editBtn.addEventListener('click', function () {
        openMetaDialog(doc);
      });
      var archBtn = el('button', 'btn btn--quiet btn--small', '보관');
      archBtn.type = 'button';
      archBtn.addEventListener('click', function () {
        openArchiveDialog(doc);
      });
      act.appendChild(editBtn);
      act.appendChild(archBtn);
      foot.appendChild(act);
    }

    card.appendChild(foot);
    return card;
  }

  function populateTeamSelect(selectEl, selectedTeamId) {
    selectEl.replaceChildren();
    if (!Array.isArray(state.teams) || state.teams.length === 0) {
      var emptyOpt = el('option', '', '선택 가능한 팀 없음');
      emptyOpt.value = '';
      selectEl.appendChild(emptyOpt);
      return;
    }
    state.teams.forEach(function (t) {
      var opt = el('option', '', t.name);
      opt.value = String(t.id);
      if (Number(selectedTeamId || 0) === Number(t.id)) {
        opt.selected = true;
      }
      selectEl.appendChild(opt);
    });
  }

  function ensureDialogs() {
    if (!document.getElementById('review-upload-dialog')) {
      var upDlg = el('dialog', 'modal modal--form');
      upDlg.id = 'review-upload-dialog';
      upDlg.setAttribute('aria-labelledby', 'review-upload-title');

      var head = el('div', 'modal__head');
      var title = el('h2', 'modal__title', '새 리뷰 문서 올리기');
      title.id = 'review-upload-title';
      var closeX = el('button', 'btn btn--icon btn--plain', '×');
      closeX.type = 'button';
      closeX.setAttribute('aria-label', '닫기');
      closeX.addEventListener('click', function () {
        upDlg.close();
      });
      head.appendChild(title);
      head.appendChild(closeX);

      var body = el('form', 'modal__body');
      body.id = 'review-upload-form';

      var msg = el('p', 'msg');
      msg.id = 'review-upload-msg';
      msg.setAttribute('role', 'alert');
      body.appendChild(msg);

      var drop = el('label', 'review-dropzone');
      drop.appendChild(
        el('strong', '', 'HTML · PDF · PPT(PPTX) · 이미지 파일을 끌어다 놓거나 클릭해 선택하세요')
      );
      var pickedName = el('span', 'muted', '최대 50MB · 페이지별 주석/피드백 생성');
      pickedName.id = 'review-upload-filename';
      drop.appendChild(pickedName);
      var fileInput = document.createElement('input');
      fileInput.type = 'file';
      fileInput.id = 'review-upload-file';
      fileInput.accept = '.html,.htm,.pdf,.pptx,.ppt,.png,.jpg,.jpeg,.gif,.webp';
      fileInput.hidden = true;
      drop.appendChild(fileInput);

      var chosenFile = null;
      function setPickedFile(f) {
        chosenFile = f || null;
        if (chosenFile) {
          var kb = Math.max(1, Math.round(chosenFile.size / 1024));
          pickedName.textContent = chosenFile.name + ' (' + String(kb) + ' KB)';
          var tInput = document.getElementById('review-upload-name');
          if (tInput && tInput.value.trim() === '') {
            tInput.value = chosenFile.name.replace(/\.[^.]+$/, '');
          }
        } else {
          pickedName.textContent = '최대 50MB · 페이지별 주석/피드백 생성';
        }
      }

      fileInput.addEventListener('change', function () {
        setPickedFile(fileInput.files && fileInput.files[0]);
      });
      drop.addEventListener('dragover', function (e) {
        e.preventDefault();
        drop.classList.add('is-dragover');
      });
      drop.addEventListener('dragleave', function () {
        drop.classList.remove('is-dragover');
      });
      drop.addEventListener('drop', function (e) {
        e.preventDefault();
        drop.classList.remove('is-dragover');
        if (e.dataTransfer && e.dataTransfer.files && e.dataTransfer.files[0]) {
          setPickedFile(e.dataTransfer.files[0]);
        }
      });
      body.appendChild(drop);

      var lblTitle = el('label', 'field', '');
      lblTitle.appendChild(el('span', 'field__label', '문서 제목'));
      var titleInput = document.createElement('input');
      titleInput.type = 'text';
      titleInput.id = 'review-upload-name';
      titleInput.placeholder = '예: 구매실 AI 교육자료 v1.0 리뷰';
      titleInput.maxLength = 180;
      lblTitle.appendChild(titleInput);
      body.appendChild(lblTitle);

      var lblDesc = el('label', 'field', '');
      lblDesc.appendChild(el('span', 'field__label', '리뷰 안내 / 요청 사항 (선택)'));
      var descInput = document.createElement('textarea');
      descInput.id = 'review-upload-desc';
      descInput.rows = 2;
      descInput.maxLength = 1000;
      descInput.placeholder = '예: 실무자 눈높이에 맞지 않는 용어나 예시를 페이지별로 짚어 주세요.';
      lblDesc.appendChild(descInput);
      body.appendChild(lblDesc);

      var lblVis = el('label', 'field', '');
      lblVis.appendChild(el('span', 'field__label', '공개 범위'));
      var visSelect = document.createElement('select');
      visSelect.id = 'review-upload-vis';
      [
        ['team', '우리 팀 공개 (함께 피드백)'],
        ['company', '전사 공유'],
        ['private', '나만 보기 (비공개)']
      ].forEach(function (pair) {
        var o = el('option', '', pair[1]);
        o.value = pair[0];
        visSelect.appendChild(o);
      });
      lblVis.appendChild(visSelect);
      body.appendChild(lblVis);

      var teamWrap = el('label', 'field', '');
      teamWrap.id = 'review-upload-team-wrap';
      teamWrap.appendChild(el('span', 'field__label', '대상 팀'));
      var teamSelect = document.createElement('select');
      teamSelect.id = 'review-upload-team';
      teamWrap.appendChild(teamSelect);
      body.appendChild(teamWrap);

      visSelect.addEventListener('change', function () {
        teamWrap.hidden = visSelect.value !== 'team';
      });

      var foot = el('div', 'form-actions');
      var cancelBtn = el('button', 'btn btn--quiet', '취소');
      cancelBtn.type = 'button';
      cancelBtn.addEventListener('click', function () {
        upDlg.close();
      });
      var submitBtn = el('button', 'btn btn--primary', '업로드 및 보드 열기');
      submitBtn.type = 'submit';
      submitBtn.id = 'review-upload-submit';
      foot.appendChild(cancelBtn);
      foot.appendChild(submitBtn);
      body.appendChild(foot);

      body.addEventListener('submit', function (e) {
        e.preventDefault();
        if (!chosenFile) {
          msg.textContent = '먼저 업로드할 파일을 선택해 주세요.';
          return;
        }
        msg.textContent = '';
        submitBtn.disabled = true;
        submitBtn.textContent = '처리 중…';

        var form = new FormData();
        form.append('file', chosenFile, chosenFile.name);
        form.append('title', titleInput.value.trim());
        form.append('description', descInput.value.trim());
        form.append('visibility', visSelect.value);
        if (visSelect.value === 'team' && teamSelect.value) {
          form.append('team_id', teamSelect.value);
        }

        apiFetch('/review/api/docs', { method: 'POST', body: form })
          .then(function (data) {
            if (data && data.doc && data.doc.public_id) {
              location.href = '/review/' + encodeURIComponent(data.doc.public_id);
              return;
            }
            upDlg.close();
            loadDocs();
          })
          .catch(function (err) {
            msg.textContent = err.message;
          })
          .finally(function () {
            submitBtn.disabled = false;
            submitBtn.textContent = '업로드 및 보드 열기';
          });
      });

      upDlg.appendChild(head);
      upDlg.appendChild(body);
      document.body.appendChild(upDlg);
      upDlg._resetFile = function () {
        setPickedFile(null);
        fileInput.value = '';
        titleInput.value = '';
        descInput.value = '';
        msg.textContent = '';
        if (state.user && state.user.team_id) {
          visSelect.value = 'team';
        } else {
          visSelect.value = 'company';
        }
        teamWrap.hidden = visSelect.value !== 'team';
        populateTeamSelect(teamSelect, state.user.team_id);
      };
    }

    if (!document.getElementById('review-meta-dialog')) {
      var metaDlg = el('dialog', 'modal modal--form');
      metaDlg.id = 'review-meta-dialog';
      metaDlg.setAttribute('aria-labelledby', 'review-meta-title');

      var mHead = el('div', 'modal__head');
      var mTitle = el('h2', 'modal__title', '문서 설정 수정');
      mTitle.id = 'review-meta-title';
      var mCloseX = el('button', 'btn btn--icon btn--plain', '×');
      mCloseX.type = 'button';
      mCloseX.setAttribute('aria-label', '닫기');
      mCloseX.addEventListener('click', function () {
        metaDlg.close();
      });
      mHead.appendChild(mTitle);
      mHead.appendChild(mCloseX);

      var mForm = el('form', 'modal__body');
      var mMsg = el('p', 'msg');
      mMsg.id = 'review-meta-msg';
      mForm.appendChild(mMsg);

      var l1 = el('label', 'field', '');
      l1.appendChild(el('span', 'field__label', '제목'));
      var inT = document.createElement('input');
      inT.id = 'review-meta-name';
      inT.type = 'text';
      inT.required = true;
      inT.maxLength = 180;
      l1.appendChild(inT);
      mForm.appendChild(l1);

      var l2 = el('label', 'field', '');
      l2.appendChild(el('span', 'field__label', '설명'));
      var inD = document.createElement('textarea');
      inD.id = 'review-meta-desc';
      inD.rows = 3;
      inD.maxLength = 1000;
      l2.appendChild(inD);
      mForm.appendChild(l2);

      var l3 = el('label', 'field', '');
      l3.appendChild(el('span', 'field__label', '공개 범위'));
      var inV = document.createElement('select');
      inV.id = 'review-meta-vis';
      [
        ['team', '팀 공개'],
        ['company', '전사 공유'],
        ['private', '비공개']
      ].forEach(function (pair) {
        var o = el('option', '', pair[1]);
        o.value = pair[0];
        inV.appendChild(o);
      });
      l3.appendChild(inV);
      mForm.appendChild(l3);

      var l4 = el('label', 'field', '');
      l4.id = 'review-meta-team-wrap';
      l4.appendChild(el('span', 'field__label', '팀'));
      var inTeam = document.createElement('select');
      inTeam.id = 'review-meta-team';
      l4.appendChild(inTeam);
      mForm.appendChild(l4);

      inV.addEventListener('change', function () {
        l4.hidden = inV.value !== 'team';
      });

      var mFoot = el('div', 'form-actions');
      var mCancel = el('button', 'btn btn--quiet', '취소');
      mCancel.type = 'button';
      mCancel.addEventListener('click', function () {
        metaDlg.close();
      });
      var mSave = el('button', 'btn btn--primary', '저장');
      mSave.type = 'submit';
      mFoot.appendChild(mCancel);
      mFoot.appendChild(mSave);
      mForm.appendChild(mFoot);

      mForm.addEventListener('submit', function (e) {
        e.preventDefault();
        if (!state.metaTarget) {
          return;
        }
        mMsg.textContent = '';
        mSave.disabled = true;
        var payload = {
          title: inT.value.trim(),
          description: inD.value.trim(),
          visibility: inV.value,
          team_id: inV.value === 'team' && inTeam.value ? Number(inTeam.value) : null
        };
        apiFetch('/review/api/docs/' + encodeURIComponent(state.metaTarget.public_id), {
          method: 'PATCH',
          headers: { 'Content-Type': 'application/json' },
          body: JSON.stringify(payload)
        })
          .then(function () {
            metaDlg.close();
            loadDocs();
          })
          .catch(function (err) {
            mMsg.textContent = err.message;
          })
          .finally(function () {
            mSave.disabled = false;
          });
      });

      metaDlg.appendChild(mHead);
      metaDlg.appendChild(mForm);
      document.body.appendChild(metaDlg);
    }

    if (!document.getElementById('review-archive-dialog')) {
      var aDlg = el('dialog', 'modal modal--form');
      aDlg.id = 'review-archive-dialog';
      aDlg.setAttribute('aria-labelledby', 'review-archive-title');
      var aHead = el('div', 'modal__head');
      var aTitle = el('h2', 'modal__title', '리뷰 문서 보관');
      aTitle.id = 'review-archive-title';
      aHead.appendChild(aTitle);
      var aBody = el('div', 'modal__body');
      var aText = el('p', '', '');
      aText.id = 'review-archive-text';
      aBody.appendChild(aText);
      var aMsg = el('p', 'msg');
      aMsg.id = 'review-archive-msg';
      aBody.appendChild(aMsg);
      var aFoot = el('div', 'form-actions');
      var aCancel = el('button', 'btn btn--quiet', '취소');
      aCancel.type = 'button';
      aCancel.addEventListener('click', function () {
        aDlg.close();
      });
      var aConfirm = el('button', 'btn btn--danger', '보관 처리');
      aConfirm.type = 'button';
      aConfirm.addEventListener('click', function () {
        if (!state.archiveTarget) {
          return;
        }
        aConfirm.disabled = true;
        apiFetch('/review/api/docs/' + encodeURIComponent(state.archiveTarget.public_id), {
          method: 'DELETE'
        })
          .then(function () {
            aDlg.close();
            loadDocs();
          })
          .catch(function (err) {
            aMsg.textContent = err.message;
          })
          .finally(function () {
            aConfirm.disabled = false;
          });
      });
      aFoot.appendChild(aCancel);
      aFoot.appendChild(aConfirm);
      aBody.appendChild(aFoot);
      aDlg.appendChild(aHead);
      aDlg.appendChild(aBody);
      document.body.appendChild(aDlg);
    }
  }

  function openUploadDialog() {
    ensureDialogs();
    var dlg = document.getElementById('review-upload-dialog');
    if (dlg) {
      dlg._resetFile();
      if (typeof dlg.showModal === 'function') {
        dlg.showModal();
      }
    }
  }

  function openMetaDialog(doc) {
    ensureDialogs();
    state.metaTarget = doc;
    var dlg = document.getElementById('review-meta-dialog');
    document.getElementById('review-meta-name').value = doc.title || '';
    document.getElementById('review-meta-desc').value = doc.description || '';
    var vis = document.getElementById('review-meta-vis');
    vis.value = doc.visibility || 'team';
    var wrap = document.getElementById('review-meta-team-wrap');
    wrap.hidden = vis.value !== 'team';
    var teamSel = document.getElementById('review-meta-team');
    populateTeamSelect(teamSel, doc.team_id || state.user.team_id);
    document.getElementById('review-meta-msg').textContent = '';
    if (typeof dlg.showModal === 'function') {
      dlg.showModal();
    }
  }

  function openArchiveDialog(doc) {
    ensureDialogs();
    state.archiveTarget = doc;
    var dlg = document.getElementById('review-archive-dialog');
    document.getElementById('review-archive-text').textContent =
      '「' + (doc.title || '이 문서') + '」 문서를 목록에서 보관 처리할까요? 원본 파일은 삭제되지 않습니다.';
    document.getElementById('review-archive-msg').textContent = '';
    if (typeof dlg.showModal === 'function') {
      dlg.showModal();
    }
  }

  function render() {
    ROOT.replaceChildren();

    var head = el('header', 'review-head');
    var headLeft = el('div');
    headLeft.appendChild(el('h1', 'review-head__title', '문서 리뷰 · 피드백'));
    headLeft.appendChild(
      el(
        'p',
        'review-head__sub',
        'HTML 교육자료·PDF·PPTX·이미지를 올리고 페이지별 Excalidraw 판서·댓글·HTML 문구 직접 수정을 함께 진행합니다.'
      )
    );
    head.appendChild(headLeft);

    var headActions = el('div', 'review-head__actions');
    if (state.user.can_write) {
      var upBtn = el('button', 'btn btn--primary', '+ 새 문서 올리기');
      upBtn.type = 'button';
      upBtn.id = 'review-open-upload';
      upBtn.addEventListener('click', openUploadDialog);
      headActions.appendChild(upBtn);
    }
    var helpBtn = el('button', 'btn btn--quiet', '사용 방법');
    helpBtn.type = 'button';
    helpBtn.setAttribute('data-help-open', '');
    headActions.appendChild(helpBtn);
    head.appendChild(headActions);
    ROOT.appendChild(head);

    if (state.importStatus) {
      var notice = el('div', 'review-banner');
      notice.id = 'review-import-banner';
      notice.appendChild(el('strong', '', state.importStatus.title + ' '));
      notice.appendChild(el('span', '', state.importStatus.message));
      ROOT.appendChild(notice);
    }

    var toolbar = el('div', 'review-toolbar');
    var tabs = el('div', 'review-tabs');
    [
      ['all', '전체'],
      ['mine', '내가 올린 문서'],
      ['team', '우리 팀'],
      ['company', '전사 공유']
    ].forEach(function (pair) {
      var b = el('button', 'review-tab' + (state.scope === pair[0] ? ' is-active' : ''), pair[1]);
      b.type = 'button';
      b.setAttribute('data-scope', pair[0]);
      b.addEventListener('click', function () {
        state.scope = pair[0];
        render();
      });
      tabs.appendChild(b);
    });
    toolbar.appendChild(tabs);

    var searchInput = document.createElement('input');
    searchInput.type = 'search';
    searchInput.className = 'review-search';
    searchInput.placeholder = '제목 · 설명 · 작성자 검색…';
    searchInput.value = state.search;
    searchInput.setAttribute('aria-label', '리뷰 문서 검색');
    searchInput.addEventListener('input', function () {
      state.search = searchInput.value;
      renderListOnly();
    });
    toolbar.appendChild(searchInput);
    ROOT.appendChild(toolbar);

    var listWrap = el('div');
    listWrap.id = 'review-docs-container';
    ROOT.appendChild(listWrap);
    renderListOnly();
  }

  function renderListOnly() {
    var wrap = document.getElementById('review-docs-container');
    if (!wrap) {
      return;
    }
    wrap.replaceChildren();
    if (state.loading) {
      wrap.appendChild(el('p', 'help', '문서 목록을 불러오는 중입니다…'));
      return;
    }
    var visible = filterDocs();
    if (visible.length === 0) {
      var empty = el('div', 'review-empty');
      empty.appendChild(
        el(
          'p',
          '',
          state.docs.length === 0
            ? '아직 등록된 리뷰 문서가 없습니다.'
            : '검색/필터 조건에 맞는 문서가 없습니다.'
        )
      );
      if (state.user.can_write && state.docs.length === 0) {
        var btn = el('button', 'btn btn--primary', '첫 리뷰 문서 올리기');
        btn.type = 'button';
        btn.addEventListener('click', openUploadDialog);
        empty.appendChild(btn);
      }
      wrap.appendChild(empty);
      return;
    }
    var grid = el('div', 'review-grid');
    visible.forEach(function (doc) {
      grid.appendChild(buildCard(doc));
    });
    wrap.appendChild(grid);
  }

  function handleQueryFlow() {
    var params = new URLSearchParams(location.search);
    var scope = params.get('scope');
    if (scope && ['all', 'mine', 'team', 'company'].indexOf(scope) !== -1) {
      state.scope = scope;
    }
    if (params.get('upload') === '1' && state.user.can_write) {
      openUploadDialog();
    }

    var imp = params.get('import');
    if (!imp || state.importing) {
      return;
    }
    if (!state.user.can_write) {
      state.importStatus = {
        title: '가져오기 불가:',
        message: '현재 계정 권한에서는 새 리뷰 문서를 생성할 수 없습니다.'
      };
      render();
      return;
    }

    var payload = null;
    if (imp === 'tbox') {
      var fid = params.get('file_id') || '';
      if (UUID_RE.test(fid)) {
        payload = { source: 'tbox', file_id: fid };
      }
    } else if (imp === 'community') {
      var pid = params.get('page_id') || '';
      var aid = params.get('attachment_id') || '';
      if (UUID_RE.test(pid) && UUID_RE.test(aid)) {
        payload = { source: 'community', page_id: pid, attachment_id: aid };
      }
    }
    if (!payload) {
      state.importStatus = {
        title: '잘못된 가져오기 요청:',
        message: '대상 파일 ID 형식이 올바르지 않습니다.'
      };
      render();
      return;
    }

    state.importing = true;
    state.importStatus = {
      title: '문서 가져오는 중…',
      message: '선택한 파일을 리뷰 보드로 변환하고 있습니다.'
    };
    render();

    apiFetch('/review/api/docs/import', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(payload)
    })
      .then(function (data) {
        if (data && data.doc && data.doc.public_id) {
          location.replace('/review/' + encodeURIComponent(data.doc.public_id));
        }
      })
      .catch(function (err) {
        state.importStatus = {
          title: '가져오기 실패:',
          message: err.message
        };
        render();
      });
  }

  function loadDocs() {
    state.loading = true;
    render();
    return apiFetch('/review/api/docs')
      .then(function (data) {
        state.docs = Array.isArray(data.docs) ? data.docs : [];
        state.teams = Array.isArray(data.teams) ? data.teams : [];
        if (data.user) {
          state.user = data.user;
        }
        state.loading = false;
        render();
        var upDlg = document.getElementById('review-upload-dialog');
        var visEl = document.getElementById('review-upload-vis');
        var teamWrapEl = document.getElementById('review-upload-team-wrap');
        var teamEl = document.getElementById('review-upload-team');
        if (upDlg && upDlg.open && teamEl && visEl) {
          if (state.user && state.user.team_id) {
            visEl.value = 'team';
          }
          if (teamWrapEl) {
            teamWrapEl.hidden = visEl.value !== 'team';
          }
          populateTeamSelect(teamEl, state.user.team_id);
        }
      })
      .catch(function (err) {
        state.loading = false;
        ROOT.replaceChildren();
        ROOT.appendChild(el('p', 'msg', err.message));
      });
  }

  document.addEventListener('click', function (e) {
    var t = e.target instanceof Element ? e.target.closest('[data-review-upload-open]') : null;
    if (t && state.user.can_write) {
      e.preventDefault();
      openUploadDialog();
    }
  });

  if (typeof globalThis !== 'undefined') {
    globalThis.__MOA_REVIEW_TEST_HOOK__ = {
      filterDocs: filterDocs,
      setState: function (patch) {
        Object.assign(state, patch);
      },
      render: render,
      apiFetch: apiFetch
    };
  }

  handleQueryFlow();
  loadDocs();
})();
