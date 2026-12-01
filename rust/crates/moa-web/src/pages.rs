use crate::html::{
    escape_html, render_moa_document, render_moa_footer, render_wordmark, DesignPrefs,
};

#[derive(Debug, Clone)]
pub struct PageUser {
    pub username: String,
    pub display_name: Option<String>,
    pub role: String,
    pub mfa_enabled: bool,
    pub high_contrast: bool,
    pub can_admin: bool,
}

impl PageUser {
    pub fn person_label(&self) -> String {
        match self.display_name.as_deref().map(str::trim) {
            Some(name) if !name.is_empty() => format!("{name} ({})", self.username),
            _ => self.username.clone(),
        }
    }

    pub fn role_korean(&self) -> &'static str {
        match self.role.as_str() {
            "Admin" => "관리자",
            "Manager" => "팀장",
            "Employee" => "직원",
            "Guest" => "손님",
            _ => "구성원",
        }
    }
}

fn render_signed_nav(user: &PageUser, active: &str) -> String {
    let wm = render_wordmark(true, true);
    let label = escape_html(&user.person_label());
    let role_kr = escape_html(user.role_korean());
    let cur = |k: &str| if active == k { r#" aria-current="page""# } else { "" };
    format!(
        r##"<header class="moa-nav">
  <a class="moa-logo" href="/">{wm}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a>
  <nav aria-label="주 메뉴">
    <a href="/"{c_home}>모아 홈</a>
    <a href="/tbox/"{c_files}>자료실</a>
    <a href="/tbox/activity"{c_act}>내 활동</a>
    <a class="moa-account" href="/tbox/settings"{c_set}>{label} · {role_kr}</a>
    <button type="button" class="btn btn--quiet btn--small" data-moa-theme-toggle aria-label="밝은/어두운 화면 전환">테마</button>
    <button type="button" class="btn btn--quiet" data-moa-logout>로그아웃</button>
  </nav>
</header>"##,
        c_home = cur("home"),
        c_files = cur("files"),
        c_act = cur("activity"),
        c_set = cur("settings"),
    )
}

/// Public landing page (`GET /` when signed out), mirroring `src/views/launcher.php`.
pub fn render_public_landing(prefs: &DesignPrefs) -> String {
    let logo_wm = render_wordmark(true, true);
    let hero_wm = render_wordmark(false, false);
    let footer = render_moa_footer(false);
    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
<header class="moa-nav">
  <a class="moa-logo" href="/">{logo_wm}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a>
  <nav aria-label="주 메뉴">
    <button type="button" class="btn btn--quiet btn--small" data-moa-theme-toggle aria-label="밝은/어두운 화면 전환">테마</button>
    <a class="btn moa-nav-join" href="/tbox/login">로그인</a>
  </nav>
</header>
<main class="moa-container" id="moa-main" tabindex="-1">
  <section class="landing-hero" aria-labelledby="landing-title">
    <p class="home-wordmark" aria-hidden="true">{hero_wm}</p>
    <h1 id="landing-title">우리 회사의 일과 자료를 한곳에 모아.</h1>
    <p class="landing-hero__lead">업무 · 자료실 · 메신저 · 우리 공간을 계정 하나로 — 초대받은 동료만 들어올 수 있어요.</p>
    <div class="landing-hero__actions">
      <a class="btn" href="/tbox/login">로그인</a>
      <a class="btn btn--quiet" href="/tbox/api/health">서비스 상태</a>
    </div>
  </section>
  <section class="landing-features" aria-labelledby="landing-features-title">
    <h2 id="landing-features-title">모아에서 할 수 있는 일</h2>
    <div class="landing-features__grid">
      <article class="card card--pad">
        <div class="landing-features__head">
          <div><h3>업무</h3><p class="help">작업 · 프로젝트 · 문서</p></div>
        </div>
        <p class="landing-features__label">이렇게 써요</p>
        <ul>
          <li>오늘 할 일을 중요한 순서로 봐요</li>
          <li>문서로 진행 상황과 회의록을 남겨요</li>
          <li>프로젝트 단위로 자료를 정리해요</li>
        </ul>
      </article>
      <article class="card card--pad">
        <div class="landing-features__head">
          <div><h3>자료실</h3><p class="help">파일 보관 · 공유</p></div>
        </div>
        <p class="landing-features__label">이렇게 써요</p>
        <ul>
          <li>팀 · 공개 범위를 정해 파일을 나눠요</li>
          <li>권한 있는 폴더 트리에서 빠르게 찾아요</li>
          <li>민감정보·파일 무결성을 자동으로 확인해요</li>
        </ul>
      </article>
      <article class="card card--pad">
        <div class="landing-features__head">
          <div><h3>메신저</h3><p class="help">대화 · AI 도움</p></div>
        </div>
        <p class="landing-features__label">이렇게 써요</p>
        <ul>
          <li>어느 화면에서나 대화를 이어가요</li>
          <li>모아 AI 에게 묻고 글을 다듬어요</li>
        </ul>
      </article>
      <article class="card card--pad">
        <div class="landing-features__head">
          <div><h3>우리 공간</h3><p class="help">모임 · 자유 · 익명게시판</p></div>
        </div>
        <p class="landing-features__label">이렇게 써요</p>
        <ul>
          <li>공지와 자유게시판으로 소식을 나눠요</li>
          <li>회의 그림판으로 실시간 함께 그려요</li>
        </ul>
      </article>
    </div>
  </section>
  <section class="landing-steps" aria-labelledby="landing-steps-title">
    <h2 id="landing-steps-title">이렇게 시작해요</h2>
    <ol>
      <li><span class="landing-steps__num" aria-hidden="true">1</span><div><h3>계정 확인</h3><p>기존 Qaredi 아이디와 비밀번호를 그대로 사용할 수 있습니다.</p></div></li>
      <li><span class="landing-steps__num" aria-hidden="true">2</span><div><h3>2단계 인증 보호</h3><p>일회용 인증 앱(TOTP)과 세션 보호로 안전하게 로그인해요.</p></div></li>
      <li><span class="landing-steps__num" aria-hidden="true">3</span><div><h3>모아 홈에서 시작</h3><p>자료실 · 내 활동 · 계정 설정을 한 곳에서 바로 이용해요.</p></div></li>
    </ol>
  </section>
  <section class="landing-trust" aria-labelledby="landing-trust-title">
    <h2 id="landing-trust-title">안전하게 써요</h2>
    <ul>
      <li><span>초대받은 사람만 로그인해 사용해요</span></li>
      <li><span>로그인 보호 — Argon2id · 일회용 비밀번호(TOTP)</span></li>
      <li><span>역할 · 팀 · 공개 범위로 볼 사람을 정해요</span></li>
      <li><span>누가 언제 무엇을 했는지 감사 로그로 기록해요</span></li>
    </ul>
  </section>
  <section class="landing-faq" aria-labelledby="landing-faq-title">
    <h2 id="landing-faq-title">자주 묻는 질문</h2>
    <details><summary>기존 Qaredi 계정을 그대로 쓰나요?</summary><p>네. 기존 Argon2id 비밀번호와 TOTP 2단계 인증 규격이 호환됩니다.</p></details>
    <details><summary>내 파일과 글은 누가 보나요?</summary><p>설정한 공개 범위와 역할 권한 안의 사람만 볼 수 있습니다.</p></details>
  </section>
</main>
{footer}"##
    );
    render_moa_document(
        "모아 — 우리 회사의 일과 자료를 한곳에",
        prefs,
        r#" class="moa-site moa-home" data-base="/tbox" data-community-base="/community" data-signed="no""#,
        &body,
    )
}

