import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');
const opsJsPath = path.join(repoRoot, 'public/assets/ops.js');
const opsJsSource = fs.readFileSync(opsJsPath, 'utf8');

function createMockDom() {
  let styleMutations = 0;

  class MockTextNode {
    constructor(text) {
      this.nodeType = 3;
      this._text = String(text ?? '');
      this.parentNode = null;
    }
    get textContent() {
      return this._text;
    }
    set textContent(v) {
      this._text = String(v ?? '');
    }
  }

  class MockElement {
    constructor(tagName, namespaceURI = 'http://www.w3.org/1999/xhtml') {
      this.nodeType = 1;
      this.tagName = String(tagName).toLowerCase();
      this.namespaceURI = namespaceURI;
      this.attributes = new Map();
      this.children = [];
      this.listeners = new Map();
      this.parentNode = null;
      this.open = false;
      this.selected = false;
      this.disabled = false;
      this._value = '';
      this.style = new Proxy(
        {},
        {
          set(_target, prop, val) {
            styleMutations += 1;
            throw new Error(`CSP policy forbids inline style mutation: ${String(prop)}=${String(val)}`);
          },
        }
      );
    }

    get id() {
      return this.attributes.get('id') || '';
    }
    set id(v) {
      this.setAttribute('id', v);
    }

    get className() {
      return this.attributes.get('class') || '';
    }
    set className(v) {
      this.setAttribute('class', v);
    }

    get value() {
      return this._value;
    }
    set value(v) {
      this._value = String(v ?? '');
    }

    get textContent() {
      return this.children.map((c) => c.textContent).join('');
    }
    set textContent(v) {
      this.children = [];
      if (v !== '' && v !== null && v !== undefined) {
        this.appendChild(new MockTextNode(v));
      }
    }

    setAttribute(k, v) {
      const key = String(k);
      const val = String(v);
      this.attributes.set(key, val);
      if (key === 'value') {
        this._value = val;
      }
      if (key === 'disabled') {
        this.disabled = true;
      }
    }

    getAttribute(k) {
      const key = String(k);
      return this.attributes.has(key) ? this.attributes.get(key) : null;
    }

    appendChild(child) {
      child.parentNode = this;
      this.children.push(child);
      return child;
    }

    replaceChildren(...nodes) {
      this.children = [];
      for (const n of nodes) {
        this.appendChild(n);
      }
    }

    addEventListener(type, fn) {
      const list = this.listeners.get(type) || [];
      list.push(fn);
      this.listeners.set(type, list);
    }

    dispatch(type, extra = {}) {
      const ev = {
        type,
        target: this,
        defaultPrevented: false,
        preventDefault() {
          this.defaultPrevented = true;
        },
        ...extra,
      };
      for (const fn of this.listeners.get(type) || []) {
        fn(ev);
      }
      return ev;
    }

    showModal() {
      this.open = true;
    }

    close() {
      this.open = false;
    }

    _walk(out = []) {
      for (const c of this.children) {
        if (c.nodeType === 1) {
          out.push(c);
          c._walk(out);
        }
      }
      return out;
    }

    querySelectorAll(selector) {
      const all = this._walk([]);
      if (selector.startsWith('#')) {
        const targetId = selector.slice(1);
        return all.filter((el) => el.id === targetId);
      }
      if (selector.startsWith('[') && selector.endsWith(']')) {
        const inner = selector.slice(1, -1);
        const eqIdx = inner.indexOf('=');
        if (eqIdx === -1) {
          return all.filter((el) => el.getAttribute(inner) !== null);
        }
        const attr = inner.slice(0, eqIdx).trim();
        const rawVal = inner.slice(eqIdx + 1).trim().replace(/^["']|["']$/g, '');
        return all.filter((el) => el.getAttribute(attr) === rawVal);
      }
      const tag = selector.toLowerCase();
      return all.filter((el) => el.tagName === tag);
    }

    querySelector(selector) {
      return this.querySelectorAll(selector)[0] || null;
    }
  }

  const root = new MockElement('section');
  root.setAttribute('id', 'ops-app');
  root.setAttribute('data-api-base', '/tbox/api/admin/ops');
  root.setAttribute('data-csrf', 'csrf-test-token');

  const assignedUrls = [];
  const winListeners = new Map();

  const document = {
    createElement(tag) {
      return new MockElement(tag, 'http://www.w3.org/1999/xhtml');
    },
    createElementNS(ns, tag) {
      return new MockElement(tag, ns);
    },
    createTextNode(txt) {
      return new MockTextNode(txt);
    },
    getElementById(id) {
      return id === 'ops-app' ? root : null;
    },
  };

  const windowObj = {
    location: {
      _hash: '',
      get hash() {
        return this._hash;
      },
      set hash(v) {
        const s = String(v || '');
        this._hash = s ? (s.startsWith('#') ? s : '#' + s) : '';
      },
      assign(url) {
        assignedUrls.push(url);
      },
    },
    addEventListener(type, fn) {
      const list = winListeners.get(type) || [];
      list.push(fn);
      winListeners.set(type, list);
    },
  };

  return {
    root,
    document,
    windowObj,
    assignedUrls,
    getStyleMutations: () => styleMutations,
  };
}

function makeSampleOverview() {
  const xssName = 'MOA 노드 <img src=x onerror=alert(1)>';
  const xssAlert = '디스크 경고 <img src=x onerror=alert(2)>';
  return {
    data_mode: 'synthetic',
    generated_at: '2026-12-08T10:00:00+09:00',
    unread_watchdog: 1,
    summary: {
      servers_online: 1,
      servers_total: 1,
      alerts_crit: 0,
      alerts_warn: 1,
      containers_running: 1,
      containers_total: 1,
      security_open: 1,
      watchdog_down: 0,
    },
    alerts: [
      {
        level: 'warn',
        server_id: 'moa-app',
        tab: 'servers',
        title: xssAlert,
        detail: '테스트 상세 내용',
        guide: '큰 폴더 찾기를 확인하세요.',
      },
    ],
    actions: [
      {
        id: 'health_check',
        group: 'watchdog',
        label: '즉시 상태 점검',
        danger: 'low',
        target_kind: null,
        requires_totp: false,
        desc: '상태 재점검',
      },
      {
        id: 'entry_close',
        group: 'security',
        label: '인터넷 입구 닫기',
        danger: 'high',
        target_kind: 'container',
        requires_totp: true,
        desc: '터널 중지',
      },
      {
        id: 'service_restart',
        group: 'service',
        label: '서비스 재시작',
        danger: 'medium',
        target_kind: 'unit',
        requires_totp: false,
        desc: '유닛 재시작',
      },
    ],
    servers: [
      {
        summary: {
          id: 'moa-app',
          name: xssName,
          host: '192.0.2.10',
          role: 'app',
          memo: '테스트 메모',
          online: true,
          status: 'ok',
          uptime_sec: 7200,
          cpu_pct: 12.5,
          mem_pct: 48.0,
          disk_pct: 52.0,
          load_1m: 0.42,
          tailscale_online: true,
          tailscale_ip: '100.64.0.10',
        },
        os_name: 'Ubuntu 24.04',
        kernel: '6.8.0',
        cpu_model: 'vCPU',
        history: [
          { ts: '10:00', cpu_pct: 10, mem_pct: 45, disk_pct: 52, load_1m: 0.4 },
          { ts: '10:05', cpu_pct: 12.5, mem_pct: 48, disk_pct: 52, load_1m: 0.42 },
        ],
        units: [
          {
            name: 'moa-rust.service',
            active_state: 'active',
            sub_state: 'running',
            description: 'MOA Rust',
            failed: false,
          },
        ],
        containers: [
          {
            name: 'moa-cloudflared',
            image: 'cloudflare/cloudflared:latest',
            state: 'running',
            status: 'Up 2 hours',
            ports: ['8080->8080'],
            is_tunnel: true,
          },
        ],
        exposure: [
          {
            via: 'Cloudflare Tunnel',
            public_url: 'https://moa.example.invalid',
            target: 'http://127.0.0.1:8080',
            running: true,
          },
        ],
        open_ports: ['127.0.0.1:8080'],
      },
    ],
    watchdog: {
      unread_count: 1,
      targets: [
        {
          id: 'moa-server',
          name: 'MOA 웹 서버',
          kind: 'http',
          status: 'ok',
          consecutive_fails: 0,
          last_check_at: '2026-12-08T10:00:00+09:00',
          last_recovery_at: null,
          detail: 'HTTP 200',
        },
      ],
      events: [
        {
          event_id: '00000000-0000-0000-0000-000000000001',
          timestamp: '2026-12-08T09:50:00+09:00',
          event_type: 'recovery',
          severity: 'ok',
          source: 'watchdog',
          target: 'moa-server',
          title: 'MOA 웹 서버 복구 완료',
          detail: '정상 응답',
          recovery_action: 'moa-rust 재시작',
        },
      ],
    },
    recent_jobs: [
      {
        job_id: '00000000-0000-0000-0000-000000000010',
        created_at: '2026-12-08T09:40:00+09:00',
        server_id: 'moa-app',
        action_id: 'health_check',
        label: '즉시 상태 점검',
        target: null,
        actor: 'admin',
        status: 'succeeded',
        reason_text: '정기 점검',
        output: 'all units active',
      },
    ],
  };
}

async function flushMicrotasks(rounds = 4) {
  for (let i = 0; i < rounds; i += 1) {
    await new Promise((resolve) => setImmediate(resolve));
  }
}

async function runTests() {
  const dom = createMockDom();
  const requests = [];
  let forceReauthNext = false;

  const mockSecurity = {
    collected_at: '2026-12-08T10:00:00+09:00',
    checks: [
      {
        id: 'moa-app:reboot',
        server_id: 'moa-app',
        category: 'patch',
        severity: 'warn',
        title: '커널 재부팅 대기',
        detail: '테스트',
        guide: '점검 시간에 재부팅',
        acked: false,
        ack_note: '',
        ack_by: '',
      },
    ],
  };

  async function mockFetch(url, opts = {}) {
    requests.push({ url, method: opts.method || 'GET', headers: opts.headers || {}, body: opts.body });
    if (forceReauthNext) {
      forceReauthNext = false;
      return {
        ok: false,
        status: 403,
        async json() {
          return { next: 'reauth', error: '재인증 필요' };
        },
      };
    }
    if (url.endsWith('/overview')) {
      return { ok: true, status: 200, async json() { return makeSampleOverview(); } };
    }
    if (url.endsWith('/security')) {
      return { ok: true, status: 200, async json() { return mockSecurity; } };
    }
    if (url.endsWith('/security/ack')) {
      return {
        ok: true,
        status: 200,
        async json() {
          return {
            collected_at: mockSecurity.collected_at,
            checks: [{ ...mockSecurity.checks[0], acked: true, ack_by: 'admin', ack_note: '확인함' }],
          };
        },
      };
    }
    if (url.endsWith('/actions')) {
      const body = JSON.parse(opts.body);
      return {
        ok: true,
        status: 200,
        async json() {
          return {
            job: {
              job_id: '00000000-0000-0000-0000-000000000099',
              server_id: body.server_id,
              action_id: body.action_id,
              label: body.action_id,
              status: 'queued',
              reason_text: body.reason_text,
              output: '',
            },
          };
        },
      };
    }
    if (url.endsWith('/watchdog/read')) {
      return { ok: true, status: 200, async json() { return { ok: true, unread_count: 0 }; } };
    }
    if (url.endsWith('/watchdog/test')) {
      return { ok: true, status: 200, async json() { return { ok: true, alerts_log_written: true, dm_sent: 1 }; } };
    }
    return { ok: false, status: 404, async json() { return { error: 'not found' }; } };
  }

  const sandbox = {
    window: dom.windowObj,
    document: dom.document,
    fetch: mockFetch,
    Object,
    Array,
    Number,
    String,
    Boolean,
    JSON,
    Math,
    Date,
    Error,
    Promise,
  };
  sandbox.window.document = dom.document;
  vm.createContext(sandbox);
  vm.runInContext(opsJsSource, sandbox);

  await flushMicrotasks();

  // 1. Overview & synthetic badge + XSS safety
  assert.ok(dom.root.textContent.includes('합성 데모 (OPS_DATA_DIR 미연결)'));
  assert.ok(dom.root.textContent.includes('MOA 노드 <img src=x onerror=alert(1)>'));
  assert.ok(dom.root.textContent.includes('디스크 경고 <img src=x onerror=alert(2)>'));
  assert.equal(dom.root.querySelectorAll('img').length, 0, 'XSS payload must never instantiate an <img> node');

  // 2. health_check dialog has reason but NO otp input
  const healthBtn = dom.root.querySelectorAll('button').find((b) => b.textContent === '즉시 상태 점검');
  assert.ok(healthBtn, 'expected 즉시 상태 점검 button');
  healthBtn.dispatch('click');
  assert.ok(dom.root.querySelector('#ops-action-dialog'));
  assert.ok(dom.root.querySelector('#ops-action-reason'));
  assert.equal(dom.root.querySelector('#ops-action-otp'), null);
  const closeHealthBtn = dom.root.querySelectorAll('button').find((b) => b.textContent === '닫기');
  closeHealthBtn.dispatch('click');
  assert.equal(dom.root.querySelector('#ops-action-dialog'), null);

  // 3. Servers tab -> SVG sparkline namespace check
  dom.root.querySelector('[data-ops-tab="servers"]').dispatch('click');
  assert.equal(dom.windowObj.location.hash, '#servers');
  const svgEl = dom.root.querySelector('svg');
  assert.ok(svgEl, 'expected sparkline svg on servers tab');
  assert.equal(svgEl.namespaceURI, 'http://www.w3.org/2000/svg');

  // 4. Containers tab -> entry_close dialog requires OTP and sends CSRF header
  dom.root.querySelector('[data-ops-tab="containers"]').dispatch('click');
  const closeEntryBtn = dom.root.querySelectorAll('button').find((b) => b.textContent === '인터넷 입구 닫기 (OTP)');
  assert.ok(closeEntryBtn, 'expected tunnel stop button');
  closeEntryBtn.dispatch('click');

  const reasonInput = dom.root.querySelector('#ops-action-reason');
  const otpInput = dom.root.querySelector('#ops-action-otp');
  assert.ok(reasonInput && otpInput, 'entry_close modal must require both reason and OTP');
  reasonInput.value = '긴급 점검';
  reasonInput.dispatch('input');
  otpInput.value = '123456';
  otpInput.dispatch('input');

  const actionForm = dom.root.querySelector('#ops-action-dialog').querySelector('form');
  actionForm.dispatch('submit');
  await flushMicrotasks();

  const actionPost = requests.find((r) => r.url.endsWith('/actions'));
  assert.ok(actionPost, 'expected POST /actions');
  assert.equal(actionPost.headers['X-CSRF-Token'], 'csrf-test-token');
  assert.deepEqual(JSON.parse(actionPost.body), {
    server_id: 'moa-app',
    action_id: 'entry_close',
    reason_text: '긴급 점검',
    target: 'moa-cloudflared',
    otp: '123456',
  });

  // 5. Security tab fetches /security and submits ack with CSRF
  dom.root.querySelector('[data-ops-tab="security"]').dispatch('click');
  await flushMicrotasks();
  assert.ok(requests.some((r) => r.url.endsWith('/security')));
  const ackBtn = dom.root.querySelectorAll('button').find((b) => b.textContent === '확인 완료');
  assert.ok(ackBtn);
  ackBtn.dispatch('click');
  const noteInput = dom.root.querySelector('#ops-ack-note');
  noteInput.value = '야간 점검 예정';
  noteInput.dispatch('input');
  dom.root.querySelector('#ops-ack-dialog').querySelector('form').dispatch('submit');
  await flushMicrotasks();
  const ackPost = requests.find((r) => r.url.endsWith('/security/ack'));
  assert.ok(ackPost);
  assert.equal(ackPost.headers['X-CSRF-Token'], 'csrf-test-token');
  assert.deepEqual(JSON.parse(ackPost.body), {
    check_id: 'moa-app:reboot',
    acked: true,
    note: '야간 점검 예정',
  });

  // 6. Watchdog tab -> read & test endpoints with CSRF
  dom.root.querySelector('[data-ops-tab="watchdog"]').dispatch('click');
  const readBtn = dom.root.querySelectorAll('button').find((b) => b.textContent === '모두 읽음 처리');
  assert.ok(readBtn);
  readBtn.dispatch('click');
  await flushMicrotasks();
  const testBtn = dom.root.querySelectorAll('button').find((b) => b.textContent === '시험 경보 보내기');
  assert.ok(testBtn);
  testBtn.dispatch('click');
  await flushMicrotasks();
  assert.equal(
    requests.find((r) => r.url.endsWith('/watchdog/read'))?.headers['X-CSRF-Token'],
    'csrf-test-token'
  );
  assert.equal(
    requests.find((r) => r.url.endsWith('/watchdog/test'))?.headers['X-CSRF-Token'],
    'csrf-test-token'
  );

  // 7. Jobs tab & 403 reauth redirect handling
  dom.root.querySelector('[data-ops-tab="jobs"]').dispatch('click');
  assert.ok(dom.root.textContent.includes('허용 목록 작업 실행 기록'));

  forceReauthNext = true;
  const refreshBtn = dom.root.querySelectorAll('button').find((b) => b.textContent === '새로고침');
  refreshBtn.dispatch('click');
  await flushMicrotasks();
  assert.ok(dom.assignedUrls.includes('/tbox/reauth?to=admin_servers'));
  assert.equal(dom.getStyleMutations(), 0, 'zero inline style mutations required');

  console.log('test_ops_ui.mjs passed (7 scenarios, 0 inline styles, 0 XSS)');
}

await runTests();
