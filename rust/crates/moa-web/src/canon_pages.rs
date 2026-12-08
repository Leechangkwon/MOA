use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::Path;

use crate::assets::asset_url;
use crate::html::{escape_html, DesignPrefs};
use crate::pages::PageUser;
use crate::shell::{
    render_canonical_shell, render_design_dialog, render_icon_templates, render_moa_icon,
    render_moa_wordmark, ShellOptions,
};
use crate::wiki::{BookMeta, WikiArticle, WikiIndex, BOOKS};

fn render_mfa_enroll_fragment() -> &'static str {
    r##"<div id="mfa-off" hidden>
  <button id="mfa-enroll" class="btn" type="button">2단계 인증 켜기</button>
  <div id="mfa-setup" class="mfa-setup" hidden>
    <p class="help">인증 앱(Google Authenticator · Microsoft Authenticator · 1Password 등)으로 아래 QR 코드를 스캔한 뒤 6자리 확인 코드를 입력하세요.</p>
    <div class="mfa__qr-box">
      <canvas id="mfa-qr" class="mfa-qr" width="0" height="0" hidden role="img" aria-label="2단계 인증 QR 코드"></canvas>
      <p><a id="mfa-uri-link" class="btn btn--quiet btn--small" href="#" hidden>이 기기의 인증 앱에서 열기</a></p>
      <p class="help">수동 비밀키: <code id="mfa-secret"></code></p>
      <p class="help">URI: <code id="mfa-uri"></code></p>
    </div>
    <form id="mfa-confirm-form" class="form" autocomplete="off">
      <label class="field otp-box" for="mfa-code">
        <span class="field__label">인증 앱의 6자리 코드</span>
        <input id="mfa-code" type="text" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" maxlength="6" required>
      </label>
      <button id="mfa-confirm" class="btn" type="submit">확인하고 켜기</button>
    </form>
  </div>
</div>"##
}

pub fn render_login_page(assets_dir: &Path, prefs: &DesignPrefs, data_to: &str) -> String {
    let wm = render_moa_wordmark();
    let favicon = asset_url(assets_dir, "moa-favicon.svg");
    let app_css = asset_url(assets_dir, "app.css");
    let design_css = asset_url(assets_dir, "design.css");
    let moa_css = asset_url(assets_dir, "moa.css");
    let design_js = asset_url(assets_dir, "design.js");
    let app_js = asset_url(assets_dir, "app.js");
    let passkey_js = asset_url(assets_dir, "passkey.js");
    let icon_192 = asset_url(assets_dir, "qaredi-icon-192.png");
    let html_attrs = prefs.html_attrs();
    let to_esc = escape_html(data_to);
    let icons = render_icon_templates();
    let design_dialog = render_design_dialog(prefs);

    format!(
        r##"<!doctype html>
<html lang="ko"{html_attrs}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>로그인 · 모아</title>
<link rel="icon" type="image/svg+xml" href="{favicon}">
<link rel="stylesheet" href="{app_css}">
<link rel="manifest" href="/tbox/app.webmanifest">
<link rel="apple-touch-icon" href="{icon_192}">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-title" content="모아">
<link rel="stylesheet" href="{design_css}">
<link rel="stylesheet" href="{moa_css}">
<script defer src="{design_js}"></script>
</head>
<body data-page="login" data-base="/tbox" data-community-base="/community" data-to="{to_esc}">
<div class="login">
  <button type="button" class="btn btn--quiet q-design-open q-login-design" data-design-open aria-haspopup="dialog" aria-controls="q-design-dialog"><span class="q-design-dot" aria-hidden="true"></span><span data-design-name>Astra</span> · 테마</button>
  <button type="button" class="btn btn--icon btn--plain theme-toggle" data-theme-toggle aria-label="어두운 화면으로">
    <span class="icon icon--moon" data-icon="moon"></span><span class="icon icon--sun" data-icon="sun"></span>
  </button>
  <section class="login__brand">
    <div class="login__brand-top">
      <span class="login__mark"><span class="icon" data-icon="grid"></span></span>
      <span class="brand__text">
        <span class="login__brand-name">모아</span>
        <span class="login__brand-sub">{wm}</span>
      </span>
    </div>
    <div>
      <h2 class="login__lead">업무 · 자료실 · 메신저 · 우리 공간</h2>
      <p class="login__brand-sub">우리 회사의 일과 자료를 한곳에 모아. 오늘 할 일 · 팀 파일 · 회의록 · 한마디를 계정 하나로 시작하세요.</p>
    </div>
    <p class="login__foot"><a href="/">모아 홈</a> · 거부되거나 잘 안 되면 관리자에게 문의하세요.</p>
  </section>
  <section class="login__pane">
    <section class="panel panel--narrow">
      <form id="login-form" class="form" method="post" action="/tbox/api/login" autocomplete="off">
        <div class="page-head__text">
          <h1 class="page-head__title">로그인</h1>
          <p class="page-head__sub">패스키 또는 비밀번호로 로그인하세요. OTP는 설정한 계정의 비밀번호 로그인에서만 입력합니다. 로그인하면 <b>모아 홈으로</b> 들어갑니다.</p>
        </div>
        <button id="passkey-login-btn" class="btn btn--block btn--quiet" type="button" hidden>
          <span class="icon" data-icon="fingerprint"></span>지문·얼굴·기기 잠금으로 로그인
        </button>
        <button id="passkey-password-open" class="btn btn--block btn--quiet" type="button" hidden>비밀번호로 로그인</button>
        <details id="passkey-recovery" class="help" hidden>
          <summary>지문 로그인이 안 되나요?</summary>
          <p>「사용 가능한 로그인 정보 없음」은 휴대폰의 인증 서비스가 이 사이트의 패스키를 찾지 못했다는 뜻입니다. Samsung Pass와 Google 비밀번호 관리자에 저장된 패스키는 다를 수 있습니다.</p>
          <ol>
            <li>패스키를 등록했던 앱이나 브라우저에서 다시 시도하세요.</li>
            <li>계속 안 되면 아래에서 비밀번호로 로그인하세요.</li>
            <li>「내 계정 → 지문·얼굴 로그인 → 이 기기 등록하기」에서 새 패스키를 추가하고, 등록 창의 저장 서비스를 확인하세요.</li>
          </ol>
        </details>
        <label class="field">
          <span class="field__label">아이디</span>
          <input id="username" name="username" type="text" inputmode="latin" autocapitalize="none" autocorrect="off" spellcheck="false" autocomplete="username webauthn" maxlength="64" required autofocus>
        </label>
        <label class="field">
          <span class="field__label">비밀번호</span>
          <input id="password" name="password" type="password" autocomplete="current-password" maxlength="1024" required>
        </label>
        <label class="field otp-box" id="otp-field" hidden>
          <span class="field__label"><span class="icon" data-icon="lock"></span>인증 앱의 6자리 코드</span>
          <input id="otp" name="otp" type="text" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{{6}}" maxlength="6" spellcheck="false">
        </label>
        <div class="field">
          <label class="field__label" for="login-remember">
            <input id="login-remember" name="remember" type="checkbox" checked>
            <span>로그인 상태 유지 (공용 PC에서는 해제하세요)</span>
          </label>
        </div>
        <button id="login-submit" class="btn btn--block" type="submit">로그인</button>
        <p id="msg" class="msg" role="alert" aria-live="polite"></p>
      </form>
      <p class="moa-login-join">처음 오셨나요? <a href="/tbox/join">초대 링크로 회원가입 →</a></p>
      <p class="legal-links"><a href="/tbox/privacy"><strong>개인정보 처리방침</strong></a> · <a href="/tbox/terms">이용약관</a></p>
    </section>
  </section>
</div>
{icons}
<script src="{app_js}"></script>
<script src="{passkey_js}"></script>
{design_dialog}
</body>
</html>"##
    )
}

pub fn render_files_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    can_upload: bool,
    forced_step: Option<&str>,
) -> String {
    let mfa_enroll = render_mfa_enroll_fragment();
    if forced_step.is_some() {
        let gate_body = format!(
            r##"<div id="forced-gate" class="panel panel--narrow">
  <div id="forced-password" hidden>
    <h1 class="page-head__title">비밀번호 변경 필요</h1>
    <p class="help">임시 비밀번호로 로그인했습니다. 다른 기능을 쓰기 전에 새 비밀번호를 정하세요.</p>
    <form id="forced-password-form" class="form" autocomplete="off">
      <label class="field" for="forced-pw-current"><span class="field__label">현재 비밀번호</span><input id="forced-pw-current" type="password" maxlength="1024" required></label>
      <label class="field" for="forced-pw-new"><span class="field__label">새 비밀번호 (10자 이상)</span><input id="forced-pw-new" type="password" minlength="10" maxlength="1024" required></label>
      <label class="field" for="forced-pw-confirm"><span class="field__label">새 비밀번호 확인</span><input id="forced-pw-confirm" type="password" minlength="10" maxlength="1024" required></label>
      <div class="form-actions">
        <button id="forced-pw-submit" class="btn" type="submit">변경하기</button>
        <button id="forced-logout" class="btn btn--quiet" type="button">로그아웃</button>
      </div>
    </form>
  </div>
  <div id="forced-mfa" hidden>
    <h1 class="page-head__title">2단계 인증 등록 필요</h1>
    <p class="help">인증 앱으로 QR 코드를 스캔하고 6자리 코드를 확인하면 계속할 수 있습니다.</p>
    <div id="forced-mfa-slot">{mfa_enroll}</div>
  </div>
</div>"##
        );
        return render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &gate_body);
    }

    let role_kr = escape_html(user.role_korean());
    let upload_btn = if can_upload {
        r##"<button id="open-upload-btn" class="btn" type="button">파일 올리기</button>"##
    } else {
        ""
    };
    let folder_new_btn = if can_upload {
        r##"<button id="folder-new-btn" class="btn btn--quiet btn--small" type="button">새 폴더</button>"##
    } else {
        ""
    };
    let body = format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">자료실</h1>
    <p class="page-head__sub">역할({role_kr}) 권한에 맞는 폴더와 파일을 안전하게 관리합니다.</p>
  </div>
  <div class="page-head__actions">
    <button type="button" class="btn btn--quiet" data-help-open><span class="icon" data-icon="help"></span><span>사용 방법</span></button>
    {upload_btn}
  </div>
</header>
<div id="mfa-recommend" class="notice notice--recommend" hidden>
  <span>보안을 위해 2단계 인증을 켜 두세요.</span>
  <a class="btn btn--quiet btn--small" href="/tbox/settings">내 계정에서 켜기</a>
  <button id="mfa-recommend-later" class="btn btn--quiet btn--small" type="button">나중에</button>
