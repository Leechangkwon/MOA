import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '../..');
const reviewJsPath = path.join(repoRoot, 'public/assets/review.js');
const reviewJsSource = fs.readFileSync(reviewJsPath, 'utf8');

function createMockEnv(search = '') {
  class MockText {
    constructor(t) {
      this.nodeType = 3;
      this.textContent = String(t ?? '');
      this.parentNode = null;
    }
  }

  class MockClassList {
    constructor(owner) {
      this.owner = owner;
    }
    _set() {
      return new Set(String(this.owner.className || '').split(/\s+/).filter(Boolean));
    }
    _save(s) {
      this.owner.className = Array.from(s).join(' ');
    }
    add(...cls) {
      const s = this._set();
      cls.forEach((c) => s.add(c));
      this._save(s);
    }
    remove(...cls) {
      const s = this._set();
      cls.forEach((c) => s.delete(c));
      this._save(s);
    }
    contains(c) {
      return this._set().has(c);
    }
  }

  class MockElement {
    constructor(tagName) {
      this.nodeType = 1;
      this.tagName = String(tagName).toLowerCase();
      this.attributes = new Map();
      this.children = [];
      this.listeners = new Map();
      this.parentNode = null;
      this.hidden = false;
      this.open = false;
      this.disabled = false;
      this.selected = false;
      this.value = '';
      this.classList = new MockClassList(this);
      this.style = new Proxy(
        {},
        {
          set(_t, prop, val) {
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
    setAttribute(k, v) {
      this.attributes.set(String(k), String(v));
    }
    getAttribute(k) {
      return this.attributes.has(k) ? this.attributes.get(k) : null;
    }
    appendChild(child) {
      if (child.parentNode) {
        const idx = child.parentNode.children.indexOf(child);
        if (idx >= 0) child.parentNode.children.splice(idx, 1);
      }
      child.parentNode = this;
      this.children.push(child);
      return child;
    }
    replaceChildren(...nodes) {
      this.children.forEach((c) => {
        c.parentNode = null;
      });
      this.children = [];
      nodes.forEach((n) => {
        if (typeof n === 'string') {
          this.appendChild(new MockText(n));
        } else if (n) {
          this.appendChild(n);
        }
      });
    }
    get textContent() {
      return this.children.map((c) => c.textContent).join('');
    }
    set textContent(v) {
      this.children = [new MockText(String(v ?? ''))];
    }
    addEventListener(type, fn) {
      const list = this.listeners.get(type) || [];
      list.push(fn);
      this.listeners.set(type, list);
    }
    dispatch(type, extra = {}) {
      const ev = { type, target: this, preventDefault() {}, ...extra };
      const list = this.listeners.get(type) || [];
      list.forEach((fn) => fn(ev));
    }
    closest() {
      return null;
    }
    showModal() {
      this.open = true;
    }
    close() {
      this.open = false;
    }
    querySelectorAll(sel) {
      const out = [];
      const cls = sel.startsWith('.') ? sel.slice(1) : null;
      const walk = (node) => {
        for (const c of node.children) {
          if (c.nodeType === 1) {
            if ((cls && c.classList.contains(cls)) || (!cls && c.tagName === sel.toLowerCase())) {
              out.push(c);
            }
            walk(c);
          }
        }
      };
      walk(this);
      return out;
    }
  }

  const root = new MockElement('section');
  root.id = 'review-index-app';
  root.setAttribute('data-csrf', 'csrf-token-review-123');
  root.setAttribute('data-user-id', '42');
  root.setAttribute('data-role', 'Employee');
  root.setAttribute('data-can-write', '1');

  const body = new MockElement('body');
  body.appendChild(root);

  const findById = (node, id) => {
    if (node.nodeType === 1 && node.id === id) return node;
    for (const c of node.children || []) {
      const found = findById(c, id);
      if (found) return found;
    }
    return null;
  };

  const docObj = {
    body,
    createElement(tag) {
      return new MockElement(tag);
    },
    getElementById(id) {
      return findById(body, id);
    },
    addEventListener() {},
  };

  const calls = [];
  const sampleDocs = [
    {
      id: 1,
      public_id: '11111111-1111-4111-8111-111111111111',
      title: '구매실 교육자료 <img src=x onerror=alert(1)>',
      description: '안전 <script>alert(1)</script> 테스트 설명',
      visibility: 'team',
      team_id: 3,
      team_name: '구매실',
      current_version: 1,
      created_by: 42,
      owner_username: 'buyer1',
      owner_display_name: '이창권',
      latest_file_kind: 'html',
      latest_page_count: 12,
      latest_render_status: 'ready',
      feedback_pages: 4,
      open_comments: 2,
      updated_at: '2026-12-09T09:00:00Z',
    },
    {
      id: 2,
      public_id: '22222222-2222-4222-8222-222222222222',
      title: '전사 규정 안내서.pdf',
      description: '전사 공유 문서',
      visibility: 'company',
      team_id: null,
      team_name: null,
      current_version: 2,
      created_by: 99,
      owner_username: 'planner',
      owner_display_name: '기획실',
      latest_file_kind: 'pdf',
      latest_page_count: 6,
      latest_render_status: 'ready',
      feedback_pages: 0,
      open_comments: 0,
      updated_at: '2026-12-08T10:00:00Z',
    },
  ];

  let replacedLocation = '';
  const sandbox = {
    document: docObj,
    Element: MockElement,
    location: {
      pathname: '/review/',
      search,
      href: 'https://moa.qaredi.com/review/' + search,
      replace(nextUrl) {
        replacedLocation = nextUrl;
      },
    },
    Headers,
    URLSearchParams,
    FormData,
    fetch: async (url, init = {}) => {
      const headers = {};
      if (init.headers instanceof Headers) {
        init.headers.forEach((v, k) => {
          headers[k.toLowerCase()] = v;
        });
      }
      calls.push({ url, method: init.method || 'GET', headers, body: init.body });
      if (url === '/review/api/docs') {
        return {
          ok: true,
          status: 200,
          json: async () => ({
            docs: sampleDocs,
            teams: [{ id: 3, name: '구매실', is_active: true }],
            user: { id: 42, role: 'Employee', team_id: 3, can_write: true },
          }),
        };
      }
      if (url === '/review/api/docs/import') {
        return {
          ok: true,
          status: 201,
          json: async () => ({
            doc: { public_id: '33333333-3333-4333-8333-333333333333', title: '가져온 문서' },
          }),
        };
      }
      return { ok: true, status: 200, json: async () => ({}) };
    },
    setTimeout,
    clearTimeout,
    encodeURIComponent,
    Date,
    Number,
    String,
    Array,
    Object,
    Math,
    JSON,
    Promise,
  };
  sandbox.globalThis = sandbox;
  return {
    sandbox,
    root,
    calls,
    getReplacedLocation: () => replacedLocation,
  };
}

// 1. Test index list rendering + XSS neutralization + scope filtering
{
  const env = createMockEnv('');
  vm.runInNewContext(reviewJsSource, env.sandbox);
  await new Promise((r) => setTimeout(r, 30));

  const cards = env.root.querySelectorAll('.review-card');
  assert.equal(cards.length, 2, 'Should render 2 review cards');
  assert.equal(env.root.querySelectorAll('img').length, 0, 'XSS payload must not create <img> nodes');
  assert.equal(env.root.querySelectorAll('script').length, 0, 'XSS payload must not create <script> nodes');
  assert.ok(cards[0].textContent.includes('<img src=x onerror=alert(1)>'), 'Title text stays literal via textContent');

  const titleLinks = env.root.querySelectorAll('.review-card__title-link');
  assert.equal(titleLinks.length, 2, 'Each card title should have a direct link');
  assert.equal(titleLinks[0].getAttribute('href'), '/review/11111111-1111-4111-8111-111111111111');

  const reviewCss = fs.readFileSync(path.join(repoRoot, 'public/assets/review.css'), 'utf8');
  assert.equal(/var\(--ink\b/.test(reviewCss), false, 'review.css must not use undefined --ink variable');
  const moaCss = fs.readFileSync(path.join(repoRoot, 'public/assets/moa.css'), 'utf8');
  assert.ok(moaCss.includes('[data-service="review"]'), 'moa.css must define --service-color for review');
  assert.ok(moaCss.includes('[data-service="sql"]'), 'moa.css must define --service-color for sql');

  const hook = env.sandbox.__MOA_REVIEW_TEST_HOOK__;
  hook.setState({ scope: 'mine', search: '' });
  assert.equal(hook.filterDocs().length, 1, 'Mine filter matches owner 42');
  hook.setState({ scope: 'company', search: '' });
  assert.equal(hook.filterDocs().length, 1, 'Company filter matches 전사 공유');
  hook.setState({ scope: 'all', search: '전사' });
  assert.equal(hook.filterDocs().length, 1, 'Search narrows to matching title/desc');
}

// 2. Test import flow & X-CSRF-Token attachment
{
  const targetFileId = 'aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa';
  const env = createMockEnv(`?import=tbox&file_id=${targetFileId}`);
  vm.runInNewContext(reviewJsSource, env.sandbox);
  await new Promise((r) => setTimeout(r, 40));

  const importCall = env.calls.find((c) => c.url === '/review/api/docs/import');
  assert.ok(importCall, 'Auto-import should call POST /review/api/docs/import');
  assert.equal(importCall.method, 'POST');
  assert.equal(importCall.headers['x-csrf-token'], 'csrf-token-review-123');
  const parsedBody = JSON.parse(importCall.body);
  assert.equal(parsedBody.source, 'tbox');
  assert.equal(parsedBody.file_id, targetFileId);
  assert.equal(env.getReplacedLocation(), '/review/33333333-3333-4333-8333-333333333333');
}

console.log('test_review_ui.mjs: ALL PASSED');
