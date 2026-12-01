/// Escapes HTML special characters (`&`, `<`, `>`, `"`, `'`) to prevent XSS.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub const ASSET_VERSION: &str = "m0-1";

/// Renders the shared Modern Web Guidance SSR HTML shell.
/// - Zero inline `<script>`, `style="..."`, or `on*` event attributes (strict CSP compatible).
/// - Semantic landmarks (`<header>`, `<nav>`, `<main>`, `<footer>`) and skip-link.
pub fn render_shell(title: &str, page_key: &str, body_html: &str) -> String {
    let escaped_title = escape_html(title);
    let escaped_key = escape_html(page_key);
    format!(
        r##"<!DOCTYPE html>
<html lang="ko">
<head>
  <meta charset="utf-8">
  <meta name="viewport" content="width=device-width, initial-scale=1">
  <meta name="color-scheme" content="light dark">
  <title>{escaped_title} — MOA</title>
  <link rel="stylesheet" href="/tbox/assets/moa-modern.css?v={ASSET_VERSION}">
  <script type="module" src="/tbox/assets/moa-modern.js?v={ASSET_VERSION}"></script>
</head>
<body data-page="{escaped_key}">
  <a class="skip-link" href="#main-content">본문으로 건너뛰기</a>
  <header class="moa-header">
    <div class="moa-container moa-header__inner">
      <a class="moa-brand" href="/">MOA</a>
      <nav class="moa-nav" aria-label="주요 이동">
        <a href="/">홈</a>
        <a href="/tbox/login">로그인</a>
      </nav>
    </div>
  </header>
  <main id="main-content" class="moa-container moa-main" tabindex="-1">
    {body_html}
  </main>
  <footer class="moa-footer">
    <div class="moa-container moa-footer__inner">
      <span>MOA · Rust Edition (M0)</span>
    </div>
  </footer>
</body>
</html>
"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_all_dangerous_html_characters() {
        let raw = r#"<script>alert("xss" & 'test')</script>"#;
        let escaped = escape_html(raw);
        assert_eq!(
            escaped,
            "&lt;script&gt;alert(&quot;xss&quot; &amp; &#39;test&#39;)&lt;/script&gt;"
        );
    }

    #[test]
    fn shell_contains_landmarks_and_no_inline_scripts_or_styles() {
        let html = render_shell("테스트 <제목>", "launcher", "<p>본문</p>");
        assert!(html.contains(r##"<a class="skip-link" href="#main-content">"##));
        assert!(html.contains("<header"));
        assert!(html.contains("<nav"));
        assert!(html.contains(r#"<main id="main-content""#));
        assert!(html.contains("<footer"));
        assert!(html.contains("테스트 &lt;제목&gt;"));
        assert!(!html.contains("style=\""));
        assert!(!html.contains("onclick="));
        assert!(!html.contains("<script>"));
    }
}