/// Authenticated MOA home (`GET /` when signed in).
pub fn render_authenticated_home(
    prefs: &DesignPrefs,
    user: &PageUser,
    file_count: i64,
    folder_count: i64,
) -> String {
    let nav = render_signed_nav(user, "home");
    let footer = render_moa_footer(true);
    let name = escape_html(&user.person_label());
    let role_kr = escape_html(user.role_korean());
    let mfa_badge = if user.mfa_enabled {
        "2단계 인증 켜짐"
    } else {
        "2단계 인증 꺼짐 (설정 권장)"
    };
    let admin_card = if user.can_admin {
        r##"<a class="moa-service-card" data-service="spaces" href="/tbox/activity">
  <span class="moa-service-label">관리자 · 감사</span>
  <h3>내 활동과 감사 기록</h3>
  <p>로그인·보안 변경 이력을<br>투명하게 확인합니다.</p>
  <span class="moa-service-go">활동 보기 <b aria-hidden="true">↗</b></span>
</a>"##
    } else {
        ""
    };

    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container" id="moa-main" tabindex="-1">
  <section class="moa-workspace-banner" aria-labelledby="moa-banner-title">
    <div>
      <p class="moa-kicker">모아 홈 · {role_kr}</p>
      <h1 id="moa-banner-title">{name} 님, 오늘도 차분하게 시작하세요.</h1>
      <p>{mfa_badge} · 자료실 파일 {file_count}개 · 폴더 {folder_count}개</p>
    </div>
    <a href="/tbox/">자료실 열기 ↗</a>
  </section>
  <section class="moa-choose" aria-labelledby="moa-services-title">
    <div class="moa-section-head">
      <div><p class="moa-kicker">하나의 계정, 연결된 도구</p><h2 id="moa-services-title">지금 하려는 일에 맞게.</h2></div>
    </div>
    <nav class="moa-services" aria-label="서비스 선택">
      <a class="moa-service-card" data-service="library" href="/tbox/">
        <span class="moa-service-label">자료실</span>
        <h3>팀 파일을 함께 써요</h3>
        <p>보관 중인 파일 {file_count}개,<br>폴더 {folder_count}개를 열고 바로 나눕니다.</p>
        <span class="moa-service-go">자료실 열기 <b aria-hidden="true">↗</b></span>
      </a>
      <a class="moa-service-card" data-service="assistant" href="/tbox/settings">
        <span class="moa-service-label">내 계정</span>
        <h3>비밀번호 · 2단계 인증</h3>
        <p>비밀번호 변경, 인증 앱(TOTP) 등록,<br>고대비 화면 설정을 관리합니다.</p>
        <span class="moa-service-go">계정 설정 <b aria-hidden="true">↗</b></span>
      </a>
      <a class="moa-service-card" data-service="work" href="/tbox/activity">
        <span class="moa-service-label">내 활동</span>
        <h3>최근 로그인 · 보안 기록</h3>
        <p>내가 수행한 로그인·설정 변경<br>감사 이력을 확인합니다.</p>
        <span class="moa-service-go">내 활동 보기 <b aria-hidden="true">↗</b></span>
      </a>
      {admin_card}
    </nav>
  </section>
  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
</main>
{footer}"##
    );
    render_moa_document(
        "모아 홈",
        prefs,
        r#" class="moa-site moa-home" data-base="/tbox" data-community-base="/community" data-signed="yes""#,
        &body,
    )
}

