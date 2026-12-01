use crate::html::{escape_html, render_shell};

/// Public launcher landing page (`GET /`).
/// Never reads session cookies or emits user-private data before authentication.
pub fn render_launcher_page(app_url: &str, version: &str) -> String {
    let safe_url = escape_html(app_url);
    let safe_ver = escape_html(version);
    let body = format!(
        r#"<section class="moa-hero" aria-labelledby="hero-title">
  <p class="moa-badge">Rust + Modern Web Guidance</p>
  <h1 id="hero-title">모아 (MOA)</h1>
  <p class="moa-lead">업무와 자료실과 이야기를 하나의 로그인으로 안전하게 연결합니다.</p>
  <div class="moa-actions">
    <a class="moa-btn moa-btn--primary" href="/tbox/login">로그인하여 시작하기</a>
    <a class="moa-btn moa-btn--secondary" href="/tbox/api/health">서비스 상태 확인</a>
  </div>
</section>
<section class="moa-grid" aria-label="서비스 구성">
  <article class="moa-card">
    <h2>자료실 (t-box)</h2>
    <p>역할·등급 기반 파일 공유, 민감정보 검출, 스트리밍 업로드·미리보기 (M2 예정).</p>
  </article>
  <article class="moa-card">
    <h2>업무 · 문서 · 이야기</h2>
    <p>SSR 우선 초기 화면과 편집 시 지연 로딩으로 빠른 응답과 안정적인 레이아웃을 제공합니다 (M3 예정).</p>
  </article>
  <article class="moa-card">
    <h2>회의 그림판</h2>
    <p>Rust 내장 WebSocket 중계기로 300ms 이하 실시간 협업을 목표로 구축 중입니다 (M4 예정).</p>
  </article>
</section>
<p class="moa-meta">서비스 주소: <code>{safe_url}</code> · 코어 버전: <code>{safe_ver}</code></p>"#
    );
    render_shell("모아 (MOA)", "launcher", &body)
}

/// Accessible, IME-safe login page (`GET /tbox/login`).
/// Follows Modern Web Guidance Forms rules (`autocomplete`, `<label for>`, `aria-describedby`, native validation).
pub fn render_login_page(next_path: Option<&str>) -> String {
    let next_val = escape_html(next_path.unwrap_or("/"));
    let body = format!(
        r#"<section class="moa-auth-card" aria-labelledby="login-title">
  <h1 id="login-title">모아 로그인</h1>
  <p class="moa-muted">계정 아이디와 비밀번호를 입력해 주세요.</p>
  <div id="form-status" class="moa-alert" role="status" aria-live="polite" hidden></div>
  <form id="login-form" class="moa-form" method="post" action="/tbox/api/login" data-moa-form="login">
    <input type="hidden" name="next" value="{next_val}">
    <div class="moa-field">
      <label for="username">아이디</label>
      <input
        id="username"
        name="username"
        type="text"
        required
        minlength="3"
        maxlength="64"
        pattern="[a-z0-9_.-]+"
        autocomplete="username"
        autocapitalize="none"
        spellcheck="false"
        aria-describedby="username-hint username-error"
      >
      <p id="username-hint" class="moa-hint">영문 소문자, 숫자, 밑줄(_), 점(.), 하이픈(-) 3~64자</p>
      <p id="username-error" class="moa-error" aria-live="polite"></p>
    </div>
    <div class="moa-field">
      <label for="password">비밀번호</label>
      <input
        id="password"
        name="password"
        type="password"
        required
        minlength="10"
        autocomplete="current-password"
        aria-describedby="password-error"
      >
      <p id="password-error" class="moa-error" aria-live="polite"></p>
    </div>
    <div class="moa-actions">
      <button class="moa-btn moa-btn--primary" type="submit">로그인</button>
    </div>
  </form>
</section>"#
    );
    render_shell("로그인", "login", &body)
}

pub fn render_not_found_page() -> String {
    let body = r#"<section class="moa-card" aria-labelledby="not-found-title">
  <h1 id="not-found-title">찾을 수 없습니다</h1>
  <p class="moa-muted">요청하신 주소가 없거나 이동되었습니다.</p>
  <div class="moa-actions">
    <a class="moa-btn moa-btn--secondary" href="/">홈으로 돌아가기</a>
  </div>
</section>"#;
    render_shell("찾을 수 없습니다", "not-found", body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn login_form_follows_autofill_and_accessibility_rules() {
        let html = render_login_page(Some("/tbox\" onclick=\"alert(1)"));
        assert!(html.contains(r#"autocomplete="username""#));
        assert!(html.contains(r#"autocomplete="current-password""#));
        assert!(html.contains(r#"<label for="username">"#));
        assert!(html.contains(r#"<label for="password">"#));
        assert!(html.contains(r#"aria-live="polite""#));
        assert!(!html.contains(r#"onclick="alert(1)"#));
    }
}
