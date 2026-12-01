/**
 * MOA Modern Web Guidance client runtime (strict CSP, zero inline/eval, textContent only).
 * - IME-safe Enter handling (Korean composition keyCode 229 / isComposing guard)
 * - Accessible validation announcements + focus on first invalid control
 * - Clean reset scoped to form-owned error nodes
 */

function clearFieldError(input) {
  const errId = input.dataset.moaErrorId || `${input.id}-error`;
  const errEl = errId ? document.getElementById(errId) : null;
  input.removeAttribute('aria-invalid');
  if (errEl) {
    errEl.textContent = '';
  }
}

function setFieldError(input, message) {
  const errId = input.dataset.moaErrorId || `${input.id}-error`;
  const errEl = errId ? document.getElementById(errId) : null;
  input.setAttribute('aria-invalid', 'true');
  if (errEl) {
    errEl.textContent = message;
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
    if (event.key !== 'Enter') {
      return;
    }
    const target = event.target;
    if (!(target instanceof HTMLInputElement)) {
      return;
    }
    if (composing || event.isComposing || event.keyCode === 229) {
      event.preventDefault();
    }
  });
}

function bindAccessibleForm(form) {
  attachImeGuard(form);

  const statusBox = document.getElementById('form-status');
  const controls = Array.from(form.querySelectorAll('input, select, textarea'));

  for (const control of controls) {
    control.addEventListener('input', () => {
      if (control.validity.valid) {
        clearFieldError(control);
      }
    });
  }

  form.addEventListener('reset', () => {
    for (const control of controls) {
      clearFieldError(control);
    }
    if (statusBox) {
      statusBox.hidden = true;
      statusBox.textContent = '';
    }
  });

  form.addEventListener('submit', (event) => {
    let firstInvalid = null;
    for (const control of controls) {
      if (!control.checkValidity()) {
        setFieldError(control, control.validationMessage || '입력 값을 확인해 주세요.');
        if (!firstInvalid) {
          firstInvalid = control;
        }
      } else {
        clearFieldError(control);
      }
    }

    if (firstInvalid) {
      event.preventDefault();
      firstInvalid.focus();
      if (statusBox) {
        statusBox.textContent = '입력 오류가 있는 항목을 확인해 주세요.';
        statusBox.hidden = false;
      }
      return;
    }

    if (form.dataset.moaForm === 'login') {
      event.preventDefault();
      if (statusBox) {
        statusBox.textContent =
          'M0 기반 서버에서는 로그인 화면과 보안 셸을 제공합니다. 실제 세션 로그인은 M1 단계에서 연결됩니다.';
        statusBox.hidden = false;
      }
    }
  });
}

document.addEventListener('DOMContentLoaded', () => {
  const forms = document.querySelectorAll('form[data-moa-form]');
  for (const form of forms) {
    bindAccessibleForm(form);
  }
});