/// Split-pane MOA login page (`GET /tbox/login`), mirroring `src/handlers/login_page.php`.
pub fn render_login_page(prefs: &DesignPrefs, next_path: Option<&str>) -> String {
    let wm = render_wordmark(false, true);
    let next_val = escape_html(next_path.unwrap_or("/"));
    let body = format!(
        r##"<a class="skip" href="#login-form">로그인 폼으로 건너뛰기</a>
<div class="login">
  <section class="login__brand">
    <div class="login__brand-top">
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
      <form id="login-form" class="form" method="post" action="/tbox/api/login" data-moa-form="login" autocomplete="off">
        <input type="hidden" name="next" value="{next_val}">
        <div class="page-head__text">
          <h1 class="page-head__title">로그인</h1>
          <p class="page-head__sub">아이디와 비밀번호로 로그인하세요. 2단계 인증을 켠 계정은 다음 단계에서 6자리 코드를 입력합니다.</p>
        </div>
        <label class="field" for="username">
          <span class="field__label">아이디</span>
          <input
            id="username"
            name="username"
            type="text"
            inputmode="latin"
            autocapitalize="none"
            autocorrect="off"
            spellcheck="false"
            autocomplete="username webauthn"
            pattern="[a-z0-9_.-]+"
            minlength="3"
            maxlength="64"
            aria-describedby="username-error"
            required
            autofocus
          >
          <span id="username-error" class="moa-field-err" aria-live="polite"></span>
        </label>
        <label class="field" for="password">
          <span class="field__label">비밀번호</span>
          <input
            id="password"
            name="password"
            type="password"
            autocomplete="current-password"
            minlength="10"
            maxlength="1024"
            aria-describedby="password-error"
            required
          >
          <span id="password-error" class="moa-field-err" aria-live="polite"></span>
        </label>
        <label class="field otp-box" id="otp-field" for="otp" hidden>
          <span class="field__label">인증 앱의 6자리 코드</span>
          <input
            id="otp"
            name="otp"
            type="text"
            inputmode="numeric"
            autocomplete="one-time-code"
            pattern="[0-9]{{6}}"
            maxlength="6"
            spellcheck="false"
            aria-describedby="otp-error"
          >
          <span id="otp-error" class="moa-field-err" aria-live="polite"></span>
        </label>
        <button id="login-submit" class="btn btn--block" type="submit">로그인</button>
        <p id="msg" class="msg" role="alert" aria-live="polite"></p>
      </form>
      <p class="legal-links"><a href="/">모아 홈</a> · <a href="/tbox/api/health">서비스 상태</a></p>
    </section>
  </section>
</div>"##
    );
    render_moa_document(
        "로그인 · 모아",
        prefs,
        r#" data-page="login" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
}

/// Account settings page (`GET /tbox/settings`).
pub fn render_settings_page(prefs: &DesignPrefs, user: &PageUser) -> String {
    let nav = render_signed_nav(user, "settings");
    let footer = render_moa_footer(true);
    let username = escape_html(&user.username);
    let label = escape_html(&user.person_label());
    let role_kr = escape_html(user.role_korean());
    let mfa_status = if user.mfa_enabled {
        "켜짐 (6자리 인증 앱 사용 중)"
    } else {
        "꺼짐"
    };
    let hc_checked = if user.high_contrast { " checked" } else { "" };
    let mfa_action_html = if user.mfa_enabled {
        r##"<form id="mfa-disable-form" class="form" data-moa-form="mfa-disable">
  <label class="field" for="mfa-dis-pw"><span class="field__label">현재 비밀번호</span><input id="mfa-dis-pw" name="password" type="password" autocomplete="current-password" required></label>
  <label class="field" for="mfa-dis-code"><span class="field__label">인증 앱 6자리 코드</span><input id="mfa-dis-code" name="code" type="text" inputmode="numeric" pattern="[0-9]{6}" maxlength="6" required></label>
  <button class="btn btn--quiet" type="submit">2단계 인증 끄기</button>
</form>"##
    } else {
        r##"<div id="mfa-enroll-area" class="form">
  <button id="mfa-enroll-btn" class="btn" type="button">2단계 인증 QR 코드 발급</button>
  <div id="mfa-enroll-secret" class="moa-rust-box" hidden>
    <p>모바일 인증 앱(Google Authenticator · Aegis · Apple 암호 등)으로 아래 QR 코드를 스캔한 뒤 6자리 코드를 입력하세요.</p>
    <div class="moa-qr-wrap">
      <img id="mfa-qr-img" class="moa-qr-img" width="220" height="220" alt="2단계 인증 QR 코드">
    </div>
    <div class="moa-qr-actions">
      <a id="mfa-otpauth-link" class="btn btn--quiet" href="#" hidden>이 기기의 인증 앱으로 열기</a>
      <button id="mfa-copy-secret" class="btn btn--quiet" type="button">비밀키 복사</button>
    </div>
    <details class="moa-qr-manual">
      <summary>QR 스캔이 안 되나요? 수동 입력용 비밀키 보기</summary>
      <p><strong>비밀키:</strong> <code id="mfa-secret-text"></code></p>
      <p><strong>URI:</strong> <code id="mfa-uri-text"></code></p>
    </details>
    <form id="mfa-confirm-form" class="form" data-moa-form="mfa-confirm">
      <label class="field" for="mfa-conf-code"><span class="field__label">확인 코드 (6자리)</span><input id="mfa-conf-code" name="code" type="text" inputmode="numeric" autocomplete="one-time-code" placeholder="6자리 숫자" pattern="[0-9]{6}" maxlength="6" required></label>
      <button class="btn" type="submit">2단계 인증 켜기</button>
    </form>
  </div>
</div>"##
    };

    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">내 계정</h1>
      <p class="page-head__sub">{label} · 아이디 {username} · 역할 {role_kr}</p>
    </div>
  </header>
  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
  <div class="moa-rust-grid">
    <section class="panel" aria-labelledby="pw-title">
      <h2 id="pw-title">비밀번호 변경</h2>
      <p class="help">최소 10자 이상으로 설정하세요. 변경 후에도 보안 기준을 지킵니다.</p>
      <form id="pw-form" class="form" data-moa-form="password">
        <label class="field" for="pw-current">
          <span class="field__label">현재 비밀번호</span>
          <input id="pw-current" name="current_password" type="password" autocomplete="current-password" required>
        </label>
        <label class="field" for="pw-new">
          <span class="field__label">새 비밀번호 (10자 이상)</span>
          <input id="pw-new" name="new_password" type="password" autocomplete="new-password" minlength="10" maxlength="1024" required>
        </label>
        <button class="btn" type="submit">비밀번호 변경</button>
      </form>
    </section>
    <section class="panel" aria-labelledby="mfa-title">
      <h2 id="mfa-title">2단계 인증 (TOTP)</h2>
      <p class="help">현재 상태: <strong id="mfa-status-text">{mfa_status}</strong></p>
      {mfa_action_html}
    </section>
    <section class="panel" aria-labelledby="pref-title">
      <h2 id="pref-title">화면 접근성 설정</h2>
      <label class="moa-rust-check" for="hc-toggle">
        <input id="hc-toggle" type="checkbox"{hc_checked}>
        <span>고대비 화면 사용</span>
      </label>
    </section>
  </div>
</main>
{footer}"##
    );
    render_moa_document(
        "내 계정 · 모아",
        prefs,
        r#" class="moa-site" data-page="settings" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
}

/// My activity page (`GET /tbox/activity`).
pub fn render_activity_page(prefs: &DesignPrefs, user: &PageUser) -> String {
    let nav = render_signed_nav(user, "activity");
    let footer = render_moa_footer(true);
    let label = escape_html(&user.person_label());

    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">내 활동</h1>
      <p class="page-head__sub">{label} 계정의 최근 보안 및 활동 기록입니다.</p>
    </div>
  </header>
  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
  <section class="panel" aria-label="내 활동 목록">
    <table class="moa-rust-table">
      <thead>
        <tr><th scope="col">시각</th><th scope="col">요약</th><th scope="col">결과</th></tr>
      </thead>
      <tbody id="activity-tbody">
        <tr><td colspan="3">활동 기록을 불러오는 중입니다...</td></tr>
      </tbody>
    </table>
    <div class="moa-rust-pager">
      <button id="activity-prev" class="btn btn--quiet" type="button" disabled>이전</button>
      <span id="activity-page-info">1페이지</span>
      <button id="activity-next" class="btn btn--quiet" type="button" disabled>다음</button>
    </div>
  </section>
</main>
{footer}"##
    );
    render_moa_document(
        "내 활동 · 모아",
        prefs,
        r#" class="moa-site" data-page="activity" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
}

/// Full authenticated MOA files workspace (`GET /tbox/` or `/tbox`).
pub fn render_files_page(prefs: &DesignPrefs, user: &PageUser, can_upload: bool) -> String {
    let nav = render_signed_nav(user, "files");
    let footer = render_moa_footer(true);
    let role_kr = escape_html(user.role_korean());
    let can_upload_attr = if can_upload { "yes" } else { "no" };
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
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">자료실</h1>
      <p class="page-head__sub">역할({role_kr}) 권한에 맞는 폴더와 파일을 안전하게 관리합니다.</p>
    </div>
    <div class="page-head__actions moa-file-head-actions">
      {upload_btn}
      <a class="btn btn--quiet" href="/">모아 홈</a>
    </div>
  </header>

  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
  <div id="files-ok" class="ok-note" role="status" aria-live="polite" hidden></div>

  <div class="workspace">
    <aside class="panel panel--tight foldertree" id="folder-pane" aria-label="폴더">
      <div class="foldertree__head">
        <h2 class="panel__title">폴더</h2>
        {folder_new_btn}
      </div>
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
        <div>
          <p class="q-eyebrow">자료실</p>
          <h2 id="q-location-title">전체 루트</h2>
        </div>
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
              <tr>
                <th scope="col">이름</th>
                <th scope="col">크기</th>
                <th scope="col">등급</th>
                <th scope="col">올린 사람</th>
                <th scope="col">시각</th>
                <th scope="col">작업</th>
              </tr>
            </thead>
            <tbody id="files-body">
              <tr><td colspan="6">목록을 불러오는 중입니다...</td></tr>
            </tbody>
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
</main>

<dialog id="upload-dialog" class="moa-dialog" aria-labelledby="upload-dialog-title">
  <div class="moa-dialog__head">
    <h2 id="upload-dialog-title">파일 올리기</h2>
    <button type="button" class="btn btn--quiet btn--small" data-close-dialog="upload-dialog">닫기</button>
  </div>
  <form id="upload-form" class="form" data-moa-form="upload">
    <div id="upload-dropzone" class="moa-dropzone" tabindex="0" role="button" aria-label="파일을 끌어오거나 눌러서 선택">
      <p id="upload-drop-label">이곳에 파일을 끌어오거나 클릭해 선택하세요 (최대 100MB).</p>
    </div>
    <label class="field" for="upload-file-input">
      <span class="field__label">파일 선택</span>
      <input id="upload-file-input" name="file" type="file" required>
    </label>
    <label class="field" for="upload-level">
      <span class="field__label">공개 등급</span>
      <select id="upload-level" name="access_level">
        <option value="public">전체 공개 (public)</option>
        <option value="internal" selected>사내 공유 (internal)</option>
        <option value="team">팀 전용 (team)</option>
        <option value="admin-only">관리자 전용 (admin-only)</option>
        <option value="private">개인 (private)</option>
      </select>
    </label>
    <label class="field" id="upload-team-field" for="upload-team" hidden>
      <span class="field__label">대상 팀</span>
      <select id="upload-team" name="team_id"></select>
    </label>
    <label class="field" for="upload-desc">
      <span class="field__label">설명 (선택, 최대 500자)</span>
      <input id="upload-desc" name="description" type="text" maxlength="500" placeholder="파일에 대한 간단한 설명">
    </label>
    <progress id="upload-progress" class="moa-progress" value="0" max="100" hidden></progress>
    <button id="upload-submit-btn" class="btn" type="submit">업로드 시작</button>
  </form>
</dialog>

<dialog id="folder-dialog" class="moa-dialog" aria-labelledby="folder-dialog-title">
  <div class="moa-dialog__head">
    <h2 id="folder-dialog-title">폴더 만들기</h2>
    <button type="button" class="btn btn--quiet btn--small" data-close-dialog="folder-dialog">닫기</button>
  </div>
  <form id="folder-form" class="form" data-moa-form="folder">
    <input id="folder-edit-id" type="hidden" value="">
    <label class="field" for="folder-name-input">
      <span class="field__label">폴더 이름 (1~50자)</span>
      <input id="folder-name-input" name="name" type="text" maxlength="50" required>
    </label>
    <label class="field" for="folder-level-input">
      <span class="field__label">폴더 등급</span>
      <select id="folder-level-input" name="access_level">
        <option value="public">전체 공개 (public)</option>
        <option value="internal" selected>사내 공유 (internal)</option>
        <option value="team">팀 전용 (team)</option>
        <option value="admin-only">관리자 전용 (admin-only)</option>
        <option value="private">개인 (private)</option>
      </select>
    </label>
    <label class="field" id="folder-team-field" for="folder-team-input" hidden>
      <span class="field__label">대상 팀</span>
      <select id="folder-team-input" name="team_id"></select>
    </label>
    <button class="btn" type="submit">저장</button>
  </form>
</dialog>

<dialog id="preview-dialog" class="moa-dialog moa-dialog--wide" aria-labelledby="preview-dialog-title">
  <div class="moa-dialog__head">
    <h2 id="preview-dialog-title">미리보기</h2>
    <div class="moa-file-actions">
      <a id="preview-download-link" class="btn btn--small" href="#">다운로드</a>
      <button type="button" class="btn btn--quiet btn--small" data-close-dialog="preview-dialog">닫기</button>
    </div>
  </div>
  <div id="preview-content" class="moa-preview-box"></div>
</dialog>

<dialog id="edit-file-dialog" class="moa-dialog" aria-labelledby="edit-file-title">
  <div class="moa-dialog__head">
    <h2 id="edit-file-title">파일 정보 수정</h2>
    <button type="button" class="btn btn--quiet btn--small" data-close-dialog="edit-file-dialog">닫기</button>
  </div>
  <form id="edit-file-form" class="form" data-moa-form="edit-file">
    <input id="edit-file-id" type="hidden" value="">
    <label class="field" for="edit-file-name">
      <span class="field__label">파일 이름 (확장자 유지)</span>
      <input id="edit-file-name" name="original_name" type="text" maxlength="255" required>
    </label>
    <label class="field" for="edit-file-desc">
      <span class="field__label">설명</span>
      <input id="edit-file-desc" name="description" type="text" maxlength="500">
    </label>
    <label class="field" for="edit-file-level">
      <span class="field__label">공개 등급</span>
      <select id="edit-file-level" name="access_level">
        <option value="public">전체 공개 (public)</option>
        <option value="internal">사내 공유 (internal)</option>
        <option value="team">팀 전용 (team)</option>
        <option value="admin-only">관리자 전용 (admin-only)</option>
        <option value="private">개인 (private)</option>
      </select>
    </label>
    <label class="field" id="edit-file-team-field" for="edit-file-team" hidden>
      <span class="field__label">대상 팀</span>
      <select id="edit-file-team" name="team_id"></select>
    </label>
    <label class="field" for="edit-file-folder">
      <span class="field__label">폴더 이동</span>
      <select id="edit-file-folder" name="folder_id"></select>
    </label>
    <button class="btn" type="submit">변경 저장</button>
  </form>
</dialog>

<dialog id="share-dialog" class="moa-dialog" aria-labelledby="share-dialog-title">
  <div class="moa-dialog__head">
    <h2 id="share-dialog-title">공유 링크 만들기</h2>
    <button type="button" class="btn btn--quiet btn--small" data-close-dialog="share-dialog">닫기</button>
  </div>
  <p id="share-file-name" class="help"></p>
  <form id="share-form" class="form" data-moa-form="share">
    <input id="share-file-id" type="hidden" value="">
    <label class="field" for="share-hours">
      <span class="field__label">유효 기간 (1~168시간, 최대 7일)</span>
      <input id="share-hours" name="expires_hours" type="number" min="1" max="168" value="24" required>
    </label>
    <label class="field" for="share-max-dl">
      <span class="field__label">최대 다운로드 횟수 (1~10회)</span>
      <input id="share-max-dl" name="max_downloads" type="number" min="1" max="10" value="3" required>
    </label>
    <label class="field" for="share-reason">
      <span class="field__label">발급 메모 (선택)</span>
      <input id="share-reason" name="reason_text" type="text" maxlength="500" placeholder="공유 대상이나 목적">
    </label>
    <button class="btn" type="submit">공유 링크 발급</button>
  </form>
  <div id="share-created-box" class="moa-rust-box" hidden>
    <p>이 링크는 보안상 지금 한 번만 전체 주소가 표시됩니다.</p>
    <code id="share-created-url"></code>
    <button id="share-copy-btn" class="btn btn--quiet btn--small" type="button">링크 복사</button>
  </div>
</dialog>

{footer}"##
    );
    let body_attrs = format!(
        r#" class="moa-site" data-page="files" data-base="/tbox" data-community-base="/community" data-can-upload="{can_upload_attr}""#
    );
    render_moa_document("자료실 · 모아", prefs, &body_attrs, &body)
}