</div>
<div id="files-ok" class="ok-note" role="status" aria-live="polite" hidden></div>
<div class="workspace">
  <aside class="panel panel--tight foldertree" id="folder-pane" aria-label="폴더">
    <div class="foldertree__head"><h2 class="panel__title">폴더</h2>{folder_new_btn}</div>
    <p class="panel__sub">폴더 이름에는 민감한 정보 대신 구분하기 쉬운 이름을 쓰세요.</p>
    <nav class="crumbs moa-crumbs-list" id="folder-crumbs" aria-label="폴더 경로"></nav>
    <ul class="foldertree__list" id="folder-list"></ul>
    <p id="folder-empty" class="muted" hidden>하위 폴더가 없습니다.</p>
    <div class="foldertree__actions" id="folder-actions" hidden>
      <button id="folder-edit-btn" class="btn btn--quiet btn--small" type="button">수정</button>
      <button id="folder-delete-btn" class="btn btn--quiet btn--small" type="button">삭제</button>
    </div>
  </aside>
  <div class="workspace__main">
    <div class="q-location" aria-label="현재 위치">
      <div><p class="q-eyebrow">자료실</p><h2 id="q-location-title">전체 루트</h2></div>
      <p id="q-location-count" class="muted" role="status"></p>
    </div>
    <div class="toolbar" id="files-views" role="group" aria-label="목록 보기">
      <button id="view-active-btn" class="btn btn--quiet btn--small" type="button" aria-pressed="true" data-files-view="active">파일 목록</button>
      <button id="view-trash-btn" class="btn btn--quiet btn--small btn--plain" type="button" aria-pressed="false" data-files-view="trash">휴지통</button>
      <button id="view-shares-btn" class="btn btn--quiet btn--small btn--plain" type="button" aria-pressed="false" data-files-view="shares">내 공유 링크</button>
    </div>
    <form id="search-form" class="toolbar" autocomplete="off">
      <input id="search-q" name="q" type="search" maxlength="200" aria-label="파일명 · 설명 검색" placeholder="파일명 · 설명 검색">
      <select id="search-sort" name="sort" aria-label="정렬 기준">
        <option value="created_at">올린 시각</option>
        <option value="name">이름</option>
        <option value="size">크기</option>
      </select>
      <select id="search-dir" name="dir" aria-label="정렬 방향">
        <option value="desc">내림차순</option>
        <option value="asc">오름차순</option>
      </select>
      <button class="btn btn--quiet" type="submit">검색</button>
    </form>
    <section class="card card--flush">
      <div class="table-wrap">
        <table class="files q-file-table">
          <thead id="files-thead">
            <tr><th scope="col">이름</th><th scope="col">크기</th><th scope="col">등급</th><th scope="col">올린 사람</th><th scope="col">시각</th><th scope="col">작업</th></tr>
          </thead>
          <tbody id="files-body"><tr><td colspan="6">목록을 불러오는 중입니다...</td></tr></tbody>
        </table>
      </div>
      <div class="table-foot">
        <span id="page-info" class="muted">1 / 1 페이지</span>
        <div class="pager">
          <button id="page-prev" class="btn btn--quiet btn--small" type="button" disabled>이전</button>
          <button id="page-next" class="btn btn--quiet btn--small" type="button" disabled>다음</button>
        </div>
      </div>
    </section>
  </div>
</div>
<dialog id="upload-dialog" class="modal modal--form" aria-labelledby="upload-dialog-title">
  <div class="modal__head"><h2 id="upload-dialog-title" class="modal__title">파일 올리기</h2><button type="button" class="btn btn--icon" data-close-dialog="upload-dialog" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body">
    <form id="upload-form" class="form">
      <label class="field" for="upload-file-input"><span class="field__label">파일 선택</span><input id="upload-file-input" name="file" type="file" required></label>
      <label class="field" for="upload-level"><span class="field__label">공개 등급</span><select id="upload-level" name="access_level"><option value="public">전체 공개 (public)</option><option value="internal" selected>사내 공유 (internal)</option><option value="team">팀 전용 (team)</option><option value="admin-only">관리자 전용 (admin-only)</option><option value="private">개인 (private)</option></select></label>
      <label class="field" id="upload-team-field" for="upload-team" hidden><span class="field__label">대상 팀</span><select id="upload-team" name="team_id"></select></label>
      <label class="field" for="upload-desc"><span class="field__label">설명</span><input id="upload-desc" name="description" type="text" maxlength="500"></label>
      <button id="upload-submit-btn" class="btn" type="submit">업로드 시작</button>
    </form>
  </div>
</dialog>
<dialog id="folder-dialog" class="modal modal--form" aria-labelledby="folder-dialog-title">
  <div class="modal__head"><h2 id="folder-dialog-title" class="modal__title">폴더</h2><button type="button" class="btn btn--icon" data-close-dialog="folder-dialog" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body">
    <form id="folder-form" class="form"><input id="folder-edit-id" type="hidden" value=""><label class="field" for="folder-name-input"><span class="field__label">폴더 이름</span><input id="folder-name-input" name="name" type="text" maxlength="50" required></label><label class="field" for="folder-level-input"><span class="field__label">폴더 등급</span><select id="folder-level-input" name="access_level"><option value="public">전체 공개</option><option value="internal" selected>사내 공유</option><option value="team">팀 전용</option><option value="admin-only">관리자 전용</option><option value="private">개인</option></select></label><label class="field" id="folder-team-field" for="folder-team-input" hidden><span class="field__label">대상 팀</span><select id="folder-team-input" name="team_id"></select></label><button class="btn" type="submit">저장</button></form>
  </div>
</dialog>
<dialog id="preview-dialog" class="modal modal--wide" aria-labelledby="preview-dialog-title">
  <div class="modal__head"><h2 id="preview-dialog-title" class="modal__title">미리보기</h2><div><a id="preview-download-link" class="btn btn--small" href="#">다운로드</a> <button type="button" class="btn btn--quiet btn--small" data-close-dialog="preview-dialog">닫기</button></div></div>
  <div id="preview-content" class="modal__body"></div>
</dialog>
<dialog id="share-dialog" class="modal modal--form" aria-labelledby="share-dialog-title">
  <div class="modal__head"><h2 id="share-dialog-title" class="modal__title">공유 링크 만들기</h2><button type="button" class="btn btn--icon" data-close-dialog="share-dialog" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body">
    <p id="share-file-name" class="help"></p>
    <form id="share-form" class="form"><input id="share-file-id" type="hidden" value=""><label class="field" for="share-hours"><span class="field__label">유효 기간 (1~168시간)</span><input id="share-hours" name="expires_hours" type="number" min="1" max="168" value="24" required></label><label class="field" for="share-max-dl"><span class="field__label">최대 다운로드 횟수 (1~10회)</span><input id="share-max-dl" name="max_downloads" type="number" min="1" max="10" value="3" required></label><label class="field" for="share-reason"><span class="field__label">발급 메모</span><input id="share-reason" name="reason_text" type="text" maxlength="500"></label><button class="btn" type="submit">공유 링크 발급</button></form>
  </div>
</dialog>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_settings_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let display_username = escape_html(&user.username);
    let display_role = escape_html(user.role_korean());
    let display_role_title = escape_html(&user.role);
    let my_display_name = user
        .display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .map(escape_html)
        .unwrap_or_else(|| "— (관리자가 정합니다)".to_string());
    let hc_checked = if user.high_contrast { " checked" } else { "" };
    let mfa_enroll = render_mfa_enroll_fragment();

    let body = format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">내 계정</h1>
    <p class="page-head__sub">비밀번호 · 2단계 인증 · 프로그램 토큰 · ChatGPT 연결을 관리합니다.</p>
  </div>
  <div class="page-head__actions">
    <button type="button" class="btn btn--quiet" data-help-open><span class="icon" data-icon="help"></span><span>사용 방법</span></button>
  </div>
</header>
<p><a class="btn btn--quiet" href="/tbox/welcome">시작 안내 · OTP · PC 비서 연결 →</a></p>
<div class="grid-2">
  <section class="panel span-all">
    <div class="panel__head"><h2 class="panel__title">ChatGPT 연결</h2><p class="panel__sub">ChatGPT에서 내 글·사진과 여행 계획을 읽고, 선택한 경우 저장하도록 허용합니다. 서버 준비 상태와 승인한 연결을 확인하거나 해제할 수 있습니다.</p></div>
    <p><a class="btn btn--quiet" href="/tbox/mcp-connect">ChatGPT 연결 설정하기</a></p>
  </section>
  <section class="panel">
    <div class="panel__head"><h2 class="panel__title">내 정보</h2><p class="panel__sub">이 화면에서 바꿀 수 없습니다.</p></div>
    <div class="info-grid">
      <div class="info-item"><span class="field__label">아이디</span><span class="info-item__value">{display_username}</span></div>
      <div class="info-item"><span class="field__label">이름</span><span class="info-item__value">{my_display_name}</span></div>
      <div class="info-item"><span class="field__label">역할</span><span class="info-item__value" title="{display_role_title}">{display_role}</span></div>
      <div class="info-item"><span class="field__label">팀</span><span class="info-item__value" id="me-team">—</span></div>
    </div>
  </section>
  <section class="panel">
    <div class="panel__head"><h2 class="panel__title">화면</h2><p class="panel__sub">이 화면에서만이 아니라 내 계정 전체에 적용됩니다.</p></div>
    <div class="form">
      <label class="field"><span class="field__label"><input id="contrast-toggle" type="checkbox"{hc_checked}> 고대비 화면</span></label>
      <p class="help">글자와 배경의 차이를 더 크게 합니다. 밝은 화면·어두운 화면 모두에 적용됩니다.</p>
    </div>
  </section>
  <section class="panel">
    <div class="panel__head"><h2 class="panel__title">디자인 테마</h2><p class="panel__sub">색과 움직임을 골라 나만의 업무 공간을 만드세요.</p></div>
    <button type="button" class="btn btn--quiet q-design-open" data-design-open aria-haspopup="dialog" aria-controls="q-design-dialog"><span class="q-design-dot" aria-hidden="true"></span><span data-design-name>Astra</span> · 테마 고르기</button>
    <p class="help">기본 테마는 이 브라우저에 저장됩니다. 고대비 설정은 계정 전체에 적용됩니다.</p>
  </section>
  <section class="panel">
    <div class="panel__head"><h2 class="panel__title">비밀번호 변경</h2><p class="panel__sub">바꾸면 <strong>다른 기기의 세션이 모두 끊기고 개인 프로그램 토큰도 모두 취소됩니다</strong>(지금 이 창은 유지됩니다).</p></div>
    <form id="password-form" class="form" autocomplete="off">
      <label class="field"><span class="field__label">현재 비밀번호</span><input id="pw-current" type="password" maxlength="1024" required></label>
      <label class="field"><span class="field__label">새 비밀번호 (10자 이상)</span><input id="pw-new" type="password" maxlength="1024" minlength="10" required></label>
      <div class="form-actions"><button id="pw-submit" class="btn" type="submit">비밀번호 바꾸기</button></div>
    </form>
  </section>
  <section class="panel span-all">
    <div class="panel__head"><h2 class="panel__title">내 공유 링크</h2><p class="panel__sub">내가 만든 링크만 보입니다. <strong>주소는 다시 볼 수 없고</strong>, 필요 없어지면 회수하세요.</p></div>
    <div class="table-wrap"><table class="files"><thead><tr><th scope="col">파일</th><th scope="col">만료</th><th scope="col">받은 횟수</th><th scope="col">상태</th><th scope="col">만든 시각</th><th scope="col">사유</th><th scope="col">작업</th></tr></thead><tbody id="shares-body"></tbody></table></div>
    <p id="shares-empty" class="muted" hidden>만든 공유 링크가 없습니다.</p>
  </section>
  <section class="panel span-all">
    <div class="org-detail__head">
      <div class="panel__head"><h2 class="panel__title">프로그램 토큰</h2><p class="panel__sub">이 계정의 권한 안에서 프로그램이 쓰는 토큰입니다. 값은 발급할 때 한 번만 보이고, 180일 뒤 만료됩니다.</p></div>
      <button id="token-issue-open" class="btn" type="button" aria-haspopup="dialog" aria-controls="token-issue-dialog" hidden><span class="icon" data-icon="plus"></span>토큰 발급</button>
    </div>
    <p id="tokens-expiring" class="notice notice--recommend" hidden>만료가 가까운 토큰이 있습니다 — 새로 발급하고 프로그램에 바꿔 심으세요</p>
    <div class="table-wrap"><table class="files"><thead><tr><th scope="col">이름</th><th scope="col">용도</th><th scope="col">앞 6자</th><th scope="col">범위</th><th scope="col">만료</th><th scope="col">마지막 사용</th><th scope="col">상태</th><th scope="col">작업</th></tr></thead><tbody id="my-tokens-body"></tbody></table></div>
    <p id="my-tokens-empty" class="muted" hidden>발급한 프로그램 토큰이 없습니다. 오른쪽 위 「토큰 발급」 으로 발급하세요.</p>
    <p id="token-issue-blocked" class="notice notice--recommend" hidden>2단계 인증을 켜야 발급할 수 있습니다 — 아래 2단계 인증 절에서 켜세요</p>
  </section>
  <section class="panel span-all" id="passkey-panel" hidden>
    <div class="org-detail__head">
      <div class="panel__head"><h2 class="panel__title">지문·얼굴 로그인</h2><p class="panel__sub">이 기기를 등록하면 다음부터 비밀번호와 2단계 코드 없이 지문이나 얼굴로 로그인합니다.</p></div>
      <button id="passkey-register-open" class="btn btn--quiet" type="button" aria-haspopup="dialog" aria-controls="passkey-register-dialog" hidden>이 기기 등록하기</button>
    </div>
    <p id="passkey-pc-note" class="muted" hidden>이 브라우저에서 기기 인증을 지원하지 않습니다. 지문·얼굴·기기 잠금을 지원하는 휴대폰이나 PC의 기본 브라우저로 열어 주세요.</p>
    <div id="passkey-ok" class="ok-note" role="status" hidden></div>
    <div class="table-wrap"><table class="files"><thead><tr><th scope="col">기기 이름</th><th scope="col">기기</th><th scope="col">등록한 날</th><th scope="col">마지막 사용</th><th scope="col">상태</th><th scope="col">작업</th></tr></thead><tbody id="passkey-body"></tbody></table></div>
    <p id="passkey-empty" class="muted" hidden>등록한 기기가 없습니다.</p>
    <p id="passkey-msg" class="msg" role="alert"></p>
  </section>
  <section class="panel span-all">
    <div class="panel__head"><h2 class="panel__title">2단계 인증</h2><p class="panel__sub">관리자 권한이 있는 계정은 반드시 켜야 하고, 그 밖의 계정은 켜 두기를 권장합니다.</p></div>
    <div class="mfa">
      <p id="mfa-state" class="muted">2단계 인증 상태를 불러오는 중…</p>
      <div class="toolbar"><button id="mfa-disable-open" class="btn btn--danger" type="button" aria-haspopup="dialog" aria-controls="mfa-disable-dialog" hidden>2단계 인증 끄기</button></div>
      {mfa_enroll}
      <p class="muted">스마트폰이 어려우면 <a href="/tbox/assets/totp-generator.html">2단계 코드 생성기</a>를 받아서 PC 에 두고 쓸 수 있습니다.</p>
    </div>
  </section>
  <section class="panel">
    <div class="panel__head"><h2 class="panel__title">약관 · 개인정보 처리방침 · AI 국외 전송 동의</h2><p class="panel__sub">동의한 판을 확인하고, AI 국외 전송 동의를 철회할 수 있습니다.</p></div>
    <p><a class="btn btn--quiet" href="/tbox/consent">약관·동의 화면 열기</a></p>
  </section>
  <section class="panel" id="delete-request-panel">
    <div class="panel__head"><h2 class="panel__title">탈퇴</h2><p class="panel__sub">탈퇴를 요청하면 관리자가 확인한 뒤 처리합니다.</p></div>
    <p class="help">처리되면 바로 로그인할 수 없고 로그인 수단이 지워집니다. 30일 뒤 이름과 아이디가 「탈퇴한 사용자 #번호」로 바뀌고 개인 공간 문서·사진 기록·여행 계획이 삭제됩니다.</p>
    <p id="delete-request-state" class="muted" role="status" hidden></p>
    <div class="toolbar"><button id="delete-request-open" class="btn btn--danger" type="button" aria-haspopup="dialog" hidden>탈퇴 요청</button></div>
    <p id="delete-request-msg" class="msg" role="alert"></p>
  </section>
