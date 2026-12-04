use crate::html::{
    escape_html, render_moa_document, render_moa_footer, render_wordmark, DesignPrefs,
};

#[derive(Debug, Clone)]
pub struct PageUser {
    pub id: i64,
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
    let admin_link = if user.can_admin {
        format!(r#"<a href="/tbox/admin"{}>관리자</a>"#, cur("admin"))
    } else {
        String::new()
    };
    format!(
        r##"<header class="moa-nav">
  <a class="moa-logo" href="/">{wm}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a>
  <nav aria-label="주 메뉴">
    <a href="/"{c_home}>모아 홈</a>
    <a href="/community/"{c_work}>업무</a>
    <a href="/tbox/"{c_files}>자료실</a>
    <a href="/community/cafe"{c_cafe}>우리 공간</a>
    <a href="/community/memories"{c_memories}>이야기</a>
    <a href="/tbox/messages"{c_msg}>메신저</a>
    <a href="/tbox/activity"{c_act}>내 활동</a>
    {admin_link}
    <a class="moa-account" href="/tbox/settings"{c_set}>{label} · {role_kr}</a>
    <button type="button" class="btn btn--quiet btn--small" data-moa-theme-toggle aria-label="밝은/어두운 화면 전환">테마</button>
    <button type="button" class="btn btn--quiet" data-moa-logout>로그아웃</button>
  </nav>
</header>"##,
        c_home = cur("home"),
        c_work = cur("work"),
        c_files = cur("files"),
        c_cafe = cur("cafe"),
        c_memories = cur("memories"),
        c_msg = cur("messages"),
        c_act = cur("activity"),
        c_set = cur("settings"),
    )
}

fn render_admin_subnav(active_sub: &str) -> String {
    let cur = |k: &str| if active_sub == k { r#" aria-current="page""# } else { "" };
    format!(
        r##"<nav class="toolbar moa-admin-subnav" aria-label="관리자 메뉴">
  <a class="btn btn--quiet btn--small" href="/tbox/admin"{c_hub}>관리자 허브</a>
  <a class="btn btn--quiet btn--small" href="/tbox/users"{c_users}>계정 관리</a>
  <a class="btn btn--quiet btn--small" href="/tbox/org"{c_org}>조직 · 권한</a>
  <a class="btn btn--quiet btn--small" href="/tbox/admin/permissions"{c_perms}>권한 매트릭스</a>
  <a class="btn btn--quiet btn--small" href="/tbox/audit"{c_audit}>감사 로그</a>
</nav>"##,
        c_hub = cur("hub"),
        c_users = cur("users"),
        c_org = cur("org"),
        c_perms = cur("permissions"),
        c_audit = cur("audit"),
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
        r##"<a class="moa-service-card" data-service="spaces" href="/tbox/admin">
  <span class="moa-service-label">관리자 · 운영</span>
  <h3>관리자 페이지</h3>
  <p>계정 관리 · 조직·권한 · 매트릭스 편집<br>감사 로그를 관리합니다.</p>
  <span class="moa-service-go">관리자 열기 <b aria-hidden="true">↗</b></span>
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
        <div class="field">
          <label class="field__label" for="login-remember">
            <input id="login-remember" name="remember" type="checkbox" checked>
            <span>로그인 상태 유지 (공용 PC에서는 해제하세요)</span>
          </label>
        </div>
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
pub fn render_settings_page(
    prefs: &DesignPrefs,
    user: &PageUser,
    forced_step: Option<&str>,
) -> String {
    let nav = render_signed_nav(user, "settings");
    let footer = render_moa_footer(true);
    let username = escape_html(&user.username);
    let label = escape_html(&user.person_label());
    let role_kr = escape_html(user.role_korean());
    let forced_banner = match forced_step {
        Some("password_change") => r##"<p id="forced-gate-banner" class="warn" role="status">임시 비밀번호로 로그인했습니다. 다른 기능을 쓰기 전에 먼저 새 비밀번호로 변경하세요.</p>"##,
        Some("mfa_setup") => r##"<p id="forced-gate-banner" class="warn" role="status">2단계 인증 등록이 필요합니다. 인증 앱 QR 코드를 등록하고 확인 코드를 입력한 뒤 다른 기능을 이용할 수 있습니다.</p>"##,
        _ => "",
    };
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
  {forced_banner}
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

/// Admin sudo re-authentication page (`GET /tbox/reauth`), mirroring `src/handlers/reauth_page.php`.
pub fn render_reauth_page(prefs: &DesignPrefs, user: &PageUser, to_key: &str) -> String {
    let nav = render_signed_nav(user, "admin");
    let footer = render_moa_footer(true);
    let safe_to = escape_html(to_key);
    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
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
  </section>
</main>
{footer}"##
    );
    render_moa_document(
        "비밀번호 다시 확인 · 모아",
        prefs,
        r#" class="moa-site" data-page="reauth" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
}

/// Admin hub page (`GET /tbox/admin`), mirroring ported sections of `src/handlers/admin_page.php`.
pub fn render_admin_page(prefs: &DesignPrefs, user: &PageUser) -> String {
    let nav = render_signed_nav(user, "admin");
    let subnav = render_admin_subnav("hub");
    let footer = render_moa_footer(true);
    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">관리자 페이지</h1>
      <p class="page-head__sub">관리 기능의 단일 입구입니다. 각 기능은 아래 카드로 들어갑니다.</p>
    </div>
    <div class="page-head__actions">
      <span id="admin-reauth" class="badge">재인증 확인 중…</span>
    </div>
  </header>
  {subnav}
  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
  <section class="card-grid" aria-label="관리자 기능">
    <a class="card card--link" href="/tbox/users">
      <span class="card__body">
        <strong class="card__title">계정 관리</strong>
        <span class="card__desc">계정 생성·역할 변경·비활성화, 임시 비밀번호 재발급, 2단계 인증 초기화</span>
      </span>
    </a>
    <a class="card card--link" href="/tbox/org">
      <span class="card__body">
        <strong class="card__title">조직 · 권한</strong>
        <span class="card__desc">팀 만들기·이름 변경·구성원 배정·비활성화. 권한 매트릭스 확인</span>
      </span>
    </a>
    <a class="card card--link card--warn" href="/tbox/admin/permissions">
      <span class="card__body">
        <strong class="card__title">권한 매트릭스 편집</strong>
        <span class="card__desc">역할 × 등급 표를 바꿉니다</span>
      </span>
    </a>
    <a class="card card--link" href="/tbox/audit">
      <span class="card__body">
        <strong class="card__title">감사 로그</strong>
        <span class="card__desc">누가·언제·어디서·무엇을·어떻게·왜 — 전체 기록 조회</span>
      </span>
    </a>
  </section>
  <section class="card card--pad">
    <div class="org-matrix__head">
      <div class="panel__head">
        <h2 class="panel__title">공유 링크 전체</h2>
        <p class="panel__sub">지금 살아 있는 공유 링크입니다.</p>
      </div>
    </div>
    <div class="table-wrap">
      <table class="files">
        <thead>
          <tr>
            <th scope="col">파일</th>
            <th scope="col">발급자</th>
            <th scope="col">상태</th>
            <th scope="col">받은 횟수</th>
            <th scope="col">만료</th>
          </tr>
        </thead>
        <tbody id="admin-shares"></tbody>
      </table>
    </div>
    <p id="admin-shares-empty" class="muted" hidden>발급된 공유 링크가 없습니다.</p>
  </section>
</main>
{footer}"##
    );
    render_moa_document(
        "관리자 페이지 · 모아",
        prefs,
        r#" class="moa-site" data-page="admin" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
}

/// Admin users page (`GET /tbox/users`), mirroring `src/handlers/users_page.php`.
pub fn render_users_page(prefs: &DesignPrefs, user: &PageUser) -> String {
    let nav = render_signed_nav(user, "admin");
    let subnav = render_admin_subnav("users");
    let footer = render_moa_footer(true);
    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">계정 관리</h1>
      <p class="page-head__sub">계정 생성 · 이름·역할·팀·만료 변경 · 로그인 아이디 바꾸기 · 임시 비밀번호 재발급 · 2단계 인증 초기화</p>
    </div>
    <div class="page-head__actions">
      <button id="user-create-open" class="btn" type="button" aria-haspopup="dialog" aria-controls="user-create-dialog">계정 만들기</button>
    </div>
  </header>
  {subnav}
  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
  <p class="help">계정은 1인 1개입니다. 역할 변경·비활성화·재활성화에는 사유가 필요하고, 역할·팀을 바꾸면 그 사람은 다시 로그인해야 합니다. 자기 자신의 역할·활성 상태는 바꿀 수 없고, 마지막 활성 관리자는 강등·비활성화되지 않습니다.</p>
  <p class="help">손님 계정은 만료일이 필수입니다. 계정은 지우지 않고 비활성화합니다. 한 계정에 할 일은 그 줄의 「관리」에서 고릅니다.</p>

  <section class="panel">
    <div class="panel__head"><h2 class="panel__title">계정 목록</h2></div>
    <div class="table-wrap">
      <table class="files">
        <thead>
          <tr>
            <th scope="col">id</th>
            <th scope="col">이름 (아이디)</th>
            <th scope="col">역할</th>
            <th scope="col">팀</th>
            <th scope="col">활성</th>
            <th scope="col">만료</th>
            <th scope="col">2단계</th>
            <th scope="col">만든 시각</th>
            <th scope="col">작업</th>
          </tr>
        </thead>
        <tbody id="users-body"></tbody>
      </table>
    </div>
    <p id="users-empty" class="muted" hidden>표시할 계정이 없습니다.</p>
    <div class="table-foot">
      <span id="page-info" class="muted"></span>
      <div class="pager">
        <button id="page-prev" class="btn btn--quiet btn--small" type="button">이전</button>
        <button id="page-next" class="btn btn--quiet btn--small" type="button">다음</button>
      </div>
    </div>
  </section>
</main>

<dialog id="user-create-dialog" class="modal modal--form" aria-labelledby="user-create-title">
  <div class="modal__head">
    <div class="preview__headtext">
      <h2 class="modal__title" id="user-create-title">계정 만들기</h2>
      <div class="modal__meta"><span>손님은 만료일이 필수 · 비밀번호는 본인이 첫 로그인에서 정합니다</span></div>
    </div>
    <button id="user-create-dialog-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
  </div>
  <div class="modal__body">
    <form id="user-create-form" class="form form--grid" autocomplete="off">
      <label class="field" for="u-username">
        <span class="field__label">아이디 (소문자·숫자·_ . -, 3~64자)</span>
        <input id="u-username" type="text" maxlength="64" inputmode="latin" autocapitalize="none" autocorrect="off" spellcheck="false" required>
      </label>
      <label class="field" for="u-name">
        <span class="field__label">이름 (선택 · 40자까지)</span>
        <input id="u-name" type="text" maxlength="40" autocomplete="off" spellcheck="false">
      </label>
      <label class="field" for="u-role">
        <span class="field__label">역할</span>
        <select id="u-role">
          <option value="Employee">Employee</option>
          <option value="Manager">Manager</option>
          <option value="Guest">Guest</option>
          <option value="Admin">Admin</option>
        </select>
      </label>
      <label class="field" for="u-team">
        <span class="field__label">팀 (손님은 비움)</span>
        <select id="u-team"></select>
      </label>
      <label class="field" for="u-expires">
        <span class="field__label">만료일 (손님은 필수)</span>
        <input id="u-expires" type="date">
      </label>
      <label class="field" for="u-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <input id="u-reason" type="text" maxlength="500" required>
      </label>
    </form>
  </div>
  <div class="modal__foot">
    <p id="user-create-msg" class="msg" role="alert" aria-live="polite"></p>
    <button id="user-create-dialog-close" class="btn btn--quiet" type="button">닫기</button>
    <button id="u-submit" class="btn" type="submit" form="user-create-form">만들기</button>
  </div>
</dialog>

<dialog id="user-manage-dialog" class="modal modal--form" aria-labelledby="um-title">
  <div class="modal__head">
    <div class="preview__headtext">
      <h2 class="modal__title" id="um-title">계정 관리</h2>
      <div class="modal__meta"><span id="um-sub"></span></div>
    </div>
    <button id="um-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
  </div>
  <div class="modal__body">
    <div id="user-manage-facts" class="info-grid"></div>
    <p id="um-self" class="help" hidden>내 계정의 이름·아이디·역할·팀·상태는 여기서 바꿀 수 없습니다(다른 관리자가 바꿉니다).</p>
    <div class="card-stack">
      <button class="card card--link" type="button" data-user-action="edit">
        <span class="card__body">
          <strong class="card__title">이름·역할·팀·만료 바꾸기</strong>
          <span class="card__desc">사유가 필요합니다. 역할·팀을 바꾸면 그 사람은 다시 로그인해야 합니다.</span>
        </span>
      </button>
      <button class="card card--link" type="button" data-user-action="username">
        <span class="card__body">
          <strong class="card__title">로그인 아이디 바꾸기</strong>
          <span class="card__desc">사유가 필요합니다. 비밀번호·2단계 인증은 그대로이고, 다음 로그인부터 새 아이디를 씁니다.</span>
        </span>
      </button>
      <button class="card card--link" type="button" data-user-action="password">
        <span class="card__body">
          <strong class="card__title">임시 비밀번호 재발급</strong>
          <span class="card__desc">새 임시 비밀번호를 한 번만 보여 주고, 그 계정의 모든 세션을 끊습니다.</span>
        </span>
      </button>
      <button class="card card--link" type="button" data-user-action="mfa">
        <span class="card__body">
          <strong class="card__title">2단계 인증 초기화</strong>
          <span class="card__desc">인증 앱을 잃었을 때. 다음 로그인에서 2단계 인증을 다시 등록합니다.</span>
        </span>
      </button>
      <button class="card card--link card--warn" type="button" data-user-action="active">
        <span class="card__body">
          <strong class="card__title" id="um-active-title">비활성화</strong>
          <span class="card__desc" id="um-active-desc">그 사람은 바로 로그인할 수 없게 됩니다. 사유가 필요하고, 다시 활성화할 수 있습니다.</span>
        </span>
      </button>
    </div>
  </div>
  <div class="modal__foot">
    <button id="um-close" class="btn btn--quiet" type="button">닫기</button>
  </div>
</dialog>

<dialog id="user-edit" class="modal modal--form" aria-labelledby="ue-title">
  <form id="user-edit-form" class="form" autocomplete="off">
    <div class="modal__head">
      <h2 class="modal__title" id="ue-title">계정 변경</h2>
      <button id="ue-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
    </div>
    <div class="modal__body">
      <label class="field" for="ue-name">
        <span class="field__label">이름 (40자까지 · 비우면 아이디만)</span>
        <input id="ue-name" type="text" maxlength="40" autocomplete="off" spellcheck="false">
      </label>
      <label class="field" for="ue-role">
        <span class="field__label">역할</span>
        <select id="ue-role">
          <option value="Admin">Admin</option>
          <option value="Manager">Manager</option>
          <option value="Employee">Employee</option>
          <option value="Guest">Guest</option>
        </select>
      </label>
      <label class="field" for="ue-team">
        <span class="field__label">팀</span>
        <select id="ue-team"><option value="">— 팀 없음 —</option></select>
      </label>
      <label class="field" for="ue-expires">
        <span class="field__label">만료일 (손님은 필수 · 비우면 그대로)</span>
        <input id="ue-expires" type="date">
      </label>
      <label class="field" for="ue-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <textarea id="ue-reason" rows="3" maxlength="500"></textarea>
      </label>
      <p id="ue-msg" class="msg" role="alert" aria-live="polite"></p>
    </div>
    <div class="modal__foot">
      <button id="ue-cancel" class="btn btn--quiet" type="button">닫기</button>
      <button id="ue-submit" class="btn" type="submit">저장</button>
    </div>
  </form>
</dialog>

<dialog id="user-rename" class="modal modal--form" aria-labelledby="ur-title">
  <form id="user-rename-form" class="form" autocomplete="off">
    <div class="modal__head">
      <h2 class="modal__title" id="ur-title">로그인 아이디 바꾸기</h2>
      <button id="ur-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
    </div>
    <div class="modal__body">
      <p class="muted">그 사람은 다음 로그인부터 새 아이디를 씁니다. 비밀번호·2단계 인증은 그대로입니다.</p>
      <label class="field" for="ur-username">
        <span class="field__label">새 아이디 (소문자·숫자·_ . -, 3~64자)</span>
        <input id="ur-username" type="text" maxlength="64" inputmode="latin" autocomplete="off" autocapitalize="none" autocorrect="off" spellcheck="false">
      </label>
      <label class="field" for="ur-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <textarea id="ur-reason" rows="3" maxlength="500"></textarea>
      </label>
      <p id="ur-msg" class="msg" role="alert" aria-live="polite"></p>
    </div>
    <div class="modal__foot">
      <button id="ur-cancel" class="btn btn--quiet" type="button">닫기</button>
      <button id="ur-submit" class="btn" type="submit">아이디 바꾸기</button>
    </div>
  </form>
</dialog>

<dialog id="reason-dialog" class="modal modal--form" aria-labelledby="rd-title">
  <form id="reason-form" class="form" autocomplete="off">
    <div class="modal__head">
      <h2 class="modal__title" id="rd-title">사유</h2>
      <button id="rd-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
    </div>
    <div class="modal__body">
      <p id="rd-lead" class="muted"></p>
      <label class="field" for="rd-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <textarea id="rd-reason" rows="3" maxlength="500"></textarea>
      </label>
      <p id="rd-msg" class="msg" role="alert" aria-live="polite"></p>
    </div>
    <div class="modal__foot">
      <button id="rd-cancel" class="btn btn--quiet" type="button">닫기</button>
      <button id="rd-submit" class="btn" type="submit">진행하기</button>
    </div>
  </form>
</dialog>

<dialog id="temp-pw-dialog" class="modal modal--form" aria-labelledby="tp-title">
  <div class="modal__head">
    <h2 class="modal__title" id="tp-title">임시 비밀번호 발급됨</h2>
    <button id="tp-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
  </div>
  <div class="modal__body">
    <p id="tp-desc" class="muted">이 임시 비밀번호는 보안상 지금 한 번만 표시됩니다. 72시간 안에 첫 로그인 후 변경해야 합니다.</p>
    <div class="moa-rust-box">
      <code id="tp-value"></code>
      <button id="tp-copy" class="btn btn--quiet btn--small" type="button">복사</button>
    </div>
  </div>
  <div class="modal__foot">
    <button id="tp-close" class="btn" type="button">확인</button>
  </div>
</dialog>
{footer}"##
    );
    render_moa_document(
        "계정 관리 · 모아",
        prefs,
        r#" class="moa-site" data-page="users" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
}

/// Admin organization & permissions viewer page (`GET /tbox/org`), mirroring `src/handlers/org_page.php`.
pub fn render_org_page(prefs: &DesignPrefs, user: &PageUser) -> String {
    let nav = render_signed_nav(user, "admin");
    let subnav = render_admin_subnav("org");
    let footer = render_moa_footer(true);
    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">조직·권한</h1>
      <p class="page-head__sub">팀을 만들고 구성원을 배정합니다. 권한 매트릭스는 확인만 할 수 있습니다.</p>
    </div>
  </header>
  {subnav}
  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
  <p class="help">모든 변경에 사유가 필요합니다. 팀을 바꾸면 그 사람은 다시 로그인해야 합니다.</p>

  <div class="org-layout">
    <section class="panel org-teams">
      <div class="org-teams__head">
        <h2 class="panel__title">팀</h2>
        <button id="org-team-new" class="btn" type="button">팀 만들기</button>
      </div>
      <div id="org-teams" class="card-stack"></div>
      <p id="org-teams-empty" class="muted" hidden>표시할 팀이 없습니다.</p>
      <p class="muted">팀은 지우지 않고 비활성화합니다. 활성 구성원이 0명일 때만 됩니다.</p>
    </section>

    <section class="org-side">
      <div class="card card--pad org-detail">
        <p id="org-detail-none" class="muted">왼쪽에서 팀을 고르면 상세와 구성원이 나옵니다.</p>
        <div id="org-detail" hidden>
          <div class="org-detail__head">
            <div class="org-detail__text">
              <strong id="org-detail-name" class="org-detail__name"></strong>
              <span id="org-detail-badge" class="badge"></span>
              <span id="org-detail-meta" class="muted"></span>
            </div>
            <div class="org-detail__actions">
              <button id="org-rename" class="btn btn--quiet btn--small" type="button">이름 변경</button>
              <button id="org-assign" class="btn btn--quiet btn--small" type="button">구성원 배정</button>
              <button id="org-toggle" class="btn btn--danger btn--small" type="button">비활성화</button>
            </div>
          </div>
          <div class="table-wrap">
            <table class="files">
              <thead>
                <tr>
                  <th scope="col">아이디</th>
                  <th scope="col">역할</th>
                  <th scope="col">상태</th>
                  <th scope="col">배정</th>
                </tr>
              </thead>
              <tbody id="org-members"></tbody>
            </table>
          </div>
          <p id="org-members-empty" class="muted" hidden>이 팀에 배정된 계정이 없습니다.</p>
        </div>
      </div>

      <div class="card card--pad org-matrix">
        <div class="org-matrix__head">
          <div class="panel__head">
            <h2 class="panel__title">권한 매트릭스</h2>
            <p class="panel__sub">역할 × 등급</p>
          </div>
          <span class="badge badge--off">읽기 전용</span>
        </div>
        <div class="matrix-grid">
          <div class="matrix-block">
            <p class="field__label">읽기 (목록 + 받기 + 미리보기)</p>
            <div class="table-wrap">
              <table class="files matrix">
                <thead>
                  <tr>
                    <th scope="col">역할</th>
                    <th scope="col">공개</th>
                    <th scope="col">사내</th>
                    <th scope="col">팀*</th>
                    <th scope="col">관리자</th>
                  </tr>
                </thead>
                <tbody id="org-matrix-read"></tbody>
              </table>
            </div>
          </div>
          <div class="matrix-block">
            <p class="field__label">올리기 — 고를 수 있는 등급</p>
            <div class="table-wrap">
              <table class="files matrix">
                <thead>
                  <tr>
                    <th scope="col">역할</th>
                    <th scope="col">공개</th>
                    <th scope="col">사내</th>
                    <th scope="col">팀*</th>
                    <th scope="col">관리자</th>
                  </tr>
                </thead>
                <tbody id="org-matrix-upload"></tbody>
              </table>
            </div>
          </div>
        </div>
        <ul id="org-matrix-rules" class="notice__list muted"></ul>
        <p class="muted">* 팀 등급은 같은 팀일 때만 적용됩니다 (Admin 은 모든 팀). 바꾸려면 <a href="/tbox/admin/permissions">관리자 페이지 → 권한 매트릭스 편집</a>.</p>
      </div>
    </section>
  </div>
</main>

<dialog id="team-create-dialog" class="modal modal--form" aria-labelledby="tc-title">
  <form id="team-create-form" class="form" autocomplete="off">
    <div class="modal__head">
      <h2 class="modal__title" id="tc-title">팀 만들기</h2>
      <button id="tc-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
    </div>
    <div class="modal__body">
      <label class="field" for="tc-name">
        <span class="field__label">팀 이름 (1~50자)</span>
        <input id="tc-name" type="text" maxlength="50" required>
      </label>
      <label class="field" for="tc-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <input id="tc-reason" type="text" maxlength="500" required>
      </label>
      <p id="tc-msg" class="msg" role="alert" aria-live="polite"></p>
    </div>
    <div class="modal__foot">
      <button id="tc-cancel" class="btn btn--quiet" type="button">닫기</button>
      <button id="tc-submit" class="btn" type="submit">만들기</button>
    </div>
  </form>
</dialog>

<dialog id="team-rename-dialog" class="modal modal--form" aria-labelledby="tr-title">
  <form id="team-rename-form" class="form" autocomplete="off">
    <div class="modal__head">
      <h2 class="modal__title" id="tr-title">팀 이름 변경</h2>
      <button id="tr-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
    </div>
    <div class="modal__body">
      <p id="tr-target" class="muted"></p>
      <label class="field" for="tr-name">
        <span class="field__label">새 이름 (1~50자)</span>
        <input id="tr-name" type="text" maxlength="50" required>
      </label>
      <label class="field" for="tr-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <input id="tr-reason" type="text" maxlength="500" required>
      </label>
      <p id="tr-msg" class="msg" role="alert" aria-live="polite"></p>
    </div>
    <div class="modal__foot">
      <button id="tr-cancel" class="btn btn--quiet" type="button">닫기</button>
      <button id="tr-submit" class="btn" type="submit">바꾸기</button>
    </div>
  </form>
</dialog>

<dialog id="team-assign-dialog" class="modal modal--form" aria-labelledby="ta-title">
  <form id="team-assign-form" class="form" autocomplete="off">
    <div class="modal__head">
      <h2 class="modal__title" id="ta-title">구성원 배정</h2>
      <button id="ta-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
    </div>
    <div class="modal__body">
      <label class="field" for="ta-user">
        <span class="field__label">계정</span>
        <select id="ta-user" required></select>
      </label>
      <label class="field" for="ta-team">
        <span class="field__label">배정할 팀 (활성 팀만)</span>
        <select id="ta-team" required></select>
      </label>
      <label class="field" for="ta-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <input id="ta-reason" type="text" maxlength="500" required>
      </label>
      <p class="muted">팀을 바꾸면 그 사람은 다시 로그인해야 합니다.</p>
      <p id="ta-msg" class="msg" role="alert" aria-live="polite"></p>
    </div>
    <div class="modal__foot">
      <button id="ta-cancel" class="btn btn--quiet" type="button">닫기</button>
      <button id="ta-submit" class="btn" type="submit">배정</button>
    </div>
  </form>
</dialog>

<dialog id="team-active-dialog" class="modal modal--form" aria-labelledby="td-title">
  <form id="team-active-form" class="form" autocomplete="off">
    <div class="modal__head">
      <h2 class="modal__title" id="td-title">팀 비활성화</h2>
      <button id="td-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
    </div>
    <div class="modal__body">
      <p id="td-note" class="muted"></p>
      <label class="field" for="td-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <input id="td-reason" type="text" maxlength="500" required>
      </label>
      <p id="td-msg" class="msg" role="alert" aria-live="polite"></p>
    </div>
    <div class="modal__foot">
      <button id="td-cancel" class="btn btn--quiet" type="button">닫기</button>
      <button id="td-submit" class="btn" type="submit">비활성화</button>
    </div>
  </form>
</dialog>
{footer}"##
    );
    render_moa_document(
        "조직·권한 · 모아",
        prefs,
        r#" class="moa-site" data-page="org" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
}

/// Admin permissions matrix editor (`GET /tbox/admin/permissions`), mirroring `src/handlers/admin_permissions_page.php`.
pub fn render_admin_permissions_page(prefs: &DesignPrefs, user: &PageUser) -> String {
    let nav = render_signed_nav(user, "admin");
    let subnav = render_admin_subnav("permissions");
    let footer = render_moa_footer(true);
    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">권한 매트릭스 편집</h1>
      <p class="page-head__sub">역할 × 등급 표를 바꿉니다. <a href="/tbox/admin">관리자 페이지로 돌아가기</a></p>
    </div>
  </header>
  {subnav}
  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
  <p class="warn">체크 하나로 Guest 가 사내 문서를 볼 수 있게 됩니다. 저장에는 사유와 인증 앱 코드가 필요하고, 이미 로그인해 있는 사람에게도 바로 적용됩니다.</p>

  <section class="card card--pad perm-edit">
    <div class="table-wrap">
      <table class="files perm-table">
        <thead>
          <tr>
            <th scope="col">역할</th>
            <th scope="col">공개 (public)</th>
            <th scope="col">사내 (internal)</th>
            <th scope="col">팀 (team)*</th>
            <th scope="col">관리자 (admin-only)</th>
          </tr>
        </thead>
        <tbody id="perm-table"></tbody>
      </table>
    </div>
    <p class="muted">* 팀 등급의 「읽기」는 <strong>같은 팀일 때</strong>라는 뜻입니다 (Admin 은 모든 팀).</p>
    <ul id="perm-rules" class="notice__list muted"></ul>
    <div class="perm-preview">
      <p class="field__label">변경 미리보기</p>
      <ul id="perm-preview" class="list list--scroll"></ul>
      <p id="perm-preview-empty" class="muted">바꾼 칸이 없습니다. 표에서 체크를 바꾸면 여기에 나옵니다.</p>
    </div>
    <div class="perm-form__actions">
      <button id="perm-apply-open" class="btn" type="button" aria-haspopup="dialog" aria-controls="perm-dialog" disabled>적용</button>
      <button id="perm-reset" class="btn btn--quiet" type="button">되돌리기</button>
    </div>
  </section>
</main>

<dialog id="perm-dialog" class="modal modal--form" aria-labelledby="perm-dialog-title">
  <div class="modal__head">
    <div class="preview__headtext">
      <h2 class="modal__title" id="perm-dialog-title">권한 매트릭스 변경 적용</h2>
      <div class="modal__meta"><span>사유와 인증 앱 코드가 필요합니다. 바로 적용됩니다</span></div>
    </div>
    <button id="perm-dialog-x" class="btn btn--icon" type="button" aria-label="닫기">×</button>
  </div>
  <div class="modal__body">
    <p id="perm-dialog-count" class="muted"></p>
    <form id="perm-form" class="form perm-form" autocomplete="off">
      <label class="field" for="perm-reason">
        <span class="field__label">사유 (필수 · 500자)</span>
        <input id="perm-reason" type="text" maxlength="500" required>
      </label>
      <label class="field" for="perm-otp">
        <span class="field__label">인증 앱의 6자리 코드</span>
        <input id="perm-otp" type="text" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{{6}}" maxlength="6" required>
      </label>
    </form>
  </div>
  <div class="modal__foot">
    <p id="perm-msg" class="msg" role="alert" aria-live="polite"></p>
    <button id="perm-dialog-close" class="btn btn--quiet" type="button">닫기</button>
    <button id="perm-submit" class="btn" type="submit" form="perm-form">적용</button>
  </div>
</dialog>
{footer}"##
    );
    render_moa_document(
        "권한 매트릭스 편집 · 모아",
        prefs,
        r#" class="moa-site" data-page="permissions" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
}

/// Admin 6-axis audit log viewer (`GET /tbox/audit`), mirroring `src/handlers/audit_page.php`.
pub fn render_audit_page(prefs: &DesignPrefs, user: &PageUser) -> String {
    let nav = render_signed_nav(user, "admin");
    let subnav = render_admin_subnav("audit");
    let footer = render_moa_footer(true);
    let body = format!(
        r##"<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{nav}
<main class="moa-container moa-rust-main" id="moa-main" tabindex="-1">
  <header class="page-head">
    <div class="page-head__text">
      <h1 class="page-head__title">감사 로그</h1>
      <p class="page-head__sub">누가 · 언제 · 어디서 · 무엇을 · 어떻게 · 왜 — 여섯 가지로 찾습니다.</p>
    </div>
  </header>
  {subnav}
  <p id="msg" class="msg" role="alert" aria-live="polite"></p>
  <p class="help">ip·기기 정보는 개인정보이며 보안 사고 조사·감사 목적으로만 봅니다.</p>

  <section class="panel">
    <div class="panel__head"><h2 class="panel__title">필터 — 누가 · 언제 · 어디서 · 무엇을 · 어떻게 · 왜</h2></div>
    <form id="audit-filter" class="form form--grid" autocomplete="off">
      <label class="field" for="f-actor">
        <span class="field__label">누가 — 계정명 또는 로그인 회차(12자)</span>
        <input id="f-actor" type="text" maxlength="64" placeholder="admin01 · 3f2a1b0c9d8e">
      </label>
      <label class="field" for="f-from">
        <span class="field__label">언제 — 시작</span>
        <input id="f-from" type="datetime-local">
      </label>
      <label class="field" for="f-to">
        <span class="field__label">언제 — 끝</span>
        <input id="f-to" type="datetime-local">
      </label>
      <label class="field" for="f-ip">
        <span class="field__label">어디서 — IP</span>
        <input id="f-ip" type="text" maxlength="45" placeholder="127.0.0.1">
      </label>
      <label class="field" for="f-target">
        <span class="field__label">무엇을 — 대상 이름(부분 일치)</span>
        <input id="f-target" type="text" maxlength="200">
      </label>
      <label class="field" for="f-level">
        <span class="field__label">무엇을 — 등급</span>
        <select id="f-level">
          <option value="">(전체)</option>
          <option value="public">공개</option>
          <option value="internal">사내</option>
          <option value="team">팀</option>
          <option value="admin-only">관리자</option>
          <option value="private">개인</option>
        </select>
      </label>
      <label class="field" for="f-action">
        <span class="field__label">어떻게 — 행동</span>
        <select id="f-action">
          <option value="">(전체)</option>
          <option value="auth.login">auth.login</option>
          <option value="auth.logout">auth.logout</option>
          <option value="auth.required">auth.required</option>
          <option value="auth.gate">auth.gate</option>
          <option value="auth.reauth">auth.reauth</option>
          <option value="auth.lock">auth.lock</option>
          <option value="auth.password_change">auth.password_change</option>
          <option value="authz.route">authz.route</option>
          <option value="file.upload">file.upload</option>
          <option value="file.download">file.download</option>
          <option value="file.delete">file.delete</option>
          <option value="file.update">file.update</option>
          <option value="file.level_change">file.level_change</option>
          <option value="file.restore">file.restore</option>
          <option value="folder.create">folder.create</option>
          <option value="folder.update">folder.update</option>
          <option value="folder.delete">folder.delete</option>
          <option value="share.create">share.create</option>
          <option value="share.revoke">share.revoke</option>
          <option value="share.download">share.download</option>
          <option value="user.create">user.create</option>
          <option value="user.role_change">user.role_change</option>
          <option value="user.expiry_change">user.expiry_change</option>
          <option value="user.update">user.update</option>
          <option value="user.deactivate">user.deactivate</option>
          <option value="user.activate">user.activate</option>
          <option value="user.password_reset">user.password_reset</option>
          <option value="user.mfa_reset">user.mfa_reset</option>
          <option value="user.mfa_enable">user.mfa_enable</option>
          <option value="user.mfa_disable">user.mfa_disable</option>
          <option value="team.create">team.create</option>
          <option value="team.update">team.update</option>
          <option value="permission.change">permission.change</option>
          <option value="audit.view">audit.view</option>
        </select>
      </label>
      <label class="field" for="f-result">
        <span class="field__label">왜 — 결과</span>
        <select id="f-result">
          <option value="">(전체)</option>
          <option value="allow">허용</option>
          <option value="deny">거부</option>
          <option value="error">오류</option>
        </select>
      </label>
      <label class="field" for="f-reason">
        <span class="field__label">왜 — 거부 사유(reason)</span>
        <input id="f-reason" type="text" maxlength="40" placeholder="team_mismatch">
      </label>
      <label class="field" for="f-granted">
        <span class="field__label">왜 — 허용 근거(granted_by)</span>
        <input id="f-granted" type="text" maxlength="40" placeholder="owner">
      </label>
      <button id="audit-submit" class="btn" type="submit">조회</button>
      <button id="audit-reset" class="btn btn--quiet" type="button">필터 지우기</button>
    </form>
  </section>

  <section class="panel">
    <div class="panel__head"><h2 class="panel__title">기록</h2></div>
    <div class="table-wrap">
      <table class="files">
        <thead>
          <tr>
            <th scope="col">시각</th>
            <th scope="col">누가</th>
            <th scope="col">역할</th>
            <th scope="col">행동</th>
            <th scope="col">대상</th>
            <th scope="col">등급</th>
            <th scope="col">결과</th>
            <th scope="col">사유 / 근거</th>
            <th scope="col">IP</th>
            <th scope="col">요약</th>
            <th scope="col">상세</th>
          </tr>
        </thead>
        <tbody id="audit-body"></tbody>
      </table>
    </div>
    <p id="audit-empty" class="muted" hidden>조건에 맞는 기록이 없습니다.</p>
    <div class="table-foot">
      <span id="page-info" class="muted"></span>
      <div class="pager">
        <button id="page-prev" class="btn btn--quiet btn--small" type="button">이전</button>
        <button id="page-next" class="btn btn--quiet btn--small" type="button">다음</button>
      </div>
    </div>
  </section>
</main>
{footer}"##
    );
    render_moa_document(
        "감사 로그 · 모아",
        prefs,
        r#" class="moa-site" data-page="audit" data-base="/tbox" data-community-base="/community""#,
        &body,
    )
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
        assert!(html.contains(r#"id="login-remember""#));
        assert!(html.contains(r#"name="remember""#));
        assert!(!html.contains(r#"onclick="alert(1)"#));
    }

    #[test]
    fn settings_page_contains_qr_enrollment_elements_without_inline_scripts() {
        let user = PageUser {
            id: 1,
            username: "admin01".to_string(),
            display_name: Some("관리자".to_string()),
            role: "Admin".to_string(),
            mfa_enabled: false,
            high_contrast: false,
            can_admin: true,
        };
        let html = render_settings_page(&DesignPrefs::default(), &user, None);
        assert!(html.contains(r#"id="mfa-qr-img""#));
        assert!(html.contains(r#"autocomplete="one-time-code""#));
        assert!(html.contains("moa-modern.js?v=m3-1"));
        assert!(!html.contains("<script>"));
        assert!(!html.contains("style=\""));

        let forced_html = render_settings_page(&DesignPrefs::default(), &user, Some("password_change"));
        assert!(forced_html.contains(r#"id="forced-gate-banner""#));
    }

    #[test]
    fn files_page_renders_workspace_and_dialogs_without_inline_code() {
        let user = PageUser {
            id: 1,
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
        assert!(html.contains("moa-modern.js?v=m3-1"));
        assert!(!html.contains("<script>"));
        assert!(!html.contains("style=\""));
    }

    #[test]
    fn admin_m3_pages_match_original_ids_and_strict_csp() {
        let admin = PageUser {
            id: 1,
            username: "admin01".to_string(),
            display_name: Some("관리자".to_string()),
            role: "Admin".to_string(),
            mfa_enabled: true,
            high_contrast: false,
            can_admin: true,
        };
        let reauth = render_reauth_page(&DesignPrefs::default(), &admin, "users");
        assert!(reauth.contains(r#"id="reauth-form""#));
        assert!(reauth.contains(r#"data-to="users""#));

        let hub = render_admin_page(&DesignPrefs::default(), &admin);
        assert!(hub.contains(r#"id="admin-shares""#));
        assert!(hub.contains(r#"href="/tbox/users""#));
        assert!(hub.contains(r#"href="/tbox/admin/permissions""#));

        let users = render_users_page(&DesignPrefs::default(), &admin);
        assert!(users.contains(r#"id="user-create-dialog""#));
        assert!(users.contains(r#"id="user-manage-dialog""#));
        assert!(users.contains(r#"id="user-edit""#));
        assert!(users.contains(r#"id="user-rename""#));
        assert!(users.contains(r#"id="reason-dialog""#));

        let org = render_org_page(&DesignPrefs::default(), &admin);
        assert!(org.contains(r#"id="org-teams""#));
        assert!(org.contains(r#"id="org-matrix-read""#));
        assert!(org.contains(r#"id="org-matrix-upload""#));

        let perm = render_admin_permissions_page(&DesignPrefs::default(), &admin);
        assert!(perm.contains(r#"id="perm-table""#));
        assert!(perm.contains(r#"id="perm-dialog""#));
        assert!(perm.contains(r#"id="perm-otp""#));

        let audit = render_audit_page(&DesignPrefs::default(), &admin);
        assert!(audit.contains(r#"id="audit-filter""#));
        assert!(audit.contains(r#"id="audit-body""#));

        for page in [reauth, hub, users, org, perm, audit] {
            assert!(!page.contains("<script>"));
            assert!(!page.contains("style=\""));
            assert!(!page.contains("onclick="));
        }
    }

    #[test]
    fn footer_links_reflect_signed_in_state() {
        let public_html = render_public_landing(&DesignPrefs::default());
        let public_footer = public_html.split("<footer ").nth(1).unwrap_or("");
        assert!(public_footer.contains("moa-footer--quiet"));
        assert!(public_footer.contains(r##"href="/tbox/api/health">서비스 상태"##));
        assert!(!public_footer.contains(r##"href="/tbox/login""##));

        let user = PageUser {
            id: 1,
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