pub fn render_not_found_page(prefs: &DesignPrefs) -> String {
    let wm = render_wordmark(true, true);
    let footer = render_moa_footer(false);
    let body = format!(
        r##"<header class="moa-nav"><a class="moa-logo" href="/">{wm}</a></header>
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <section class="panel panel--narrow" aria-labelledby="not-found-title">
    <h1 id="not-found-title">찾을 수 없습니다</h1>
    <p class="help">요청하신 주소가 없거나 이동되었습니다.</p>
    <a class="btn" href="/">모아 홈으로 돌아가기</a>
  </section>
</main>
{footer}"##
    );
    render_moa_document("찾을 수 없습니다 · 모아", prefs, r#" class="moa-site""#, &body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landing_renders_moa_wordmark_and_sections() {
        let html = render_public_landing(&DesignPrefs::default());
        assert!(html.contains("moa-wordmark"));
        assert!(html.contains("우리 회사의 일과 자료를 한곳에 모아."));
        assert!(html.contains("landing-hero"));
        assert!(!html.contains("<script>"));
    }

    #[test]
    fn login_form_follows_moa_split_and_autofill_rules() {
        let html = render_login_page(&DesignPrefs::default(), Some("/tbox\" onclick=\"alert(1)"));
        assert!(html.contains("login__brand"));
        assert!(html.contains("login__pane"));
        assert!(html.contains(r#"autocomplete="username webauthn""#));
        assert!(html.contains(r#"autocomplete="current-password""#));
        assert!(html.contains(r#"id="otp-field""#));
        assert!(!html.contains(r#"onclick="alert(1)"#));
    }

    #[test]
    fn settings_page_contains_qr_enrollment_elements_without_inline_scripts() {
        let user = PageUser {
            username: "admin01".to_string(),
            display_name: Some("관리자".to_string()),
            role: "Admin".to_string(),
            mfa_enabled: false,
            high_contrast: false,
            can_admin: true,
        };
        let html = render_settings_page(&DesignPrefs::default(), &user);
        assert!(html.contains(r#"id="mfa-qr-img""#));
        assert!(html.contains(r#"autocomplete="one-time-code""#));
        assert!(html.contains("moa-modern.js?v=m2-3"));
        assert!(!html.contains("<script>"));
        assert!(!html.contains("style=\""));
    }

    #[test]
    fn files_page_renders_workspace_and_dialogs_without_inline_code() {
        let user = PageUser {
            username: "admin01".to_string(),
            display_name: Some("관리자".to_string()),
            role: "Admin".to_string(),
            mfa_enabled: true,
            high_contrast: false,
            can_admin: true,
        };
        let html = render_files_page(&DesignPrefs::default(), &user, true);
        assert!(html.contains(r#"class="workspace""#));
        assert!(html.contains(r#"id="upload-dialog""#));
        assert!(html.contains(r#"id="preview-dialog""#));
        assert!(html.contains(r#"id="share-dialog""#));
        assert!(html.contains("moa-modern.js?v=m2-3"));
        assert!(!html.contains("<script>"));
        assert!(!html.contains("style=\""));
    }

    #[test]
    fn footer_links_reflect_signed_in_state() {
        let public_html = render_public_landing(&DesignPrefs::default());
        let public_footer = public_html.split("<footer ").nth(1).unwrap_or("");
        assert!(public_footer.contains("moa-footer--quiet"));
        assert!(public_footer.contains(r##"href="/tbox/api/health">서비스 상태"##));
        assert!(!public_footer.contains(r##"href="/tbox/login""##));

        let user = PageUser {
            username: "admin01".to_string(),
            display_name: Some("관리자".to_string()),
            role: "Admin".to_string(),
            mfa_enabled: true,
            high_contrast: false,
            can_admin: true,
        };
        let signed_html = render_authenticated_home(&DesignPrefs::default(), &user, 1, 0);
        let signed_footer = signed_html.split("<footer ").nth(1).unwrap_or("");
        assert!(signed_footer.contains("moa-footer--quiet"));
        assert!(signed_footer.contains("모아 사내 워크스페이스"));
        assert!(!signed_footer.contains("moa-logo"));
        assert!(!signed_footer.contains("우리 회사의 일과 자료를 한곳에 모아."));
        assert!(!signed_footer.contains("모아 홈"));
        assert!(!signed_footer.contains("자료실"));
        assert!(!signed_footer.contains(r##"href="/tbox/login""##));
    }
}
