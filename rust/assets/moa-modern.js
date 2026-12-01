/**
 * MOA Rust M1 client runtime (strict CSP, zero inline/eval, textContent only).
 * - IME-safe Enter handling (Korean composition keyCode 229 / isComposing guard)
 * - Accessible validation announcements + focus on first invalid control
 * - Real M1 endpoints: login (+ sequential 2-step OTP), logout, password, TOTP MFA, high contrast, activity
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
    prevBtn.onclick = () => loadActivity(page - 1);
  }
  if (nextBtn) {
    nextBtn.disabled = page >= totalPages;
    nextBtn.onclick = () => loadActivity(page + 1);
  }
}

document.addEventListener('DOMContentLoaded', () => {
  for (const form of document.querySelectorAll('form[data-moa-form]')) {
    attachImeGuard(form);
    for (const control of form.querySelectorAll('input, select, textarea')) {
      control.addEventListener('input', () => {
        if (control.validity.valid) clearFieldError(control);
      });
    }
    form.addEventListener('submit', (event) => {
      event.preventDefault();
      const kind = form.dataset.moaForm;
      if (kind === 'login') void handleLoginSubmit(form);
      else if (kind === 'password') void handlePasswordSubmit(form);
      else if (kind === 'mfa-confirm') void handleMfaConfirmSubmit(form);
      else if (kind === 'mfa-disable') void handleMfaDisableSubmit(form);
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
  }
});