</div>
<dialog id="passkey-register-dialog" class="modal modal--form" aria-labelledby="passkey-register-title">
  <div class="modal__head"><span class="preview__mark"><span class="icon" data-icon="key"></span></span><div class="preview__headtext"><h2 class="modal__title" id="passkey-register-title">이 기기 등록하기</h2><div class="modal__meta"><span>등록할 때마다 현재 비밀번호(2단계 인증을 켰으면 코드도)를 확인합니다</span></div></div><button id="passkey-register-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body">
    <form id="passkey-register-form" class="form form--grid" autocomplete="off">
      <label class="field"><span class="field__label">기기 이름</span><input id="passkey-name" type="text" maxlength="40" required><span class="help">「내 폴드」처럼 알아볼 이름입니다.</span></label>
      <label class="field"><span class="field__label">현재 비밀번호</span><input id="passkey-password" type="password" maxlength="1024" autocomplete="current-password" required></label>
      <label class="field otp-box" id="passkey-otp-field" hidden><span class="field__label">2단계 인증 코드</span><input id="passkey-otp" type="text" inputmode="numeric" pattern="[0-9]{{6}}" maxlength="6" autocomplete="one-time-code"></label>
    </form>
  </div>
  <div class="modal__foot"><p id="passkey-register-msg" class="msg" role="alert"></p><button id="passkey-register-close" class="btn btn--quiet" type="button">닫기</button><button id="passkey-register" class="btn" type="submit" form="passkey-register-form">등록하기</button></div>
</dialog>
<dialog id="token-issue-dialog" class="modal modal--form" aria-labelledby="token-issue-title">
  <div class="modal__head"><span class="preview__mark"><span class="icon" data-icon="key"></span></span><div class="preview__headtext"><h2 class="modal__title" id="token-issue-title">토큰 발급</h2><div class="modal__meta"><span>값은 발급할 때 한 번만 보이고 180일 뒤 만료됩니다</span></div></div><button id="token-issue-dialog-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body">
    <form id="token-issue-form" class="form form--grid" autocomplete="off" hidden>
      <label class="field"><span class="field__label">이름 (필수)</span><input id="token-name" type="text" maxlength="50" required></label>
      <label class="field"><span class="field__label">용도 (필수)</span><input id="token-purpose" type="text" maxlength="500" required></label>
      <label class="field field--full"><span class="field__label">허용할 기능 (필수)</span><select id="token-scope" required></select></label>
      <label class="field"><span class="field__label">현재 비밀번호</span><input id="token-password" type="password" maxlength="1024" required></label>
      <label class="field otp-box"><span class="field__label">2단계 인증 코드</span><input id="token-otp" type="text" inputmode="numeric" pattern="[0-9]{{6}}" maxlength="6" required></label>
    </form>
  </div>
  <div class="modal__foot"><p id="token-issue-msg" class="msg" role="alert"></p><button id="token-issue-dialog-close" class="btn btn--quiet" type="button">닫기</button><button id="token-issue" class="btn" type="submit" form="token-issue-form">토큰 발급</button></div>
</dialog>
<dialog id="mfa-disable-dialog" class="modal modal--form" aria-labelledby="mfa-disable-title">
  <div class="modal__head"><span class="preview__mark"><span class="icon" data-icon="shield"></span></span><div class="preview__headtext"><h2 class="modal__title" id="mfa-disable-title">2단계 인증 끄기</h2><div class="modal__meta"><span>끄려면 현재 비밀번호와 지금의 코드가 필요합니다. 관리자 계정은 인증 앱 기기 변경 시 끈 뒤 새 앱을 다시 등록해야 다른 기능을 쓸 수 있습니다.</span></div></div><button id="mfa-disable-dialog-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body">
    <form id="mfa-disable-form" class="form form--grid" autocomplete="off" hidden>
      <label class="field"><span class="field__label">현재 비밀번호</span><input id="mfa-off-password" type="password" maxlength="1024" required></label>
      <label class="field"><span class="field__label">2단계 인증 코드</span><input id="mfa-off-code" type="text" inputmode="numeric" pattern="[0-9]{{6}}" maxlength="6" required></label>
    </form>
  </div>
  <div class="modal__foot"><p id="mfa-disable-msg" class="msg" role="alert" aria-live="polite"></p><button id="mfa-disable-dialog-close" class="btn btn--quiet" type="button">닫기</button><button id="mfa-disable" class="btn btn--danger" type="submit" form="mfa-disable-form">2단계 인증 끄기</button></div>
</dialog>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_activity_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let label = escape_html(&user.person_label());
    let body = format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">내 활동</h1>
    <p class="page-head__sub">{label} 계정의 최근 보안 및 활동 기록입니다.</p>
  </div>
  <div class="page-head__actions">
    <button type="button" class="btn btn--quiet" data-help-open><span class="icon" data-icon="help"></span><span>사용 방법</span></button>
  </div>
</header>
<section class="panel" aria-label="내 활동 목록">
  <div class="table-wrap">
    <table class="files">
      <thead><tr><th scope="col">시각</th><th scope="col">요약</th><th scope="col">결과</th></tr></thead>
      <tbody id="activity-body"></tbody>
    </table>
  </div>
  <p id="activity-empty" class="muted" hidden>표시할 활동 기록이 없습니다.</p>
  <div class="table-foot">
    <span id="page-info" class="muted"></span>
    <div class="pager">
      <button id="page-prev" class="btn btn--quiet btn--small" type="button" disabled>이전</button>
      <button id="page-next" class="btn btn--quiet btn--small" type="button" disabled>다음</button>
    </div>
  </div>
</section>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_reauth_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    to_key: &str,
) -> String {
    let safe_to = escape_html(to_key);
    let body = format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">비밀번호 다시 확인</h1>
    <p class="page-head__sub">관리 기능을 쓰려면 비밀번호를 다시 확인합니다.</p>
  </div>
</header>
<section class="panel panel--narrow">
  <form id="reauth-form" class="form" method="post" action="/tbox/api/me/reauth" autocomplete="off" data-to="{safe_to}">
    <label class="field" for="reauth-password">
      <span class="field__label">현재 비밀번호</span>
      <input id="reauth-password" name="password" type="password" maxlength="1024" autocomplete="current-password" required autofocus>
    </label>
    <button id="reauth-submit" class="btn btn--block" type="submit">확인</button>
    <p id="reauth-msg" class="msg" role="alert" aria-live="polite"></p>
  </form>
</section>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_admin_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let body = r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">관리자 페이지</h1>
    <p class="page-head__sub">관리 기능의 단일 입구입니다. 각 기능은 아래 카드로 들어갑니다.</p>
  </div>
  <div class="page-head__actions">
    <button type="button" class="btn btn--quiet" data-help-open><span class="icon" data-icon="help"></span><span>사용 방법</span></button>
    <span id="admin-reauth" class="badge">재인증 확인 중…</span>
  </div>
</header>
<section class="card-grid">
  <a class="card card--link" href="/tbox/users"><span class="card__icon"><span class="icon" data-icon="users"></span></span><span class="card__body"><strong class="card__title">계정 관리</strong><span class="card__desc">계정 생성·역할 변경·비활성화, 임시 비밀번호 재발급, 2단계 인증 초기화</span></span></a>
  <a class="card card--link" href="/tbox/org"><span class="card__icon"><span class="icon" data-icon="org"></span></span><span class="card__body"><strong class="card__title">조직 · 권한</strong><span class="card__desc">팀 만들기·이름 변경·구성원 배정·비활성화. 권한 매트릭스 확인</span></span></a>
  <a class="card card--link card--warn" href="/tbox/admin/permissions"><span class="card__icon"><span class="icon" data-icon="lock"></span></span><span class="card__body"><strong class="card__title">권한 매트릭스 편집</strong><span class="card__desc">역할 × 등급 표를 바꿉니다</span></span></a>
  <a class="card card--link card--warn" href="/tbox/admin/fetch-hosts"><span class="card__icon"><span class="icon" data-icon="link"></span></span><span class="card__body"><strong class="card__title">URL 가져오기 허용 사이트</strong><span class="card__desc">「URL 로 가져오기」가 접속할 수 있는 사이트를 정합니다</span></span></a>
  <a class="card card--link" href="/tbox/alerts-app"><span class="card__icon"><span class="icon" data-icon="bell"></span></span><span class="card__body"><strong class="card__title">휴대폰 경보</strong><span class="card__desc">관리자 휴대폰에 경보 알림 받기 — 앱 설치·기기 등록·시험 알림</span></span></a>
  <a class="card card--link" href="/tbox/admin/servers"><span class="card__icon"><span class="icon" data-icon="shield"></span></span><span class="card__body"><strong class="card__title">서버 · 워치독</strong><span class="card__desc">연결 서버 자원·도커·보안 점검·외부 워치독 장애 복구 콘솔</span></span></a>
  <a class="card card--link" href="/tbox/audit"><span class="card__icon"><span class="icon" data-icon="log"></span></span><span class="card__body"><strong class="card__title">감사 로그</strong><span class="card__desc">누가·언제·어디서·무엇을·어떻게·왜 — 전체 기록 조회</span></span></a>
  <a class="card card--link" href="/tbox/trash"><span class="card__icon"><span class="icon" data-icon="trash"></span></span><span class="card__body"><strong class="card__title">휴지통</strong><span class="card__desc">지운 파일 되살리기</span></span></a>
  <a class="card card--link" href="/tbox/wiki"><span class="card__icon"><span class="icon" data-icon="shield"></span></span><span class="card__body"><strong class="card__title">위키</strong><span class="card__desc">서비스 구조와 운영 해설 (관리자)</span></span></a>
</section>
<section class="card card--pad">
  <div class="org-matrix__head"><div class="panel__head"><h2 class="panel__title">역할로 보기</h2><p class="panel__sub">다른 역할·팀의 눈으로 화면과 권한을 확인합니다. 활동이 없으면 30분 뒤 자동으로 원래 역할로 돌아옵니다.</p></div></div>
  <form id="act-form" class="form form--grid" autocomplete="off">
    <label class="field"><span class="field__label">역할</span><select id="act-role"><option value="Manager">Manager</option><option value="Employee" selected>Employee</option><option value="Guest">Guest</option></select></label>
    <label class="field"><span class="field__label">팀 (비우면 팀 없음)</span><select id="act-team"><option value="">— 팀 없음 —</option></select></label>
    <button id="act-submit" class="btn" type="submit">이 역할로 보기</button>
  </form>
  <p id="act-msg" class="muted"></p>
</section>
<section class="card card--pad">
  <div class="org-matrix__head"><div class="panel__head"><h2 class="panel__title">탈퇴 요청</h2><p class="panel__sub">처리하면 그 계정은 바로 로그인할 수 없습니다. 30일 뒤 이름이 「탈퇴한 사용자 #번호」로 바뀌고 개인 공간 문서 · 사진 기록 · 여행 계획이 삭제됩니다.</p></div></div>
  <div id="admin-deletions-ok" class="ok-note" role="status" hidden></div>
  <div class="table-wrap"><table class="files"><thead><tr><th scope="col">계정</th><th scope="col">요청한 때</th><th scope="col">상태</th><th scope="col">남은 자료</th><th scope="col">삭제 예정</th><th scope="col">작업</th></tr></thead><tbody id="admin-deletions"></tbody></table></div>
  <p id="admin-deletions-empty" class="muted" hidden>탈퇴 요청이 없습니다.</p>
  <p id="admin-deletions-msg" class="msg" role="alert"></p>
</section>
<section class="card card--pad">
  <div class="org-matrix__head"><div class="panel__head"><h2 class="panel__title">공유 링크 전체</h2><p class="panel__sub">지금 살아 있는 공유 링크입니다.</p></div></div>
  <div class="table-wrap"><table class="files"><thead><tr><th scope="col">파일</th><th scope="col">발급자</th><th scope="col">상태</th><th scope="col">받은 횟수</th><th scope="col">만료</th></tr></thead><tbody id="admin-shares"></tbody></table></div>
  <p id="admin-shares-empty" class="muted" hidden>발급된 공유 링크가 없습니다.</p>
</section>
<section class="card card--pad">
  <div class="org-matrix__head"><div class="panel__head"><h2 class="panel__title">최근 경보</h2><p class="panel__sub">최근 경보 50건</p></div></div>
  <ul id="admin-alerts" class="list list--scroll"></ul>
  <p id="admin-alerts-empty" class="muted" hidden>기록된 경보가 없습니다.</p>
</section>"##;
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, body)
}

