pub const ASSET_VERSION: &str = "m2-2";

/// Shared visual preferences read from allowlisted cookies (`Design.php` compatible).
#[derive(Debug, Clone)]
pub struct DesignPrefs {
    pub design: String,
    pub theme: Option<String>,
    pub wordmark: String,
    pub motion: String,
    pub high_contrast: bool,
}

impl Default for DesignPrefs {
    fn default() -> Self {
        Self {
            design: "moa".to_string(),
            theme: None,
            wordmark: "d".to_string(),
            motion: "auto".to_string(),
            high_contrast: false,
        }
    }
}

impl DesignPrefs {
    pub fn from_raw(
        design: Option<&str>,
        theme: Option<&str>,
        wordmark: Option<&str>,
        motion: Option<&str>,
        high_contrast: bool,
    ) -> Self {
        let d = match design {
            Some(v @ ("moa" | "claude" | "astra" | "aurora" | "bloom" | "nova")) => v,
            _ => "moa",
        };
        let t = match theme {
            Some(v @ ("light" | "dark")) => Some(v.to_string()),
            _ => None,
        };
        let w = match wordmark {
            Some(v @ ("d" | "a" | "b" | "c")) => v,
            _ => "d",
        };
        let m = match motion {
            Some("reduce") => "reduce",
            _ => "auto",
        };
        Self {
            design: d.to_string(),
            theme: t,
            wordmark: w.to_string(),
            motion: m.to_string(),
            high_contrast,
        }
    }

    pub fn html_attrs(&self) -> String {
        let mut s = format!(
            r#" data-design="{}" data-motion="{}" data-wordmark="{}""#,
            escape_html(&self.design),
            escape_html(&self.motion),
            escape_html(&self.wordmark),
        );
        if let Some(ref theme) = self.theme {
            s.push_str(&format!(r#" data-theme="{}""#, escape_html(theme)));
        }
        if self.high_contrast {
            s.push_str(r#" data-contrast="high""#);
        }
        s
    }
}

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

/// Renders the `모아.` wordmark matching `src/views/moa_wordmark.php`.
pub fn render_wordmark(with_logo: bool, with_label: bool) -> String {
    let logo = if with_logo {
        r#"<span class="moa-symbol" aria-hidden="true">m<span class="moa-symbol__dot">.</span></span>"#
    } else {
        ""
    };
    let aria = if with_label {
        r#" role="img" aria-label="모아""#
    } else {
        r#" aria-hidden="true""#
    };
    format!(
        r##"{logo}<span class="moa-wordmark"{aria}><span class="moa-wordmark__mo">모</span><span class="moa-wordmark__a">아</span><span class="moa-wordmark__dot" aria-hidden="true">.</span></span>"##
    )
}

pub fn render_moa_footer(signed_in: bool) -> String {
    let wm = render_wordmark(false, true);
    let links = if signed_in {
        r##"<a href="/">모아 홈</a> · <a href="/tbox/">자료실</a> · <a href="/tbox/settings">내 계정</a> · <a href="/tbox/api/health">서비스 상태</a>"##
    } else {
        r##"<a href="/tbox/api/health">서비스 상태</a> · <a href="/tbox/login">로그인</a>"##
    };
    format!(
        r##"<footer class="moa-footer"><a class="moa-logo" href="/">{wm}<span>moa</span></a><p>우리 회사의 일과 자료를 한곳에 모아.</p><p class="legal-links">{links}</p></footer>"##
    )
}

/// Renders an HTML document using official MOA assets (`app.css`, `design.css`, `moa.css`)
/// layered with Modern Web Guidance progressive enhancements (`rust/moa-modern.css|js`).
/// Zero inline `<script>`, `style="..."`, or `on*` event attributes.
pub fn render_moa_document(
    title: &str,
    prefs: &DesignPrefs,
    body_attrs: &str,
    body_html: &str,
) -> String {
    let escaped_title = escape_html(title);
    let html_attrs = prefs.html_attrs();
    format!(
        r##"<!doctype html>
<html lang="ko"{html_attrs}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<meta name="color-scheme" content="light dark">
<meta name="description" content="우리 회사의 일과 자료를 한곳에 모아. 오늘 할 일 · 팀 파일 · 회의록 · 동료와 한마디를 계정 하나로.">
<title>{escaped_title}</title>
<link rel="icon" type="image/svg+xml" href="/tbox/assets/moa-favicon.svg?v={ASSET_VERSION}">
<link rel="stylesheet" href="/tbox/assets/app.css?v={ASSET_VERSION}">
<link rel="stylesheet" href="/tbox/assets/design.css?v={ASSET_VERSION}">
<link rel="stylesheet" href="/tbox/assets/moa.css?v={ASSET_VERSION}">
<link rel="stylesheet" href="/tbox/assets/rust/moa-modern.css?v={ASSET_VERSION}">
<script type="module" src="/tbox/assets/rust/moa-modern.js?v={ASSET_VERSION}"></script>
</head>
<body{body_attrs}>
{body_html}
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
    fn design_prefs_allowlists_cookies() {
        let prefs = DesignPrefs::from_raw(Some("evil\" onclick="), Some("dark"), Some("c"), Some("reduce"), true);
        assert_eq!(prefs.design, "moa");
        assert_eq!(prefs.theme.as_deref(), Some("dark"));
        assert_eq!(prefs.wordmark, "c");
        assert_eq!(prefs.motion, "reduce");
        assert!(prefs.high_contrast);
    }

    #[test]
    fn document_contains_moa_css_and_no_inline_scripts_or_styles() {
        let html = render_moa_document("테스트 <제목>", &DesignPrefs::default(), r#" class="moa-site""#, "<p>본문</p>");
        assert!(html.contains("/tbox/assets/moa.css"));
        assert!(html.contains("/tbox/assets/rust/moa-modern.js"));
        assert!(html.contains(r#"data-design="moa""#));
        assert!(html.contains("테스트 &lt;제목&gt;"));
        assert!(!html.contains("style=\""));
        assert!(!html.contains("onclick="));
        assert!(!html.contains("<script>"));
    }
}
