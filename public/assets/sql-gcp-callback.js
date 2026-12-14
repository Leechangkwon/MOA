(function () {
  'use strict';

  var msgEl = document.getElementById('sql-gcp-cb-msg');
  function setText(txt) {
    if (msgEl) msgEl.textContent = String(txt || '');
  }

  try {
    var rawHash = String(window.location.hash || '').replace(/^#/, '');
    if (window.history && typeof window.history.replaceState === 'function') {
      window.history.replaceState(null, '', window.location.pathname);
    }

    var params = new URLSearchParams(rawHash);
    var payload = {
      type: 'moa-sql-gcp-oauth',
      accessToken: params.get('access_token') || '',
      expiresIn: Number(params.get('expires_in') || 0),
      scope: params.get('scope') || '',
      state: params.get('state') || '',
      error: params.get('error') || '',
      errorDescription: params.get('error_description') || '',
    };

    if (window.opener && !window.opener.closed) {
      window.opener.postMessage(payload, window.location.origin);
      setText(
        payload.accessToken
          ? 'Google 인증이 완료되었습니다. 이 창을 닫고 MOA SQL 워크벤치로 돌아갑니다.'
          : 'Google 인증 응답이 전달되었습니다. 이 창은 자동으로 닫힙니다.',
      );
      window.setTimeout(function () {
        window.close();
      }, 250);
    } else {
      setText('부모 SQL 워크벤치 창을 찾을 수 없습니다. 창을 닫고 다시 시도해 주세요.');
    }
  } catch (err) {
    setText('인증 콜백 처리 중 오류가 발생했습니다: ' + (err && err.message ? err.message : '알 수 없는 오류'));
  }
})();