pub fn render_admin_permissions_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let body = r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">권한 매트릭스 편집</h1>
    <p class="page-head__sub">역할 × 등급 표를 바꿉니다. <a href="/tbox/admin">관리자 페이지로 돌아가기</a></p>
  </div>
</header>
<p class="warn">체크 하나로 Guest 가 사내 문서를 볼 수 있게 됩니다. 저장에는 사유와 인증 앱 코드가 필요하고, 이미 로그인해 있는 사람에게도 바로 적용됩니다.</p>
<section class="card card--pad perm-edit">
  <div class="table-wrap"><table class="files perm-table"><thead><tr><th scope="col">역할</th><th scope="col">공개 (public)</th><th scope="col">사내 (internal)</th><th scope="col">팀 (team)*</th><th scope="col">관리자 (admin-only)</th></tr></thead><tbody id="perm-table"></tbody></table></div>
  <p class="muted">* 팀 등급의 「읽기」는 <strong>같은 팀일 때</strong>라는 뜻입니다 (Admin 은 모든 팀).</p>
  <ul id="perm-rules" class="notice__list muted"></ul>
  <div class="perm-preview"><p class="field__label">변경 미리보기</p><ul id="perm-preview" class="list list--scroll"></ul><p id="perm-preview-empty" class="muted">바꾼 칸이 없습니다. 표에서 체크를 바꾸면 여기에 나옵니다.</p></div>
  <div class="perm-form__actions"><button id="perm-apply-open" class="btn" type="button" aria-haspopup="dialog" aria-controls="perm-dialog" disabled>적용</button> <button id="perm-reset" class="btn btn--quiet" type="button">되돌리기</button></div>
</section>
<dialog id="perm-dialog" class="modal modal--form" aria-labelledby="perm-dialog-title">
  <div class="modal__head"><div class="preview__headtext"><h2 class="modal__title" id="perm-dialog-title">권한 매트릭스 변경 적용</h2><div class="modal__meta"><span>사유와 인증 앱 코드가 필요합니다. 바로 적용됩니다</span></div></div><button id="perm-dialog-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body"><p id="perm-dialog-count" class="muted"></p><form id="perm-form" class="form perm-form" autocomplete="off"><label class="field" for="perm-reason"><span class="field__label">사유 (필수 · 500자)</span><input id="perm-reason" type="text" maxlength="500" required></label><label class="field" for="perm-otp"><span class="field__label">인증 앱의 6자리 코드</span><input id="perm-otp" type="text" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" maxlength="6" required></label></form></div>
  <div class="modal__foot"><p id="perm-msg" class="msg" role="alert" aria-live="polite"></p><button id="perm-dialog-close" class="btn btn--quiet" type="button">닫기</button><button id="perm-submit" class="btn" type="submit" form="perm-form">적용</button></div>
</dialog>"##;
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, body)
}

pub fn render_users_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let member_js = asset_url(assets_dir, "member.js");
    let body = format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">계정 관리</h1>
    <p class="page-head__sub">계정 생성 · 이름·역할·팀·만료 변경 · 로그인 아이디 바꾸기 · 임시 비밀번호 재발급 · 2단계 인증 초기화</p>
  </div>
  <div class="page-head__actions"><button id="user-create-open" class="btn" type="button" aria-haspopup="dialog" aria-controls="user-create-dialog">계정 만들기</button></div>
</header>
<section class="panel moa-invite-panel" id="invite-requests" aria-labelledby="invite-requests-title">
  <div class="panel__head"><h2 class="panel__title" id="invite-requests-title">초대 요청 <span class="badge badge--internal" id="invite-requests-open" hidden></span></h2><p class="panel__sub">로그인 전 화면에서 남긴 요청이에요. 승인하면 요청한 사람이 자기 확인 주소에서 1회용 초대 링크(7일)를 받아요. 처리한 요청은 30일 뒤 지워져요.</p></div>
  <div id="invite-requests-ok" class="ok-note" role="status" hidden></div>
  <div class="table-wrap"><table class="files"><thead><tr><th scope="col">이름</th><th scope="col">소속</th><th scope="col">쓰려는 이유</th><th scope="col">받은 때</th><th scope="col">상태</th><th scope="col">작업</th></tr></thead><tbody id="invite-requests-body"></tbody></table></div>
  <p id="invite-requests-empty" class="muted" hidden>초대 요청이 없습니다.</p>
  <p id="invite-requests-msg" class="msg" role="alert"></p>
</section>
<dialog id="invite-approve-dialog" class="modal modal--form" aria-labelledby="invite-approve-title">
  <form id="invite-approve-form" class="form" autocomplete="off">
    <div class="modal__head"><h2 class="modal__title" id="invite-approve-title">초대 요청 승인</h2><button class="btn btn--icon" type="button" data-dialog-close aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
    <div class="modal__body"><p id="invite-approve-lead" class="muted"></p><label class="field"><span class="field__label">소속 팀 (선택)</span><select id="invite-approve-team"><option value="">팀 없음</option></select></label><p class="help">초대 링크는 요청한 사람이 확인 주소를 열 때 만들어져요(1회용 · 7일 · 고른 팀). 다시 열면 앞 링크를 거두고 새로 만들어요(세 번까지).</p><p id="invite-approve-msg" class="msg" role="alert"></p></div>
    <div class="modal__foot"><button class="btn btn--quiet" type="button" data-dialog-close>닫기</button><button class="btn" type="submit">승인하기</button></div>
  </form>
</dialog>
<dialog id="invite-reject-dialog" class="modal modal--form" aria-labelledby="invite-reject-title">
  <form id="invite-reject-form" class="form" autocomplete="off">
    <div class="modal__head"><h2 class="modal__title" id="invite-reject-title">초대 요청 반려</h2><button class="btn btn--icon" type="button" data-dialog-close aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
    <div class="modal__body"><p id="invite-reject-lead" class="muted"></p><label class="field"><span class="field__label">메모 (선택 · 관리자만 봄 · 300자)</span><textarea id="invite-reject-note" rows="3" maxlength="300"></textarea></label><p class="help">요청한 사람에게는 「이번에는 초대해 드리기 어려워요」 만 보이고 메모는 보이지 않아요. 되돌릴 수 없어요.</p><p id="invite-reject-msg" class="msg" role="alert"></p></div>
    <div class="modal__foot"><button class="btn btn--quiet" type="button" data-dialog-close>닫기</button><button class="btn btn--danger" type="submit">반려하기</button></div>
  </form>
</dialog>
<section class="panel moa-invite-panel" id="member-invites" data-base="/tbox">
  <div class="panel__head"><h2 class="panel__title">초대 링크로 함께 시작하기</h2><p>링크를 받은 사람이 아이디·비밀번호·OTP를 직접 설정합니다. 일반 구성원 권한으로 가입합니다.</p></div>
  <form id="invite-form" class="form form--grid"><label class="field"><span>초대 이름 / 사유</span><input id="invite-label" maxlength="80" placeholder="예: 새로 합류한 구성원" required></label><label class="field"><span>소속 팀</span><select id="invite-team"><option value="">팀 없음</option></select></label><label class="field"><span>가입 가능 인원</span><input id="invite-uses" type="number" min="1" max="100" value="1" required></label><label class="field"><span>유효기간 (일)</span><input id="invite-days" type="number" min="1" max="30" value="7" required></label><button type="submit" class="btn">초대 링크 만들기</button></form>
  <div id="invite-result" hidden><p>이 링크를 초대할 사람에게 보내 주세요. 링크 원문은 이번에만 표시됩니다.</p><label class="field"><span>가입 링크</span><input id="invite-url" readonly></label><button id="invite-copy" class="btn btn--quiet" type="button">링크 복사</button></div><p id="invite-status" role="status" aria-live="polite"></p><div id="invite-list"></div>
  <details><summary>tbox-buddy 설치 파일 연결</summary><p>실제 Windows 설치 파일의 HTTPS 다운로드 주소를 등록하면 가입 안내에 표시됩니다.</p><form id="installer-form" class="form"><label class="field"><span>다운로드 주소</span><input id="installer-url" type="url" placeholder="https://…" maxlength="2000"></label><button class="btn btn--quiet" type="submit">다운로드 주소 저장</button></form></details>
