/* 관리자 서버 · 워치독 콘솔.
 * - CSP(script-src 'self') 준수를 위해 DOM API(createElement · textContent · createElementNS)만 사용하며
 *   HTML 문자열 파싱, 동적 코드 실행, 인라인 스타일 조작을 사용하지 않는다. */
(function () {
  'use strict';

  var TABS = [
    { id: 'overview', label: '개요' },
    { id: 'servers', label: '서버 상세' },
    { id: 'containers', label: '컨테이너 · 입구' },
    { id: 'security', label: '보안 점검' },
    { id: 'watchdog', label: '워치독' },
    { id: 'jobs', label: '작업 기록' }
  ];
  var SVG_NS = 'http://www.w3.org/2000/svg';

  function el(tag, props, kids) {
    var n = document.createElement(tag);
    if (props) {
      Object.keys(props).forEach(function (k) {
        var v = props[k];
        if (v === null || v === undefined || v === false) { return; }
        if (k === 'text') { n.textContent = String(v); }
        else if (k === 'class') { n.className = String(v); }
        else if (k.slice(0, 2) === 'on' && typeof v === 'function') { n.addEventListener(k.slice(2), v); }
        else { n.setAttribute(k, v === true ? '' : String(v)); }
      });
    }
    (kids || []).forEach(function (c) {
      if (c === null || c === undefined || c === false) { return; }
      n.appendChild(typeof c === 'string' ? document.createTextNode(c) : c);
    });
    return n;
  }

  function svg(tag, attrs, kids) {
    var n = document.createElementNS(SVG_NS, tag);
    Object.keys(attrs || {}).forEach(function (k) {
      n.setAttribute(k, String(attrs[k]));
    });
    (kids || []).forEach(function (c) {
      if (c) { n.appendChild(c); }
    });
    return n;
  }

  function formatUptime(sec) {
    var s = Number(sec) || 0;
    if (s <= 0) { return '—'; }
    var d = Math.floor(s / 86400);
    var h = Math.floor((s % 86400) / 3600);
    var m = Math.floor((s % 3600) / 60);
    if (d > 0) { return d + '일 ' + h + '시간'; }
    if (h > 0) { return h + '시간 ' + m + '분'; }
    return m + '분';
  }

  function formatTime(iso) {
    if (!iso) { return '—'; }
    var d = new Date(iso);
    if (isNaN(d.getTime())) { return String(iso); }
    return d.toLocaleString('ko-KR', {
      month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', second: '2-digit'
    });
  }

  function statusBadge(level, label) {
    var cls = 'ops-badge';
    if (level === 'ok' || level === 'live' || level === 'running' || level === 'active' || level === 'simulated' || level === 'succeeded') {
      cls += ' is-ok';
    } else if (level === 'warn' || level === 'degraded' || level === 'demo' || level === 'synthetic' || level === 'queued') {
      cls += ' is-warn';
    } else if (level === 'crit' || level === 'down' || level === 'offline' || level === 'failed') {
      cls += ' is-crit';
    } else {
      cls += ' is-info';
    }
    return el('span', { class: cls, text: label });
  }

  function hashTab() {
    var h = (window.location.hash || '').replace(/^#/, '');
    return TABS.some(function (t) { return t.id === h; }) ? h : 'overview';
  }

  function mountOpsConsole(root) {
    if (!root) { return null; }

    var API = (root.getAttribute('data-api-base') || '/tbox/api/admin/ops').replace(/\/$/, '');
    var CSRF = root.getAttribute('data-csrf') || '';

    var state = {
      tab: hashTab(),
      overview: null,
      security: null,
      selectedServer: '',
      selectedJob: null,
      secFilter: 'open',
      busy: false,
      statusMsg: '',
      statusErr: '',
      actionModal: null,
      ackModal: null
    };

    function api(path, opts) {
      var o = opts || {};
      var method = o.method || 'GET';
      var headers = { Accept: 'application/json' };
      var fetchOpts = { method: method, credentials: 'same-origin', headers: headers };
      if (method !== 'GET' && method !== 'HEAD') {
        headers['X-CSRF-Token'] = CSRF;
      }
      if (o.body !== undefined) {
        headers['Content-Type'] = 'application/json';
        fetchOpts.body = JSON.stringify(o.body);
      }
      return fetch(API + path, fetchOpts).then(function (res) {
        return res.json().catch(function () { return {}; }).then(function (data) {
          if (res.status === 401) {
            window.location.assign('/tbox/login?to=/tbox/admin/servers');
            throw new Error('로그인이 필요합니다');
          }
          if (res.status === 403 && data && data.next === 'reauth') {
            window.location.assign('/tbox/reauth?to=admin_servers');
            throw new Error('비밀번호를 다시 확인해야 합니다');
          }
          if (!res.ok) {
            throw new Error((data && data.error) || ('요청 실패 (' + res.status + ')'));
          }
          return data;
        });
      });
    }

    function setTab(nextTab) {
      state.tab = nextTab;
      if (window.location.hash !== '#' + nextTab) {
        window.location.hash = nextTab;
      }
      if (nextTab === 'security' && !state.security) {
        loadSecurity().then(render);
        return;
      }
      render();
    }

    function refreshAll() {
      state.busy = true;
      state.statusErr = '';
      render();
      return api('/overview').then(function (ov) {
        state.overview = ov;
        if (!state.selectedServer && ov.servers && ov.servers.length) {
          state.selectedServer = ov.servers[0].summary.id;
        }
        if (ov.recent_jobs && ov.recent_jobs.length && !state.selectedJob) {
          state.selectedJob = ov.recent_jobs[0];
        }
        if (state.tab === 'security') {
          return loadSecurity();
        }
        return null;
      }).catch(function (err) {
        state.statusErr = err.message || '서버 상태를 불러오지 못했습니다';
      }).finally(function () {
        state.busy = false;
        render();
      });
    }

    function loadSecurity() {
      return api('/security').then(function (sec) {
        state.security = sec;
      }).catch(function (err) {
        state.statusErr = err.message || '보안 점검 목록을 불러오지 못했습니다';
      });
    }

    function findActionSpec(actionId) {
      var list = (state.overview && state.overview.actions) || [];
      for (var i = 0; i < list.length; i += 1) {
        if (list[i].id === actionId) { return list[i]; }
      }
      return null;
    }

    function openActionDialog(serverId, actionId, target) {
      var spec = findActionSpec(actionId);
      if (!spec) { return; }
      state.actionModal = {
        spec: spec,
        serverId: serverId,
        target: target || '',
        reason: '',
        otp: '',
        error: ''
      };
      render();
      var dlg = root.querySelector('#ops-action-dialog');
      if (dlg && typeof dlg.showModal === 'function' && !dlg.open) { dlg.showModal(); }
    }

    function openAckDialog(chk) {
      state.ackModal = {
        check: chk,
        acked: !chk.acked,
        note: chk.ack_note || '',
        error: ''
      };
      render();
      var dlg = root.querySelector('#ops-ack-dialog');
      if (dlg && typeof dlg.showModal === 'function' && !dlg.open) { dlg.showModal(); }
    }

    function renderSparkline(history) {
      var pts = Array.isArray(history) ? history : [];
      if (pts.length < 2) {
        return el('p', { class: 'help', text: '추이 그래프를 그릴 표본이 아직 부족합니다.' });
      }
      var W = 440, H = 90, PAD = 8;
      var linePoints = function (pick) {
        return pts.map(function (pt, i) {
          var x = PAD + (i / (pts.length - 1)) * (W - PAD * 2);
          var v = Math.max(0, Math.min(100, Number(pick(pt)) || 0));
          var y = H - PAD - (v / 100) * (H - PAD * 2);
          return x.toFixed(1) + ',' + y.toFixed(1);
        }).join(' ');
      };
      return svg('svg', {
        class: 'ops-sparkline',
        viewBox: '0 0 ' + W + ' ' + H,
        role: 'img',
        'aria-label': 'CPU 및 메모리 최근 추이'
      }, [
        svg('line', { class: 'ops-spark-grid', x1: PAD, y1: H / 2, x2: W - PAD, y2: H / 2 }),
        svg('line', { class: 'ops-spark-grid', x1: PAD, y1: H - PAD, x2: W - PAD, y2: H - PAD }),
        svg('polyline', { class: 'ops-spark-cpu', points: linePoints(function (p) { return p.cpu_pct; }) }),
        svg('polyline', { class: 'ops-spark-mem', points: linePoints(function (p) { return p.mem_pct; }) })
      ]);
    }

    function renderTopBar(ov) {
      var isLive = ov.data_mode === 'live';
      var modeBadge = isLive
        ? statusBadge('live', '실시간 수집')
        : statusBadge('demo', '합성 데모 (OPS_DATA_DIR 미연결)');
      return el('div', { class: 'ops-bar' }, [
        el('div', { class: 'ops-bar__meta' }, [
          modeBadge,
          el('span', { class: 'help', text: '마지막 갱신: ' + formatTime(ov.generated_at) })
        ]),
        el('div', { class: 'ops-bar__actions' }, [
          el('button', {
            type: 'button',
            class: 'btn btn--quiet btn--small',
            disabled: state.busy,
            onclick: function () { refreshAll(); }
          }, [state.busy ? '불러오는 중…' : '새로고침'])
        ])
      ]);
    }

    function renderTabBar(ov) {
      var counts = {
        overview: (ov.alerts || []).length,
        security: (ov.summary && ov.summary.security_open) || 0,
        watchdog: ov.unread_watchdog || 0
      };
      return el('div', { class: 'ops-tabs', role: 'tablist', 'aria-label': '서버 운영 보기' }, TABS.map(function (t) {
        var selected = state.tab === t.id;
        var cnt = counts[t.id];
        return el('button', {
          type: 'button',
          role: 'tab',
          class: 'ops-tab',
          'aria-selected': selected ? 'true' : 'false',
          'data-ops-tab': t.id,
          onclick: function () { setTab(t.id); }
        }, [
          t.label,
          cnt > 0 ? el('span', { class: 'ops-tab__count', text: String(cnt) }) : null
        ]);
      }));
    }

    function renderOverview(ov) {
      var s = ov.summary || {};
      var kpis = el('section', { class: 'ops-kpis', 'aria-label': '운영 핵심 지표' }, [
        el('article', { class: 'ops-kpi' }, [
          el('p', { class: 'ops-kpi__label', text: '서버 연결' }),
          el('p', { class: 'ops-kpi__value', text: (s.servers_online || 0) + ' / ' + (s.servers_total || 0) }),
          el('p', { class: 'ops-kpi__sub', text: '온라인 노드' })
        ]),
        el('article', { class: 'ops-kpi' }, [
          el('p', { class: 'ops-kpi__label', text: '활성 경보' }),
          el('p', { class: 'ops-kpi__value', text: '위험 ' + (s.alerts_crit || 0) + ' · 주의 ' + (s.alerts_warn || 0) }),
          el('p', { class: 'ops-kpi__sub', text: '자원·업데이트·연결 임계치' })
        ]),
        el('article', { class: 'ops-kpi' }, [
          el('p', { class: 'ops-kpi__label', text: '도커 컨테이너' }),
          el('p', { class: 'ops-kpi__value', text: (s.containers_running || 0) + ' / ' + (s.containers_total || 0) }),
          el('p', { class: 'ops-kpi__sub', text: '실행 중' })
        ]),
        el('article', { class: 'ops-kpi' }, [
          el('p', { class: 'ops-kpi__label', text: '미확인 보안 점검' }),
          el('p', { class: 'ops-kpi__value', text: (s.security_open || 0) + '건' }),
          el('p', { class: 'ops-kpi__sub', text: '확인 필요한 경고 항목' })
        ]),
        el('article', { class: 'ops-kpi' }, [
          el('p', { class: 'ops-kpi__label', text: '외부 워치독' }),
          el('p', { class: 'ops-kpi__value', text: (s.watchdog_down || 0) > 0 ? ('장애 ' + s.watchdog_down) : '모두 정상' }),
          el('p', { class: 'ops-kpi__sub', text: '미확인 알림 ' + (ov.unread_watchdog || 0) + '건' })
        ])
      ]);

      var alertList = ov.alerts && ov.alerts.length
        ? el('ul', { class: 'ops-alerts' }, ov.alerts.map(function (a) {
            return el('li', { class: 'ops-alert is-' + a.level }, [
              el('div', { class: 'ops-alert__top' }, [
                statusBadge(a.level, a.level === 'crit' ? '위험' : '주의'),
                el('strong', { text: a.title }),
                el('button', {
                  type: 'button',
                  class: 'btn btn--quiet btn--small',
                  onclick: function () {
                    state.selectedServer = a.server_id;
                    setTab(a.tab || 'servers');
                  }
                }, ['해당 보기 →'])
              ]),
              el('p', { class: 'help', text: a.detail }),
              el('p', { class: 'ops-alert__guide', text: '어떻게 하나요? ' + a.guide })
            ]);
          }))
        : el('p', { class: 'help', text: '지금 바로 조치할 경보가 없습니다.' });

      var alertPanel = el('section', { class: 'ops-panel' }, [
        el('div', { class: 'ops-panel__head' }, [
          el('h2', { class: 'ops-panel__title', text: '지금 확인할 일' }),
          el('span', { class: 'help', text: '임계치 규칙 기반 자동 진단' })
        ]),
        alertList
      ]);

      var cards = el('section', { class: 'ops-cards', 'aria-label': '서버 요약 카드' }, (ov.servers || []).map(function (srv) {
        var sm = srv.summary;
        return el('article', { class: 'ops-srv-card' }, [
          el('div', { class: 'ops-srv-card__head' }, [
            el('div', null, [
              el('h3', { class: 'ops-srv-card__title', text: sm.name }),
              el('p', { class: 'ops-srv-card__meta', text: sm.host + ' · 가동 ' + formatUptime(sm.uptime_sec) })
            ]),
            statusBadge(sm.status, sm.online ? (sm.status === 'crit' ? '위험' : (sm.status === 'warn' ? '주의' : '정상')) : '오프라인')
          ]),
          el('p', { class: 'help', text: sm.memo }),
          el('div', { class: 'ops-meters' }, [
            el('div', { class: 'ops-meter' }, [
              el('span', { text: 'CPU' }),
              el('progress', { max: 100, value: sm.cpu_pct }),
              el('span', { class: 'ops-meter__val', text: sm.cpu_pct.toFixed(1) + '%' })
            ]),
            el('div', { class: 'ops-meter' }, [
              el('span', { text: '메모리' }),
              el('progress', { max: 100, value: sm.mem_pct }),
              el('span', { class: 'ops-meter__val', text: sm.mem_pct.toFixed(1) + '%' })
            ]),
            el('div', { class: 'ops-meter' }, [
              el('span', { text: '디스크' }),
              el('progress', { max: 100, value: sm.disk_pct }),
              el('span', { class: 'ops-meter__val', text: sm.disk_pct.toFixed(1) + '%' })
            ])
          ]),
          el('div', { class: 'ops-bar__actions' }, [
            el('button', {
              type: 'button',
              class: 'btn btn--quiet btn--small',
              onclick: function () { state.selectedServer = sm.id; setTab('servers'); }
            }, ['서버 상세']),
            el('button', {
              type: 'button',
              class: 'btn btn--quiet btn--small',
              onclick: function () { openActionDialog(sm.id, 'health_check', ''); }
            }, ['즉시 상태 점검'])
          ])
        ]);
      }));

      return el('div', { class: 'ops' }, [kpis, alertPanel, cards]);
    }

    function renderServers(ov) {
      var list = ov.servers || [];
      if (!list.length) {
        return el('section', { class: 'ops-panel' }, [el('p', { class: 'help', text: '등록된 서버가 없습니다.' })]);
      }
      var srv = list.find(function (s) { return s.summary.id === state.selectedServer; }) || list[0];
      var sm = srv.summary;

      var picker = el('div', { class: 'ops-toolbar' }, [
        el('label', { for: 'ops-srv-select', text: '대상 서버' }),
        el('select', {
          id: 'ops-srv-select',
          onchange: function (ev) { state.selectedServer = ev.target.value; render(); }
        }, list.map(function (s) {
          var opt = el('option', { value: s.summary.id, text: s.summary.name + ' (' + s.summary.host + ')' });
          if (s.summary.id === sm.id) { opt.selected = true; }
          return opt;
        })),
        statusBadge(sm.status, sm.online ? '온라인' : '오프라인'),
        statusBadge(sm.tailscale_online ? 'ok' : 'warn', sm.tailscale_online ? ('Tailscale ' + (sm.tailscale_ip || '연결')) : 'Tailscale 끊김')
      ]);

      var hostActions = (ov.actions || []).filter(function (a) { return !a.target_kind; });
      var actionBar = el('div', { class: 'ops-actions-grid' }, hostActions.map(function (a) {
        return el('button', {
          type: 'button',
          class: a.danger === 'high' ? 'btn btn--danger btn--small' : 'btn btn--quiet btn--small',
          onclick: function () { openActionDialog(sm.id, a.id, ''); }
        }, [a.label + (a.requires_totp ? ' (OTP)' : '')]);
      }));

      var unitRows = (srv.units || []).map(function (u) {
        return el('tr', null, [
          el('td', { text: u.name }),
          el('td', null, [statusBadge(u.failed ? 'failed' : (u.active_state === 'active' ? 'active' : 'warn'), u.active_state + ' (' + u.sub_state + ')')]),
          el('td', { text: u.description || '—' }),
          el('td', null, [
            el('button', {
              type: 'button',
              class: 'btn btn--quiet btn--small',
              onclick: function () { openActionDialog(sm.id, 'service_restart', u.name); }
            }, ['재시작'])
          ])
        ]);
      });

      var expRows = (srv.exposure || []).map(function (ex) {
        return el('tr', null, [
          el('td', { text: ex.via }),
          el('td', { text: ex.public_url }),
          el('td', { text: ex.target }),
          el('td', null, [statusBadge(ex.running ? 'ok' : 'warn', ex.running ? '열림' : '닫힘')])
        ]);
      });

      return el('div', { class: 'ops' }, [
        el('section', { class: 'ops-panel' }, [
          picker,
          el('p', { class: 'help', text: 'OS: ' + (srv.os_name || '—') + ' · 커널: ' + (srv.kernel || '—') + ' · CPU: ' + (srv.cpu_model || '—') + ' · load ' + sm.load_1m.toFixed(2) }),
          renderSparkline(srv.history),
          el('p', { class: 'help', text: '실선: CPU % · 점선: 메모리 % (최근 수집 구간)' }),
          actionBar
        ]),
        el('section', { class: 'ops-panel' }, [
          el('h2', { class: 'ops-panel__title', text: 'systemd 서비스' }),
          unitRows.length
            ? el('div', { class: 'ops-tablewrap' }, [
                el('table', { class: 'ops-table' }, [
                  el('thead', null, [el('tr', null, [el('th', { text: '유닛' }), el('th', { text: '상태' }), el('th', { text: '설명' }), el('th', { text: '조치' })])]),
                  el('tbody', null, unitRows)
                ])
              ])
            : el('p', { class: 'help', text: '수집된 서비스 유닛이 없습니다.' })
        ]),
        el('section', { class: 'ops-panel' }, [
          el('h2', { class: 'ops-panel__title', text: '외부 노출 · 열린 포트' }),
          expRows.length
            ? el('div', { class: 'ops-tablewrap' }, [
                el('table', { class: 'ops-table' }, [
                  el('thead', null, [el('tr', null, [el('th', { text: '경로' }), el('th', { text: '공개 주소' }), el('th', { text: '내부 대상' }), el('th', { text: '상태' })])]),
                  el('tbody', null, expRows)
                ])
              ])
            : el('p', { class: 'help', text: '등록된 외부 노출 규칙이 없습니다.' }),
          el('p', { class: 'help', text: '열린 포트: ' + ((srv.open_ports && srv.open_ports.length) ? srv.open_ports.join(' · ') : '없음') })
        ])
      ]);
    }

    function renderContainers(ov) {
      var rows = [];
      (ov.servers || []).forEach(function (srv) {
        (srv.containers || []).forEach(function (c) {
          var running = c.state === 'running';
          var acts = [
            running
              ? el('button', { type: 'button', class: 'btn btn--quiet btn--small', onclick: function () { openActionDialog(srv.summary.id, 'container_restart', c.name); } }, ['재시작'])
              : el('button', { type: 'button', class: 'btn btn--quiet btn--small', onclick: function () { openActionDialog(srv.summary.id, 'container_start', c.name); } }, ['시작']),
            running
              ? el('button', { type: 'button', class: 'btn btn--danger btn--small', onclick: function () { openActionDialog(srv.summary.id, 'container_stop', c.name); } }, ['중지 (OTP)'])
              : null
          ];
          if (c.is_tunnel) {
            acts.push(running
              ? el('button', { type: 'button', class: 'btn btn--danger btn--small', onclick: function () { openActionDialog(srv.summary.id, 'entry_close', c.name); } }, ['인터넷 입구 닫기 (OTP)'])
              : el('button', { type: 'button', class: 'btn btn--small', onclick: function () { openActionDialog(srv.summary.id, 'entry_open', c.name); } }, ['인터넷 입구 열기']));
          }
          rows.push(el('tr', null, [
            el('td', { text: srv.summary.name }),
            el('td', null, [el('strong', { text: c.name }), c.is_tunnel ? el('span', { class: 'ops-badge is-info', text: '터널 입구' }) : null]),
            el('td', { text: c.image || '—' }),
            el('td', null, [statusBadge(running ? 'ok' : 'warn', c.status || c.state)]),
            el('td', { text: (c.ports && c.ports.length) ? c.ports.join(', ') : '내부망 전용' }),
            el('td', null, [el('div', { class: 'ops-actions-grid' }, acts)])
          ]));
        });
      });

      return el('section', { class: 'ops-panel' }, [
        el('div', { class: 'ops-panel__head' }, [
          el('h2', { class: 'ops-panel__title', text: '도커 컨테이너 · 인터넷 입구 제어' }),
          el('span', { class: 'help', text: '중지·입구 닫기 작업은 6자리 OTP 확인이 필요합니다.' })
        ]),
        rows.length
          ? el('div', { class: 'ops-tablewrap' }, [
              el('table', { class: 'ops-table' }, [
                el('thead', null, [el('tr', null, [el('th', { text: '서버' }), el('th', { text: '컨테이너' }), el('th', { text: '이미지' }), el('th', { text: '상태' }), el('th', { text: '포트' }), el('th', { text: '조치' })])]),
                el('tbody', null, rows)
              ])
            ])
          : el('p', { class: 'help', text: '실행 중이거나 수집된 컨테이너가 없습니다.' })
      ]);
    }

    function renderSecurity() {
      var sec = state.security;
      if (!sec) {
        return el('section', { class: 'ops-panel' }, [el('p', { class: 'help', text: '보안 점검 결과를 불러오는 중입니다…' })]);
      }
      var checks = (sec.checks || []).filter(function (c) {
        if (state.secFilter === 'open') { return !c.acked; }
        if (state.secFilter === 'acked') { return c.acked; }
        return true;
      });
      var filterSel = el('select', {
        'aria-label': '보안 점검 필터',
        onchange: function (ev) { state.secFilter = ev.target.value; render(); }
      }, [
        el('option', { value: 'open', text: '미확인 항목만' }),
        el('option', { value: 'all', text: '전체 항목' }),
        el('option', { value: 'acked', text: '확인 완료 항목' })
      ]);
      filterSel.value = state.secFilter;

      var rows = checks.map(function (c) {
        return el('tr', null, [
          el('td', null, [statusBadge(c.severity, c.severity === 'crit' ? '위험' : (c.severity === 'warn' ? '주의' : '양호'))]),
          el('td', { text: c.server_id || '공통' }),
          el('td', null, [el('strong', { text: c.title }), el('p', { class: 'help', text: c.detail })]),
          el('td', { text: c.guide || '—' }),
          el('td', null, [c.acked ? statusBadge('ok', '확인됨 (' + (c.ack_by || '') + ')') : statusBadge('warn', '미확인')]),
          el('td', null, [
            el('button', {
              type: 'button',
              class: 'btn btn--quiet btn--small',
              onclick: function () { openAckDialog(c); }
            }, [c.acked ? '확인 해제' : '확인 완료'])
          ])
        ]);
      });

      return el('section', { class: 'ops-panel' }, [
        el('div', { class: 'ops-panel__head' }, [
          el('h2', { class: 'ops-panel__title', text: '보안 점검 현황' }),
          el('div', { class: 'ops-toolbar' }, [filterSel])
        ]),
        rows.length
          ? el('div', { class: 'ops-tablewrap' }, [
              el('table', { class: 'ops-table' }, [
                el('thead', null, [el('tr', null, [el('th', { text: '등급' }), el('th', { text: '노드' }), el('th', { text: '점검 내용' }), el('th', { text: '권장 조치' }), el('th', { text: '상태' }), el('th', { text: '확인' })])]),
                el('tbody', null, rows)
              ])
            ])
          : el('p', { class: 'help', text: '선택한 조건에 해당하는 보안 점검 항목이 없습니다.' })
      ]);
    }

    function renderWatchdog(ov) {
      var wd = ov.watchdog || { targets: [], events: [], unread_count: 0 };
      var targetRows = (wd.targets || []).map(function (t) {
        return el('tr', null, [
          el('td', { text: t.name }),
          el('td', { text: t.kind }),
          el('td', null, [statusBadge(t.status, t.status === 'ok' ? '정상' : (t.status === 'degraded' ? '지연' : '장애'))]),
          el('td', { text: String(t.consecutive_fails || 0) }),
          el('td', { text: formatTime(t.last_check_at) }),
          el('td', { text: t.last_recovery_at ? formatTime(t.last_recovery_at) : '—' }),
          el('td', { text: t.detail || '—' })
        ]);
      });

      var evRows = (wd.events || []).map(function (ev) {
        return el('tr', null, [
          el('td', { text: formatTime(ev.timestamp) }),
          el('td', null, [statusBadge(ev.severity, ev.event_type === 'recovery' ? '복구' : (ev.event_type === 'incident' ? '장애' : ev.event_type))]),
          el('td', { text: ev.target }),
          el('td', null, [el('strong', { text: ev.title }), ev.detail ? el('p', { class: 'help', text: ev.detail }) : null]),
          el('td', { text: ev.recovery_action || '—' })
        ]);
      });

      return el('div', { class: 'ops' }, [
        el('section', { class: 'ops-panel' }, [
          el('div', { class: 'ops-panel__head' }, [
            el('h2', { class: 'ops-panel__title', text: '외부 워치독 감시 대상' }),
            el('div', { class: 'ops-bar__actions' }, [
              el('button', {
                type: 'button',
                class: 'btn btn--quiet btn--small',
                onclick: function () {
                  api('/watchdog/read', { method: 'POST', body: {} }).then(function () {
                    state.statusMsg = '워치독 알림을 모두 읽음으로 표시했습니다.';
                    return refreshAll();
                  }).catch(function (err) {
                    state.statusErr = err.message;
                    render();
                  });
                }
              }, ['모두 읽음 처리']),
              el('button', {
                type: 'button',
                class: 'btn btn--small',
                onclick: function () {
                  api('/watchdog/test', { method: 'POST', body: {} }).then(function (res) {
                    state.statusMsg = '시험 경보를 기록했습니다 (alerts.log=' + Boolean(res.alerts_log_written) + ', DM=' + (res.dm_sent || 0) + '건).';
                    return refreshAll();
                  }).catch(function (err) {
                    state.statusErr = err.message;
                    render();
                  });
                }
              }, ['시험 경보 보내기'])
            ])
          ]),
          targetRows.length
            ? el('div', { class: 'ops-tablewrap' }, [
                el('table', { class: 'ops-table' }, [
                  el('thead', null, [el('tr', null, [el('th', { text: '대상' }), el('th', { text: '방식' }), el('th', { text: '상태' }), el('th', { text: '연속 실패' }), el('th', { text: '마지막 점검' }), el('th', { text: '마지막 복구' }), el('th', { text: '상세' })])]),
                  el('tbody', null, targetRows)
                ])
              ])
            : el('p', { class: 'help', text: '수신된 워치독 상태가 없습니다.' })
        ]),
        el('section', { class: 'ops-panel' }, [
          el('h2', { class: 'ops-panel__title', text: '장애 · 복구 사건 타임라인' }),
          evRows.length
            ? el('div', { class: 'ops-tablewrap' }, [
                el('table', { class: 'ops-table' }, [
                  el('thead', null, [el('tr', null, [el('th', { text: '시각' }), el('th', { text: '구분' }), el('th', { text: '대상' }), el('th', { text: '내용' }), el('th', { text: '복구 조치' })])]),
                  el('tbody', null, evRows)
                ])
              ])
            : el('p', { class: 'help', text: '기록된 워치독 사건이 없습니다.' })
        ])
      ]);
    }

    function renderJobs(ov) {
      var jobs = ov.recent_jobs || [];
      var rows = jobs.map(function (j) {
        return el('tr', null, [
          el('td', { text: formatTime(j.created_at) }),
          el('td', { text: j.server_id }),
          el('td', { text: j.label + (j.target ? ' (' + j.target + ')' : '') }),
          el('td', { text: j.actor }),
          el('td', null, [statusBadge(j.status, j.status)]),
          el('td', { text: j.reason_text }),
          el('td', null, [
            el('button', {
              type: 'button',
              class: 'btn btn--quiet btn--small',
              onclick: function () { state.selectedJob = j; render(); }
            }, ['출력 보기'])
          ])
        ]);
      });

      return el('div', { class: 'ops' }, [
        el('section', { class: 'ops-panel' }, [
          el('h2', { class: 'ops-panel__title', text: '허용 목록 작업 실행 기록' }),
          rows.length
            ? el('div', { class: 'ops-tablewrap' }, [
                el('table', { class: 'ops-table' }, [
                  el('thead', null, [el('tr', null, [el('th', { text: '요청 시각' }), el('th', { text: '서버' }), el('th', { text: '작업' }), el('th', { text: '실행자' }), el('th', { text: '상태' }), el('th', { text: '사유' }), el('th', { text: '보기' })])]),
                  el('tbody', null, rows)
                ])
              ])
            : el('p', { class: 'help', text: '아직 실행한 작업이 없습니다.' })
        ]),
        state.selectedJob
          ? el('section', { class: 'ops-panel' }, [
              el('h2', { class: 'ops-panel__title', text: '작업 출력 · ' + state.selectedJob.label }),
              el('pre', { class: 'ops-output', text: state.selectedJob.output || '(출력 없음)' })
            ])
          : null
      ]);
    }

    function renderActionDialog() {
      var m = state.actionModal;
      if (!m) { return null; }
      var spec = m.spec;
      var form = el('form', {
        class: 'form',
        onsubmit: function (ev) {
          ev.preventDefault();
          var body = {
            server_id: m.serverId,
            action_id: spec.id,
            reason_text: m.reason
          };
          if (m.target) { body.target = m.target; }
          if (spec.requires_totp) { body.otp = m.otp; }
          api('/actions', { method: 'POST', body: body }).then(function (res) {
            state.actionModal = null;
            state.selectedJob = res.job || null;
            state.statusMsg = spec.label + ' 요청을 접수했습니다.';
            state.tab = 'jobs';
            return refreshAll();
          }).catch(function (err) {
            m.error = err.message || '작업을 실행하지 못했습니다';
            render();
            var dlg = root.querySelector('#ops-action-dialog');
            if (dlg && typeof dlg.showModal === 'function' && !dlg.open) { dlg.showModal(); }
          });
        }
      }, [
        el('div', { class: 'modal__head' }, [
          el('h2', { class: 'modal__title', id: 'ops-action-title', text: spec.label }),
          el('button', { type: 'button', class: 'btn btn--icon', 'aria-label': '닫기', onclick: function () { state.actionModal = null; render(); } }, ['×'])
        ]),
        el('div', { class: 'modal__body' }, [
          el('p', { class: 'help', text: spec.desc }),
          el('p', { class: 'help', text: '대상 서버: ' + m.serverId + (m.target ? (' · 대상: ' + m.target) : '') }),
          el('label', { class: 'field' }, [
            el('span', { class: 'field__label', text: '실행 사유 (필수 · 감사 로그 기록)' }),
            el('input', {
              id: 'ops-action-reason',
              type: 'text',
              maxlength: 500,
              required: true,
              value: m.reason,
              oninput: function (ev) { m.reason = ev.target.value; }
            })
          ]),
          spec.requires_totp
            ? el('label', { class: 'field otp-box' }, [
                el('span', { class: 'field__label', text: '인증 앱 6자리 코드 (고위험 작업 필수)' }),
                el('input', {
                  id: 'ops-action-otp',
                  type: 'text',
                  inputmode: 'numeric',
                  maxlength: 6,
                  pattern: '[0-9]{6}',
                  required: true,
                  value: m.otp,
                  oninput: function (ev) { m.otp = ev.target.value; }
                })
              ])
            : null,
          m.error ? el('p', { class: 'msg', role: 'alert', text: m.error }) : null
        ]),
        el('div', { class: 'modal__foot' }, [
          el('button', { type: 'button', class: 'btn btn--quiet', onclick: function () { state.actionModal = null; render(); } }, ['닫기']),
          el('button', { id: 'ops-action-submit', type: 'submit', class: spec.danger === 'high' ? 'btn btn--danger' : 'btn' }, ['실행하기'])
        ])
      ]);
      return el('dialog', { id: 'ops-action-dialog', class: 'modal modal--form', 'aria-labelledby': 'ops-action-title' }, [form]);
    }

    function renderAckDialog() {
      var m = state.ackModal;
      if (!m) { return null; }
      var form = el('form', {
        class: 'form',
        onsubmit: function (ev) {
          ev.preventDefault();
          api('/security/ack', {
            method: 'POST',
            body: { check_id: m.check.id, acked: m.acked, note: m.note }
          }).then(function (sec) {
            state.security = sec;
            state.ackModal = null;
            state.statusMsg = '보안 점검 확인 상태를 저장했습니다.';
            return refreshAll();
          }).catch(function (err) {
            m.error = err.message || '저장하지 못했습니다';
            render();
            var dlg = root.querySelector('#ops-ack-dialog');
            if (dlg && typeof dlg.showModal === 'function' && !dlg.open) { dlg.showModal(); }
          });
        }
      }, [
        el('div', { class: 'modal__head' }, [
          el('h2', { class: 'modal__title', id: 'ops-ack-title', text: m.acked ? '보안 점검 확인 완료' : '확인 완료 해제' }),
          el('button', { type: 'button', class: 'btn btn--icon', 'aria-label': '닫기', onclick: function () { state.ackModal = null; render(); } }, ['×'])
        ]),
        el('div', { class: 'modal__body' }, [
          el('p', { class: 'help', text: m.check.title }),
          el('label', { class: 'field' }, [
            el('span', { class: 'field__label', text: '메모 (선택 · 최대 300자)' }),
            el('input', {
              id: 'ops-ack-note',
              type: 'text',
              maxlength: 300,
              value: m.note,
              oninput: function (ev) { m.note = ev.target.value; }
            })
          ]),
          m.error ? el('p', { class: 'msg', role: 'alert', text: m.error }) : null
        ]),
        el('div', { class: 'modal__foot' }, [
          el('button', { type: 'button', class: 'btn btn--quiet', onclick: function () { state.ackModal = null; render(); } }, ['닫기']),
          el('button', { id: 'ops-ack-submit', type: 'submit', class: 'btn' }, ['저장'])
        ])
      ]);
      return el('dialog', { id: 'ops-ack-dialog', class: 'modal modal--form', 'aria-labelledby': 'ops-ack-title' }, [form]);
    }

    function render() {
      root.replaceChildren();
      if (state.statusErr) {
        root.appendChild(el('p', { class: 'ops-status-note is-err', role: 'alert', text: state.statusErr }));
      } else if (state.statusMsg) {
        root.appendChild(el('p', { class: 'ops-status-note', role: 'status', text: state.statusMsg }));
      }
      if (!state.overview) {
        root.appendChild(el('p', { class: 'help', text: state.busy ? '서버 운영 정보를 불러오는 중입니다…' : '표시할 데이터가 없습니다.' }));
        return;
      }
      var ov = state.overview;
      root.appendChild(renderTopBar(ov));
      root.appendChild(renderTabBar(ov));

      var panel = null;
      if (state.tab === 'overview') { panel = renderOverview(ov); }
      else if (state.tab === 'servers') { panel = renderServers(ov); }
      else if (state.tab === 'containers') { panel = renderContainers(ov); }
      else if (state.tab === 'security') { panel = renderSecurity(); }
      else if (state.tab === 'watchdog') { panel = renderWatchdog(ov); }
      else if (state.tab === 'jobs') { panel = renderJobs(ov); }
      if (panel) { root.appendChild(panel); }

      var actDlg = renderActionDialog();
      if (actDlg) { root.appendChild(actDlg); }
      var ackDlg = renderAckDialog();
      if (ackDlg) { root.appendChild(ackDlg); }
    }

    window.addEventListener('hashchange', function () {
      var next = hashTab();
      if (next !== state.tab) { setTab(next); }
    });

    refreshAll();
    return { refreshAll: refreshAll, setTab: setTab };
  }

  window.MoaOpsConsole = Object.freeze({ mount: mountOpsConsole });

  var elRoot = document.getElementById('ops-app');
  if (elRoot) {
    mountOpsConsole(elRoot);
  }
})();