</section>
<section class="panel moa-invite-panel" id="member-ai-settings">
  <div class="panel__head"><p class="moa-kicker">모아 AI 설정</p><h2 class="panel__title">모두에게 한 명씩, 모아 AI</h2><p>공용 API 키 하나로 구성원 각자가 AI와 대화합니다. 대화 기록은 계정별로 분리됩니다.</p></div>
  <form id="ai-settings-form" class="form form--grid" autocomplete="off">
    <label class="field"><span>Google AI Studio API 키</span><input id="ai-settings-key" type="password" autocomplete="new-password" spellcheck="false" maxlength="4096" placeholder="새 키 입력 · 비워 두면 기존 키 유지"><small id="ai-settings-key-state">등록 상태를 확인하고 있어요.</small></label>
    <label class="field"><span>AI 대화 사용</span><select id="ai-settings-enabled"><option value="false">잠시 끄기</option><option value="true">구성원에게 열기</option></select><small>공급자: Google Gemini</small></label>
    <label class="field"><span>한 사람당 하루 요청 수</span><input id="ai-settings-user-limit" type="number" min="1" max="500" value="40" required></label>
    <label class="field"><span>사이트 전체 하루 요청 수</span><input id="ai-settings-site-limit" type="number" min="1" max="5000" value="300" required></label>
    <fieldset class="moa-image-settings">
      <legend>대화에 곁들이는 이미지 <span class="moa-ai-badge">유료 API</span></legend>
      <p class="moa-muted">Gemini 3.1 Flash Lite Image로 이미지를 만들고 확인한 뒤 보낼 수 있습니다. 무료 API 대상이 아니며, Google 프로젝트의 결제 설정이 필요합니다. 이미지 요청은 위의 전체 요청 한도에도 포함됩니다.</p>
      <div class="form form--grid">
        <label class="field"><span>이미지 생성 사용</span><select id="ai-settings-image-enabled"><option value="false">끄기 (기본)</option><option value="true">유료 이미지 생성 켜기</option></select></label>
        <label class="field"><span>한 사람당 하루 이미지 요청</span><input id="ai-settings-image-user-limit" type="number" min="1" max="20" value="3" required></label>
        <label class="field"><span>사이트 전체 하루 이미지 요청</span><input id="ai-settings-image-site-limit" type="number" min="1" max="200" value="20" required></label>
      </div>
    </fieldset>
    <button class="btn" type="submit">AI 연결 설정 저장</button>
  </form>
  <p id="ai-settings-status" role="status" aria-live="polite"></p>
  <p id="ai-settings-usage" class="moa-muted"></p>
  <p class="moa-muted">사용 횟수는 한국 시간 자정에 초기화됩니다. 실패하거나 응답을 못 받은 요청도 포함하며, 실제 요금은 Google의 토큰 사용량에 따라 달라집니다. API 키는 저장 후 다시 표시하지 않습니다.</p>
  <p class="moa-muted">Google 프로젝트의 한도·비용은 모든 사용자가 공유합니다. 무료 API에는 개인정보·기밀을 보내지 마세요. <a href="https://aistudio.google.com/api-keys" target="_blank" rel="noopener noreferrer">AI Studio에서 키 관리 ↗</a> · <a href="/tbox/reauth?to=users">관리자 인증 갱신</a></p>
</section>
<p class="help">계정은 1인 1개입니다. 역할 변경·비활성화·재활성화에는 사유가 필요하고, 역할·팀을 바꾸면 그 사람은 다시 로그인해야 합니다.</p>
<section class="panel"><div class="panel__head"><h2 class="panel__title">계정 목록</h2></div>
  <div class="table-wrap"><table class="files"><thead><tr><th scope="col">id</th><th scope="col">이름 (아이디)</th><th scope="col">역할</th><th scope="col">팀</th><th scope="col">활성</th><th scope="col">만료</th><th scope="col">2단계</th><th scope="col">만든 시각</th><th scope="col">작업</th></tr></thead><tbody id="users-body"></tbody></table></div>
  <p id="users-empty" class="muted" hidden>표시할 계정이 없습니다.</p>
  <div class="table-foot"><span id="page-info" class="muted"></span><div class="pager"><button id="page-prev" class="btn btn--quiet btn--small" type="button">이전</button><button id="page-next" class="btn btn--quiet btn--small" type="button">다음</button></div></div>
</section>
<dialog id="user-create-dialog" class="modal modal--form" aria-labelledby="user-create-title">
  <div class="modal__head"><div class="preview__headtext"><h2 class="modal__title" id="user-create-title">계정 만들기</h2><div class="modal__meta"><span>손님은 만료일이 필수</span></div></div><button id="user-create-dialog-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body"><form id="user-create-form" class="form form--grid" autocomplete="off"><label class="field" for="u-username"><span class="field__label">아이디</span><input id="u-username" type="text" maxlength="64" inputmode="latin" autocapitalize="none" autocorrect="off" spellcheck="false" required></label><label class="field" for="u-name"><span class="field__label">이름 (선택)</span><input id="u-name" type="text" maxlength="40" autocomplete="off" spellcheck="false"></label><label class="field" for="u-role"><span class="field__label">역할</span><select id="u-role"><option value="Employee">Employee</option><option value="Manager">Manager</option><option value="Guest">Guest</option><option value="Admin">Admin</option></select></label><label class="field" for="u-team"><span class="field__label">팀</span><select id="u-team"></select></label><label class="field" for="u-expires"><span class="field__label">만료일</span><input id="u-expires" type="date"></label><label class="field" for="u-reason"><span class="field__label">사유</span><input id="u-reason" type="text" maxlength="500" required></label></form></div>
  <div class="modal__foot"><p id="user-create-msg" class="msg" role="alert" aria-live="polite"></p><button id="user-create-dialog-close" class="btn btn--quiet" type="button">닫기</button><button id="u-submit" class="btn" type="submit" form="user-create-form">만들기</button></div>
</dialog>
<dialog id="user-manage-dialog" class="modal modal--form" aria-labelledby="um-title">
  <div class="modal__head"><div class="preview__headtext"><h2 class="modal__title" id="um-title">계정 관리</h2><div class="modal__meta"><span id="um-sub"></span></div></div><button id="um-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body"><div id="user-manage-facts" class="info-grid"></div><p id="um-self" class="help" hidden>내 계정은 여기서 바꿀 수 없습니다.</p><div class="card-stack"><button class="card card--link" type="button" data-user-action="edit"><span class="card__body"><strong class="card__title">이름·역할·팀·만료 바꾸기</strong></span></button><button class="card card--link" type="button" data-user-action="username"><span class="card__body"><strong class="card__title">로그인 아이디 바꾸기</strong></span></button><button class="card card--link" type="button" data-user-action="password"><span class="card__body"><strong class="card__title">임시 비밀번호 재발급</strong></span></button><button class="card card--link" type="button" data-user-action="mfa"><span class="card__body"><strong class="card__title">2단계 인증 초기화</strong></span></button><button class="card card--link card--warn" type="button" data-user-action="active"><span class="card__body"><strong class="card__title" id="um-active-title">비활성화</strong><span class="card__desc" id="um-active-desc"></span></span></button></div></div>
  <div class="modal__foot"><button id="um-close" class="btn btn--quiet" type="button">닫기</button></div>
</dialog>
<dialog id="user-edit" class="modal modal--form" aria-labelledby="ue-title"><form id="user-edit-form" class="form" autocomplete="off"><div class="modal__head"><h2 class="modal__title" id="ue-title">계정 변경</h2><button id="ue-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div><div class="modal__body"><label class="field" for="ue-name"><span class="field__label">이름</span><input id="ue-name" type="text" maxlength="40"></label><label class="field" for="ue-role"><span class="field__label">역할</span><select id="ue-role"><option value="Admin">Admin</option><option value="Manager">Manager</option><option value="Employee">Employee</option><option value="Guest">Guest</option></select></label><label class="field" for="ue-team"><span class="field__label">팀</span><select id="ue-team"><option value="">— 팀 없음 —</option></select></label><label class="field" for="ue-expires"><span class="field__label">만료일</span><input id="ue-expires" type="date"></label><label class="field" for="ue-reason"><span class="field__label">사유</span><textarea id="ue-reason" rows="3" maxlength="500"></textarea></label><p id="ue-msg" class="msg" role="alert"></p></div><div class="modal__foot"><button id="ue-cancel" class="btn btn--quiet" type="button">닫기</button><button id="ue-submit" class="btn" type="submit">저장</button></div></form></dialog>
<dialog id="user-rename" class="modal modal--form" aria-labelledby="ur-title"><form id="user-rename-form" class="form" autocomplete="off"><div class="modal__head"><h2 class="modal__title" id="ur-title">로그인 아이디 바꾸기</h2><button id="ur-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div><div class="modal__body"><label class="field" for="ur-username"><span class="field__label">새 아이디</span><input id="ur-username" type="text" maxlength="64"></label><label class="field" for="ur-reason"><span class="field__label">사유</span><textarea id="ur-reason" rows="3" maxlength="500"></textarea></label><p id="ur-msg" class="msg" role="alert"></p></div><div class="modal__foot"><button id="ur-cancel" class="btn btn--quiet" type="button">닫기</button><button id="ur-submit" class="btn" type="submit">아이디 바꾸기</button></div></form></dialog>
<dialog id="reason-dialog" class="modal modal--form" aria-labelledby="rd-title"><form id="reason-form" class="form" autocomplete="off"><div class="modal__head"><h2 class="modal__title" id="rd-title">사유</h2><button id="rd-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div><div class="modal__body"><p id="rd-lead" class="muted"></p><label class="field" for="rd-reason"><span class="field__label">사유</span><textarea id="rd-reason" rows="3" maxlength="500"></textarea></label><p id="rd-msg" class="msg" role="alert"></p></div><div class="modal__foot"><button id="rd-cancel" class="btn btn--quiet" type="button">닫기</button><button id="rd-submit" class="btn" type="submit">진행하기</button></div></form></dialog>
<dialog id="temp-pw-dialog" class="modal modal--form" aria-labelledby="tp-title"><div class="modal__head"><h2 class="modal__title" id="tp-title">임시 비밀번호 발급됨</h2><button id="tp-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div><div class="modal__body"><p id="tp-desc" class="muted">이 임시 비밀번호는 한 번만 표시됩니다.</p><code id="tp-value"></code> <button id="tp-copy" class="btn btn--quiet btn--small" type="button">복사</button></div><div class="modal__foot"><button id="tp-close" class="btn" type="button">확인</button></div></dialog>
<script defer src="{member_js}"></script>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_org_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let body = r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">조직·권한</h1>
    <p class="page-head__sub">팀을 만들고 구성원을 배정합니다. 권한 매트릭스는 확인만 할 수 있습니다.</p>
  </div>
</header>
<div class="org-layout">
  <section class="panel org-teams">
    <div class="org-teams__head"><h2 class="panel__title">팀</h2><button id="org-team-new" class="btn" type="button">팀 만들기</button></div>
    <div id="org-teams" class="card-stack"></div>
    <p id="org-teams-empty" class="muted" hidden>표시할 팀이 없습니다.</p>
  </section>
  <section class="org-side">
    <div class="card card--pad org-detail">
      <p id="org-detail-none" class="muted">왼쪽에서 팀을 고르면 상세와 구성원이 나옵니다.</p>
      <div id="org-detail" hidden>
        <div class="org-detail__head">
          <div class="org-detail__text"><strong id="org-detail-name" class="org-detail__name"></strong><span id="org-detail-badge" class="badge"></span><span id="org-detail-meta" class="muted"></span></div>
          <div class="org-detail__actions"><button id="org-rename" class="btn btn--quiet btn--small" type="button">이름 변경</button><button id="org-assign" class="btn btn--quiet btn--small" type="button">구성원 배정</button><button id="org-toggle" class="btn btn--danger btn--small" type="button">비활성화</button></div>
        </div>
        <div class="table-wrap"><table class="files"><thead><tr><th scope="col">아이디</th><th scope="col">역할</th><th scope="col">상태</th><th scope="col">배정</th></tr></thead><tbody id="org-members"></tbody></table></div>
        <p id="org-members-empty" class="muted" hidden>이 팀에 배정된 계정이 없습니다.</p>
      </div>
    </div>
    <div class="card card--pad org-matrix">
      <div class="org-matrix__head"><div class="panel__head"><h2 class="panel__title">권한 매트릭스</h2><p class="panel__sub">역할 × 등급</p></div><span class="badge badge--off">읽기 전용</span></div>
      <div class="matrix-grid">
        <div class="matrix-block"><p class="field__label">읽기</p><div class="table-wrap"><table class="files matrix"><thead><tr><th scope="col">역할</th><th scope="col">공개</th><th scope="col">사내</th><th scope="col">팀*</th><th scope="col">관리자</th></tr></thead><tbody id="org-matrix-read"></tbody></table></div></div>
        <div class="matrix-block"><p class="field__label">올리기</p><div class="table-wrap"><table class="files matrix"><thead><tr><th scope="col">역할</th><th scope="col">공개</th><th scope="col">사내</th><th scope="col">팀*</th><th scope="col">관리자</th></tr></thead><tbody id="org-matrix-upload"></tbody></table></div></div>
      </div>
      <ul id="org-matrix-rules" class="notice__list muted"></ul>
      <p class="muted">* 바꾸려면 <a href="/tbox/admin/permissions">권한 매트릭스 편집</a>.</p>
    </div>
  </section>
</div>
<dialog id="team-create-dialog" class="modal modal--form" aria-labelledby="tc-title"><form id="team-create-form" class="form" autocomplete="off"><div class="modal__head"><h2 class="modal__title" id="tc-title">팀 만들기</h2><button id="tc-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div><div class="modal__body"><label class="field" for="tc-name"><span class="field__label">팀 이름</span><input id="tc-name" type="text" maxlength="50" required></label><label class="field" for="tc-reason"><span class="field__label">사유</span><input id="tc-reason" type="text" maxlength="500" required></label><p id="tc-msg" class="msg" role="alert"></p></div><div class="modal__foot"><button id="tc-cancel" class="btn btn--quiet" type="button">닫기</button><button id="tc-submit" class="btn" type="submit">만들기</button></div></form></dialog>
<dialog id="team-rename-dialog" class="modal modal--form" aria-labelledby="tr-title"><form id="team-rename-form" class="form" autocomplete="off"><div class="modal__head"><h2 class="modal__title" id="tr-title">팀 이름 변경</h2><button id="tr-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div><div class="modal__body"><p id="tr-target" class="muted"></p><label class="field" for="tr-name"><span class="field__label">새 이름</span><input id="tr-name" type="text" maxlength="50" required></label><label class="field" for="tr-reason"><span class="field__label">사유</span><input id="tr-reason" type="text" maxlength="500" required></label><p id="tr-msg" class="msg" role="alert"></p></div><div class="modal__foot"><button id="tr-cancel" class="btn btn--quiet" type="button">닫기</button><button id="tr-submit" class="btn" type="submit">바꾸기</button></div></form></dialog>
<dialog id="team-assign-dialog" class="modal modal--form" aria-labelledby="ta-title"><form id="team-assign-form" class="form" autocomplete="off"><div class="modal__head"><h2 class="modal__title" id="ta-title">구성원 배정</h2><button id="ta-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div><div class="modal__body"><label class="field" for="ta-user"><span class="field__label">계정</span><select id="ta-user" required></select></label><label class="field" for="ta-team"><span class="field__label">배정할 팀</span><select id="ta-team" required></select></label><label class="field" for="ta-reason"><span class="field__label">사유</span><input id="ta-reason" type="text" maxlength="500" required></label><p id="ta-msg" class="msg" role="alert"></p></div><div class="modal__foot"><button id="ta-cancel" class="btn btn--quiet" type="button">닫기</button><button id="ta-submit" class="btn" type="submit">배정</button></div></form></dialog>
<dialog id="team-active-dialog" class="modal modal--form" aria-labelledby="td-title"><form id="team-active-form" class="form" autocomplete="off"><div class="modal__head"><h2 class="modal__title" id="td-title">팀 비활성화</h2><button id="td-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button></div><div class="modal__body"><p id="td-note" class="muted"></p><label class="field" for="td-reason"><span class="field__label">사유</span><input id="td-reason" type="text" maxlength="500" required></label><p id="td-msg" class="msg" role="alert"></p></div><div class="modal__foot"><button id="td-cancel" class="btn btn--quiet" type="button">닫기</button><button id="td-submit" class="btn" type="submit">비활성화</button></div></form></dialog>"##;
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, body)
}

pub fn render_audit_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let body = r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">감사 로그</h1>
    <p class="page-head__sub">누가 · 언제 · 어디서 · 무엇을 · 어떻게 · 왜 — 여섯 가지로 찾습니다.</p>
  </div>
</header>
<p class="help">ip·기기 정보는 개인정보이며 보안 사고 조사·감사 목적으로만 봅니다.</p>
<section class="panel"><div class="panel__head"><h2 class="panel__title">필터</h2></div>
  <form id="audit-filter" class="form form--grid" autocomplete="off">
    <label class="field" for="f-actor"><span class="field__label">누가</span><input id="f-actor" type="text" maxlength="64"></label>
    <label class="field" for="f-from"><span class="field__label">언제(시작)</span><input id="f-from" type="datetime-local"></label>
    <label class="field" for="f-to"><span class="field__label">언제(끝)</span><input id="f-to" type="datetime-local"></label>
    <label class="field" for="f-ip"><span class="field__label">IP</span><input id="f-ip" type="text" maxlength="45"></label>
    <label class="field" for="f-target"><span class="field__label">대상</span><input id="f-target" type="text" maxlength="200"></label>
    <label class="field" for="f-level"><span class="field__label">등급</span><select id="f-level"><option value="">(전체)</option><option value="public">공개</option><option value="internal">사내</option><option value="team">팀</option><option value="admin-only">관리자</option><option value="private">개인</option></select></label>
    <label class="field" for="f-action"><span class="field__label">행동</span><input id="f-action" type="text" maxlength="64"></label>
    <label class="field" for="f-result"><span class="field__label">결과</span><select id="f-result"><option value="">(전체)</option><option value="allow">허용</option><option value="deny">거부</option><option value="error">오류</option></select></label>
    <label class="field" for="f-reason"><span class="field__label">거부 사유</span><input id="f-reason" type="text" maxlength="40"></label>
    <label class="field" for="f-granted"><span class="field__label">허용 근거</span><input id="f-granted" type="text" maxlength="40"></label>
    <button id="audit-submit" class="btn" type="submit">조회</button>
    <button id="audit-reset" class="btn btn--quiet" type="button">필터 지우기</button>
  </form>
</section>
<section class="panel"><div class="panel__head"><h2 class="panel__title">기록</h2></div>
  <div class="table-wrap"><table class="files"><thead><tr><th scope="col">시각</th><th scope="col">누가</th><th scope="col">역할</th><th scope="col">행동</th><th scope="col">대상</th><th scope="col">등급</th><th scope="col">결과</th><th scope="col">사유 / 근거</th><th scope="col">IP</th><th scope="col">요약</th><th scope="col">상세</th></tr></thead><tbody id="audit-body"></tbody></table></div>
  <p id="audit-empty" class="muted" hidden>조건에 맞는 기록이 없습니다.</p>
  <div class="table-foot"><span id="page-info" class="muted"></span><div class="pager"><button id="page-prev" class="btn btn--quiet btn--small" type="button">이전</button><button id="page-next" class="btn btn--quiet btn--small" type="button">다음</button></div></div>
</section>"##;
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, body)
}

pub fn render_consent_page(
    assets_dir: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    required: bool,
    ai_overseas: bool,
    consents: &HashMap<String, Option<(String, String)>>,
    consent_to: Option<&str>,
) -> String {
    let favicon = asset_url(assets_dir, "moa-favicon.svg");
    let app_css = asset_url(assets_dir, "app.css");
    let design_css = asset_url(assets_dir, "design.css");
    let moa_css = asset_url(assets_dir, "moa.css");
    let design_js = asset_url(assets_dir, "design.js");
    let member_js = asset_url(assets_dir, "member.js");
    let app_js = asset_url(assets_dir, "app.js");
    let wm = render_moa_wordmark();

    let html_attrs = prefs.html_attrs();
    let contrast_attr = if user.high_contrast && !prefs.high_contrast {
        r#" data-contrast="high""#
    } else {
        ""
    };
    let to_attr = consent_to
        .map(|s| format!(r#" data-consent-to="{}""#, escape_html(s)))
        .unwrap_or_default();

    let lead = if required {
        "모아를 계속 쓰려면 한 번만 확인해 주세요."
    } else {
        "동의한 내용과 AI 국외 전송 동의를 여기서 확인하고 바꿀 수 있어요."
    };

    let main_section = if required {
        r##"<section class="moa-setup-card" id="consent-required" aria-labelledby="consent-required-title">
<h2 id="consent-required-title">이용약관 동의 · 개인정보 처리방침 확인</h2>
<p>모아는 계정(이름·아이디·소속 팀)과 이용하며 만든 글·파일·메시지, 접속 기록을 회원 관리·서비스 제공·보안에 씁니다. 계정 정보는 회원인 동안, 메시지와 AI 대화는 1년, 감사 기록은 3년 보관합니다. 자세한 항목·기간·권리는 개인정보 처리방침에 있어요.</p>
<form id="consent-form" class="form">
<label class="field moa-consent-all"><span class="field__label"><input id="consent-all" type="checkbox"> <strong>모두 동의합니다</strong> (이용약관 · 개인정보 처리방침)</span></label>
<label class="field"><span class="field__label"><input id="consent-terms" type="checkbox" required> 이용약관에 동의합니다 (필수)</span></label>
<label class="field"><span class="field__label"><input id="consent-privacy" type="checkbox" required> 개인정보 처리방침을 확인했습니다 (필수)</span></label>
<p class="legal-links"><a href="/tbox/terms" target="_blank" rel="noopener">이용약관 전문 보기</a> · <a href="/tbox/privacy" target="_blank" rel="noopener"><strong>개인정보 처리방침</strong> 전문 보기</a></p>
<button class="btn moa-primary" type="submit">동의하고 계속하기</button>
</form>
<p class="help">동의하지 않으면 모아를 쓸 수 없어요. <button id="consent-logout" class="btn btn--quiet btn--small" type="button">로그아웃</button> <button id="consent-delete-request" class="btn btn--quiet btn--small" type="button">탈퇴 요청</button></p>
<p class="help" id="consent-delete-state" hidden></p>
</section>"##.to_string()
    } else {
        let terms_info = consents
            .get("terms")
            .and_then(|o| o.as_ref())
            .map(|(v, at)| format!("동의함 · 판 {} · {}", escape_html(v), escape_html(at)))
            .unwrap_or_else(|| "—".to_string());
        let priv_info = consents
            .get("privacy")
            .and_then(|o| o.as_ref())
            .map(|(v, at)| format!("확인함 · 판 {} · {}", escape_html(v), escape_html(at)))
            .unwrap_or_else(|| "—".to_string());
        format!(
            r##"<section class="moa-setup-card" id="consent-done" aria-labelledby="consent-done-title">
<h2 id="consent-done-title">동의한 내용</h2>
<div class="info-grid">
<div class="info-item"><span class="field__label">이용약관</span><span class="info-item__value">{terms_info}</span></div>
<div class="info-item"><span class="field__label">처리방침</span><span class="info-item__value">{priv_info}</span></div>
</div>
<p class="legal-links"><a href="/tbox/terms">이용약관 보기</a> · <a href="/tbox/privacy"><strong>개인정보 처리방침</strong> 보기</a></p>
</section>"##
        )
    };

    let ai_hidden = if required { " hidden" } else { "" };
    let ai_state_text = if ai_overseas { "동의함" } else { "동의하지 않음" };
    let agree_hidden = if ai_overseas { " hidden" } else { "" };
    let withdraw_hidden = if ai_overseas { "" } else { " hidden" };
    let nav_extra = if required {
        ""
    } else {
        r##"<a href="/community/">업무</a><a href="/tbox/messages">메신저</a><a href="/tbox/settings">내 계정</a>"##
    };
    let modal_scripts = if required {
        format!(
            r##"<template id="tpl-icon-x"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></template>
<script defer src="{app_js}"></script>"##
        )
    } else {
        String::new()
    };

    format!(
        r##"<!doctype html>
<html lang="ko"{html_attrs}{contrast_attr}>
<head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light dark">
<title>약관·동의 · 모아</title>
<link rel="icon" type="image/svg+xml" href="{favicon}">
<link rel="stylesheet" href="{app_css}">
<link rel="stylesheet" href="{design_css}">
<link rel="stylesheet" href="{moa_css}">
<script defer src="{design_js}"></script>
<script defer src="{member_js}"></script>
</head>
<body class="moa-site" data-service="assistant" data-member-page="consent" data-base="/tbox"{to_attr}>
<a class="skip" href="#member-main">본문으로 건너뛰기</a>
<header class="moa-nav"><a class="moa-logo" href="/">{wm}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a><nav aria-label="주 메뉴"><a href="/">모아 홈</a>{nav_extra}</nav><p class="legal-links"><a href="/tbox/privacy"><strong>개인정보 처리방침</strong></a> · <a href="/tbox/terms">이용약관</a></p></header>
<main id="member-main" class="moa-member-main">
<div class="moa-setup-heading"><p class="moa-kicker">약관 · 개인정보</p><h1>약관과 개인정보 처리방침</h1><p>{lead}</p></div>
<p id="member-status" role="status" aria-live="polite"></p>
{main_section}
<section class="moa-setup-card" id="consent-ai" aria-labelledby="consent-ai-title"{ai_hidden}>
<h2 id="consent-ai-title">AI 기능 — 국외 전송 동의</h2>
<p>AI 도움 기능(모아 AI · 메시지 AI 도구 · 사진 이야기 · 업무 문서 AI)을 쓰면 요청한 내용이 아래처럼 국외로 전송돼요. 처음 실행할 때 한 번 묻고, 여기서 언제든 바꿀 수 있어요.</p>
<div class="info-grid">
<div class="info-item"><span class="field__label">받는 곳</span><span class="info-item__value">Google LLC (Gemini API)</span></div>
<div class="info-item"><span class="field__label">나라</span><span class="info-item__value">미국 등 Google 이 데이터를 처리하는 나라</span></div>
<div class="info-item"><span class="field__label">보내는 것</span><span class="info-item__value">질문·앞 대화(최대 10턴)·다듬을 글(상대 메시지 포함 가능)·사진(위치 정보 제거)·장소·날짜</span></div>
<div class="info-item"><span class="field__label">언제·어떻게</span><span class="info-item__value">AI 기능을 실행할 때 암호화된 통신으로</span></div>
<div class="info-item"><span class="field__label">보유·이용</span><span class="info-item__value">무료 등급이라 Google 이 받은 내용을 자사 상품과 AI 모델 개선에 쓸 수 있고, 계정 정보와 분리한 상태로 Google 의 검토자가 읽을 수 있습니다. 보관 기간은 Google 의 정책에 따릅니다</span></div>
<div class="info-item"><span class="field__label">거부하면</span><span class="info-item__value">AI 기능만 쓸 수 없고, 서비스의 다른 기능은 그대로 쓸 수 있습니다</span></div>
</div>
<p class="help">지금 상태: <strong id="consent-ai-state">{ai_state_text}</strong> · <a href="/tbox/privacy#ai-overseas">처리방침 제7조 보기</a></p>
<div class="moa-setup-actions"><button id="consent-ai-agree" class="btn" type="button"{agree_hidden}>국외 전송에 동의하기</button><button id="consent-ai-withdraw" class="btn btn--danger" type="button"{withdraw_hidden}>동의 철회하기</button><a href="/">모아 둘러보기 →</a></div>
</section>
</main>
<footer class="moa-footer moa-footer--quiet" aria-label="사이트 바닥 정보">
  <span class="moa-footer__meta">모아 사내 워크스페이스</span>
  <a href="/tbox/privacy"><strong>개인정보 처리방침</strong></a> · <a href="/tbox/terms">이용약관</a> · <a href="/tbox/api/health">서비스 상태</a>
</footer>
{modal_scripts}
</body></html>"##
    )
}

pub fn render_push_app_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    push_ready: bool,
) -> String {
    let not_ready = if push_ready {
        ""
    } else {
        r##"<div class="notice notice--recommend" id="push-notready"><p>휴대폰 경보가 아직 준비되지 않았습니다 — 서버 쪽 반영(관리자 작업)이 끝나면 이 화면에서 켤 수 있습니다. 경보는 지금도 관리자 페이지·감사 로그에 그대로 남습니다.</p></div>"##
    };
    let ready_attr = if push_ready { "1" } else { "0" };
    let body = format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">휴대폰 경보</h1>
    <p class="page-head__sub">관리자 휴대폰에 「모아 경보」 앱을 설치해 두면 사람·시스템 경보는 곧바로, Claude 경보는 하루 한 번(18시) 요약으로 알림이 옵니다.</p>
  </div>
  <div class="page-head__actions">
    <button type="button" class="btn btn--quiet" id="push-test" disabled><span class="icon" data-icon="bell"></span><span>시험 알림</span></button>
    <button type="button" class="btn" id="push-enable" disabled>알림 받기 켜기</button>
  </div>
</header>
<p id="msg" class="msg" role="alert" aria-live="polite"></p>
{not_ready}
<div class="notice notice--recommend" id="push-ios-note" hidden><p>아이폰은 Safari 의 공유 단추 → 「홈 화면에 추가」 로 먼저 설치한 뒤, 홈 화면의 「모아 경보」 아이콘으로 열어서 「알림 받기 켜기」를 누르세요 (iOS 16.4 이상).</p></div>
<section class="grid-2" id="push-app" data-push-ready="{ready_attr}">
  <section class="panel"><div class="panel__head"><h2 class="panel__title">이 기기</h2><p class="panel__sub">지금 이 화면을 연 브라우저의 상태입니다.</p></div>
    <div class="info-grid">
      <div class="info-item"><span class="field__label">설치</span><span class="info-item__value" id="push-installed">확인 중…</span></div>
      <div class="info-item"><span class="field__label">알림 허락</span><span class="info-item__value" id="push-permission">확인 중…</span></div>
      <div class="info-item"><span class="field__label">받기</span><span class="info-item__value" id="push-state">확인 중…</span></div>
    </div>
    <div class="form-actions"><button type="button" class="btn btn--quiet btn--small" id="push-disable" hidden>이 기기 끄기</button></div>
  </section>
  <section class="panel"><div class="panel__head"><h2 class="panel__title">받는 기기</h2><p class="panel__sub">내 계정에 등록된 기기입니다 (한 사람 3대까지). 잃어버린 기기는 여기서 해지합니다.</p></div>
    <ul class="list" id="push-devices" hidden></ul>
    <p class="muted" id="push-devices-empty">등록된 기기가 없습니다. 휴대폰에서 「알림 받기 켜기」를 누르세요.</p>
  </section>
  <section class="panel span-all"><div class="panel__head"><h2 class="panel__title">설치 순서</h2><p class="panel__sub">알림에는 규칙 번호·짧은 이름·출처·시각만 보입니다. 누르면 관리자 페이지가 열리고, 자세한 내용은 로그인해서 봅니다.</p></div>
    <ol class="steps">
      <li>안드로이드 Chrome: 이 화면에서 「알림 받기 켜기」 → 알림 허락. 메뉴의 「홈 화면에 추가」로 설치하면 앱처럼 열립니다.</li>
      <li>아이폰 Safari (iOS 16.4 이상): 공유 단추 → 「홈 화면에 추가」 → 홈 화면의 「모아 경보」로 열기 → 「알림 받기 켜기」 → 알림 허락.</li>
      <li>「시험 알림」을 누르면 1분 안에 등록한 기기 전부에 시험 알림이 옵니다 (10분에 한 번).</li>
      <li>휴대폰을 잃어버렸으면 다른 기기에서 이 화면의 「받는 기기」 목록에서 그 기기를 해지하세요.</li>
    </ol>
    <p class="help">받는 사람은 관리자뿐입니다. 관리자 역할이 바뀌거나 계정이 비활성화되면 그 계정의 기기는 자동으로 해지됩니다.</p>
  </section>
</section>
<dialog id="push-confirm" class="modal modal--form" aria-labelledby="push-confirm-title">
  <div class="modal__head"><h2 id="push-confirm-title" class="modal__title">기기 해지</h2><button class="btn btn--icon btn--plain" type="button" data-push-confirm-close aria-label="닫기"><span class="icon" data-icon="x"></span></button></div>
  <div class="modal__body"><p id="push-confirm-text">이 기기로는 더 이상 경보 알림이 오지 않습니다. 다시 받으려면 그 기기에서 「알림 받기 켜기」를 누르세요.</p></div>
  <div class="modal__foot"><button class="btn btn--quiet" type="button" data-push-confirm-close>닫기</button><button class="btn btn--danger" type="button" id="push-confirm-ok">해지하기</button></div>
</dialog>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_wiki_books_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let mut cards = String::new();
    for (key, name, desc, _, _, icon) in BOOKS {
        let _ = write!(
            cards,
            r##"<a class="card card--link" href="/tbox/wiki/{key}"><span class="card__icon"><span class="badge">{icon}</span></span><span class="card__body"><strong class="card__title">{name}</strong><span class="card__desc">{desc}</span></span></a>"##
        );
    }
    let body = format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">위키</h1>
    <p class="page-head__sub">PRD · ARCHITECTURE · SECURITY · STAGES 문서를 초보자 말로 다시 쓴 해설입니다.</p>
  </div>
</header>
<section class="card-grid">{cards}</section>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_wiki_index_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    book: &BookMeta,
    index: &WikiIndex,
) -> String {
    let book_key = escape_html(book.key);
    let book_name = escape_html(book.name);
    let guide_sub = escape_html(book.guide_sub);
    let stage_sub = escape_html(book.stage_sub);

    let mut guide_html = String::new();
    for item in &index.guide {
        let slug = escape_html(&item.slug);
        let title = escape_html(&item.title);
        let summary = escape_html(&item.summary);
        let _ = write!(
            guide_html,
            r##"<a class="wiki-guide" href="/tbox/wiki/{book_key}/{slug}"><strong class="wiki-guide__title">{title}</strong><span class="wiki-guide__sub">{summary}</span></a>"##
        );
    }

    let mut stage_html = String::new();
    for item in &index.stage {
        let slug = escape_html(&item.slug);
        let title = escape_html(&item.title);
        let summary = escape_html(&item.summary);
        let upd = item
            .updated
            .as_deref()
            .map(escape_html)
            .unwrap_or_default();
        let _ = write!(
            stage_html,
            r##"<a class="wiki-guide" href="/tbox/wiki/{book_key}/{slug}"><strong class="wiki-guide__title">{title}</strong><span class="wiki-guide__sub">{summary}</span><span class="wiki-guide__date">{upd}</span></a>"##
        );
    }

    let body = format!(
        r##"<nav class="wiki-crumb" aria-label="위키 위치"><a href="/tbox/wiki">위키</a> / <span>{book_name}</span></nav>
<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">{book_name} 위키</h1>
    <p class="page-head__sub">{desc}</p>
  </div>
</header>
<section class="panel wiki-group"><div class="panel__head"><h2 class="panel__title">안내</h2><p class="panel__sub">{guide_sub}</p></div><div class="wiki-guides">{guide_html}</div></section>
<section class="panel wiki-group"><div class="panel__head"><h2 class="panel__title">단계 기록</h2><p class="panel__sub">{stage_sub}</p></div><div class="wiki-guides">{stage_html}</div></section>"##,
        desc = escape_html(book.desc)
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_wiki_article_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    book: &BookMeta,
    article: &WikiArticle,
    rendered_sections: &[String],
) -> String {
    let book_key = escape_html(book.key);
    let book_name = escape_html(book.name);
    let title = escape_html(&article.title);
    let summary = escape_html(&article.summary);
    let updated = escape_html(&article.updated);

    let mut toc = String::new();
    let mut sections_html = String::new();
    for (sec, body_html) in article.sections.iter().zip(rendered_sections.iter()) {
        let id = escape_html(&sec.id);
        let heading = escape_html(&sec.heading);
        let _ = write!(toc, r##"<li><a href="#{id}">{heading}</a></li>"##);
        let _ = write!(
            sections_html,
            r##"<section id="{id}" class="wiki-section"><h2>{heading}</h2>{body_html}</section>"##
        );
    }

    let body = format!(
        r##"<nav class="wiki-crumb" aria-label="위키 위치"><a href="/tbox/wiki">위키</a> / <a href="/tbox/wiki/{book_key}">{book_name}</a> / <span>{title}</span></nav>
<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">{title}</h1>
    <p class="page-head__sub">{summary} · 갱신 {updated}</p>
  </div>
</header>
<div class="wiki-article">
  <nav class="panel wiki-toc" aria-label="목차"><strong>목차</strong><ul>{toc}</ul></nav>
  <div class="wiki-body">{sections_html}</div>
</div>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_session_open_error_page(
    assets_dir: &Path,
    prefs: &DesignPrefs,
    message: &str,
) -> String {
    let favicon = asset_url(assets_dir, "moa-favicon.svg");
    let app_css = asset_url(assets_dir, "app.css");
    let design_css = asset_url(assets_dir, "design.css");
    let moa_css = asset_url(assets_dir, "moa.css");
    let wm = render_moa_wordmark();
    let msg_esc = escape_html(message);
    let html_attrs = prefs.html_attrs();

    let _ = render_moa_icon("apps");
    format!(
        r##"<!doctype html>
<html lang="ko"{html_attrs}>
<head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>세션 열기 · 모아</title>
<link rel="icon" type="image/svg+xml" href="{favicon}">
<link rel="stylesheet" href="{app_css}">
<link rel="stylesheet" href="{design_css}">
<link rel="stylesheet" href="{moa_css}">
</head>
<body class="moa-site">
<header class="moa-nav"><a class="moa-logo" href="/">{wm}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a></header>
<main class="moa-container">
  <section class="panel panel--narrow">
    <h1 class="page-head__title">세션을 열 수 없습니다</h1>
    <p class="msg">{msg_esc}</p>
    <p><a class="btn" href="/tbox/login">로그인 화면으로 가기</a> <a class="btn btn--quiet" href="/">모아 홈</a></p>
  </section>
</main>
</body>
</html>"##
    )
}

pub fn render_trash_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    trash_all: bool,
) -> String {
    let head = if trash_all {
        r##"<h1 class="page-head__title">휴지통</h1>
        <p class="page-head__sub">지운 파일을 되살립니다.</p>"##
    } else {
        r##"<h1 class="page-head__title">내 휴지통</h1>
        <p class="page-head__sub">내가 올리고 내가 지운 파일을 30일 안에 되살립니다.</p>"##
    };
    let note = if trash_all {
        r##"<p class="help">보존 기간이 지난 파일은 목록에 나오지 않고 되살릴 수 없습니다.</p>"##
    } else {
        r##"<p class="help">다른 사람이 지운 내 파일은 여기 나오지 않습니다 — 관리자에게 되살려 달라고 요청하세요. 보존 기간(30일)이 지난 파일은 되살릴 수 없습니다.</p>"##
    };
    let extra_cols = if trash_all {
        r##"<th scope="col">올린 사람</th><th scope="col">지운 사람</th>"##
    } else {
        ""
    };
    let tbody_attr = if trash_all { "" } else { " data-trash-own" };

    let body = format!(
        r##"<header class="page-head">
  <div class="page-head__text">
    {head}
  </div>
  <div class="page-head__actions">
    <button type="button" class="btn btn--quiet" data-help-open>
      <span class="icon" data-icon="help"></span><span>사용 방법</span>
    </button>
  </div>
</header>
{note}
<div id="trash-ok" class="ok-note" role="status" aria-live="polite" hidden></div>
<section class="card card--flush">
  <div class="table-wrap">
    <table class="files">
      <thead>
        <tr>
          <th scope="col">이름</th>
          <th scope="col">크기</th>
          <th scope="col">등급</th>
          {extra_cols}
          <th scope="col">지운 시각</th>
          <th scope="col">작업</th>
        </tr>
      </thead>
      <tbody id="trash-body"{tbody_attr}></tbody>
    </table>
  </div>
  <p id="trash-empty" class="muted" hidden>휴지통이 비어 있습니다.</p>
</section>"##
    );
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, &body)
}

pub fn render_admin_fetch_hosts_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
) -> String {
    let body = r##"<header class="page-head">
  <div class="page-head__text">
    <h1 class="page-head__title">URL 가져오기 허용 사이트</h1>
    <p class="page-head__sub">「URL 로 가져오기」가 접속할 수 있는 사이트를 정합니다. <a href="/tbox/admin">관리자 페이지로 돌아가기</a></p>
  </div>
  <div class="page-head__actions">
    <button type="button" class="btn btn--quiet" data-help-open>
      <span class="icon" data-icon="help"></span><span>사용 방법</span>
    </button>
    <button id="fetch-hosts-add-open" class="btn" type="button" aria-haspopup="dialog" aria-controls="fetch-hosts-add-dialog">
      <span class="icon" data-icon="plus"></span>사이트 추가
    </button>
  </div>
</header>
<p class="warn">여기에 넣은 사이트로는 서버가 직접 접속합니다. 꼭 필요한 곳만, 정확한 이름으로 넣으세요. 저장에는 사유와 인증 앱 코드가 필요합니다.</p>
<section class="card card--pad perm-edit">
  <div class="table-wrap">
    <table class="files perm-table">
      <thead>
        <tr>
          <th scope="col">호스트</th>
          <th scope="col">메모</th>
          <th scope="col">허용</th>
          <th scope="col">넣은 사람</th>
          <th scope="col">마지막 변경</th>
        </tr>
      </thead>
      <tbody id="fetch-hosts-table"></tbody>
    </table>
  </div>
  <p id="fetch-hosts-empty" class="muted" hidden>등록된 사이트가 없습니다. 오른쪽 위 「사이트 추가」 로 넣으세요. 목록이 비어 있으면 「URL 로 가져오기」 단추 자체가 보이지 않습니다.</p>
  <div class="perm-preview">
    <p class="field__label">변경 미리보기</p>
    <ul id="fetch-hosts-preview" class="list list--scroll"></ul>
    <p id="fetch-hosts-preview-empty" class="muted">바꾼 것이 없습니다. 「허용」을 켜고 끄거나 사이트를 추가하면 여기에 나옵니다.</p>
  </div>
  <div class="perm-form__actions">
    <button id="fetch-hosts-save" class="btn" type="button">저장</button>
    <button id="fetch-hosts-reset" class="btn btn--quiet" type="button">되돌리기</button>
  </div>
  <p id="fetch-hosts-msg" class="msg" role="alert" aria-live="polite"></p>
</section>
<dialog id="fetch-hosts-add-dialog" class="modal modal--form" aria-labelledby="fetch-hosts-add-title">
  <div class="modal__head">
    <span class="preview__mark"><span class="icon" data-icon="plus"></span></span>
    <div class="preview__headtext">
      <h2 class="modal__title" id="fetch-hosts-add-title">사이트 추가</h2>
      <div class="modal__meta"><span>정확한 호스트 이름만, https 로만 나갑니다</span></div>
    </div>
    <button id="fetch-hosts-add-dialog-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button>
  </div>
  <div class="modal__body">
    <form id="fetch-hosts-add" class="form form--grid" autocomplete="off">
      <label class="field">
        <span class="field__label">호스트 (예: <code>drive.google.com</code>)</span>
        <input id="fetch-hosts-new" type="text" maxlength="253" placeholder="example.com">
      </label>
      <label class="field">
        <span class="field__label">메모 (선택, 200자 이내)</span>
        <input id="fetch-hosts-new-note" type="text" maxlength="200">
      </label>
    </form>
    <ul id="fetch-hosts-rules" class="notice__list muted"></ul>
  </div>
  <div class="modal__foot">
    <p id="fetch-hosts-add-msg" class="msg" role="alert" aria-live="polite"></p>
    <button id="fetch-hosts-add-dialog-close" class="btn btn--quiet" type="button">닫기</button>
    <button id="fetch-hosts-add-btn" class="btn" type="submit" form="fetch-hosts-add">목록에 추가</button>
  </div>
</dialog>
<dialog id="fetch-hosts-dialog" class="modal modal--form" aria-labelledby="fetch-hosts-dialog-title">
  <div class="modal__head">
    <span class="preview__mark"><span class="icon" data-icon="lock"></span></span>
    <div class="preview__headtext">
      <h2 class="modal__title" id="fetch-hosts-dialog-title">허용 사이트 변경 확인</h2>
      <div class="modal__meta"><span id="fetch-hosts-dialog-count"></span></div>
    </div>
    <button id="fetch-hosts-dialog-x" class="btn btn--icon" type="button" aria-label="닫기"><span class="icon" data-icon="x"></span></button>
  </div>
  <div class="modal__body">
    <ul id="fetch-hosts-dialog-list" class="list list--scroll"></ul>
    <form id="fetch-hosts-form" class="form form--grid" autocomplete="off">
      <label class="field field--full">
        <span class="field__label">사유 (필수 · 500자)</span>
        <input id="fetch-hosts-reason" type="text" maxlength="500" required>
      </label>
      <label class="field">
        <span class="field__label">인증 앱의 6자리 코드</span>
        <input id="fetch-hosts-otp" type="text" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{6}" maxlength="6" required>
      </label>
      <button id="fetch-hosts-submit" class="btn" type="submit">적용</button>
    </form>
  </div>
  <div class="modal__foot">
    <p id="fetch-hosts-dialog-msg" class="msg" role="alert" aria-live="polite"></p>
    <button id="fetch-hosts-dialog-close" class="btn btn--quiet" type="button">닫기</button>
  </div>
</dialog>"##;
    render_canonical_shell(assets_dir, repo_root, prefs, user, opts, body)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn sample_user() -> PageUser {
        PageUser {
            id: 1,
            username: "admin01".to_string(),
            display_name: Some("관리자".to_string()),
            role: "Admin".to_string(),
            mfa_enabled: false,
            high_contrast: false,
            can_admin: true,
        }
    }

    fn sample_opts() -> ShellOptions<'static> {
        ShellOptions {
            title: "내 계정",
            active_nav: "settings",
            page_key: "settings",
            msg_top: false,
            help_key: Some("settings"),
            alerts_pwa: false,
            acting: false,
            real_role: "Admin",
            acting_team_name: None,
            sidebar_collapsed: false,
        }
    }

    #[test]
    fn settings_and_forced_gate_include_canvas_mfa_fragment() {
        let missing = PathBuf::from("__nonexistent_assets__");
        let prefs = DesignPrefs::default();
        let user = sample_user();
        let opts = sample_opts();

        let settings_html = render_settings_page(&missing, &missing, &prefs, &user, &opts);
        assert!(settings_html.contains(r##"id="mfa-off" hidden"##));
        assert!(settings_html.contains(r##"id="mfa-setup" class="mfa-setup" hidden"##));
        assert!(settings_html.contains(r##"<canvas id="mfa-qr" class="mfa-qr""##));
        assert!(settings_html.contains(r##"id="mfa-disable-dialog""##));

        let gate_html = render_files_page(
            &missing,
            &missing,
            &prefs,
            &user,
            &opts,
            true,
            Some("mfa_setup"),
        );
        assert!(gate_html.contains(r##"id="forced-gate""##));
        assert!(gate_html.contains(r##"id="forced-mfa-slot""##));
        assert!(gate_html.contains(r##"<canvas id="mfa-qr" class="mfa-qr""##));
    }

    #[test]
    fn users_page_includes_invite_requests_invites_and_ai_settings() {
        let missing = PathBuf::from("__nonexistent_assets__");
        let prefs = DesignPrefs::default();
        let user = sample_user();
        let mut opts = sample_opts();
        opts.title = "계정 관리";
        opts.active_nav = "users";
        opts.page_key = "users";
        opts.help_key = Some("users");

        let html = render_users_page(&missing, &missing, &prefs, &user, &opts);
        assert!(html.contains(r##"id="invite-requests""##));
        assert!(html.contains(r##"id="invite-requests-body""##));
        assert!(html.contains(r##"id="invite-approve-dialog""##));
        assert!(html.contains(r##"id="invite-reject-dialog""##));
        assert!(html.contains(r##"id="member-invites""##));
        assert!(html.contains(r##"id="member-ai-settings""##));
        assert!(html.contains("/tbox/assets/member.js"));
        assert!(!html.contains("<script>"));
        assert!(!html.contains("style=\""));
    }

    #[test]
    fn consent_and_join_pages_include_agree_all_checkboxes() {
        let missing = PathBuf::from("__nonexistent_assets__");
        let prefs = DesignPrefs::default();
        let user = sample_user();
        let consents = HashMap::new();

        let consent_html = render_consent_page(&missing, &prefs, &user, true, false, &consents, Some("/tbox/"));
        assert!(consent_html.contains(r##"id="consent-all""##));
        assert!(consent_html.contains(r##"id="consent-terms""##));
        assert!(consent_html.contains(r##"id="consent-privacy""##));
        assert!(consent_html.contains("모두 동의합니다"));

        let join_html = crate::p3_pages::render_member_join_page(&missing, &prefs, "csrf-token");
        assert!(join_html.contains(r##"id="join-agree-all""##));
        assert!(join_html.contains(r##"id="join-terms""##));
        assert!(join_html.contains(r##"id="join-age14""##));
    }
}
