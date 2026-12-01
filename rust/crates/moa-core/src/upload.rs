use crate::AppError;

pub const MAX_UPLOAD_BYTES: u64 = 104_857_600;
pub const MAX_DAILY_QUOTA_BYTES: i64 = 2 * 1024 * 1024 * 1024;
pub const SAMPLE_WINDOW_BYTES: usize = 65_536;

pub const ALLOWED_EXT: &[&str] = &[
    "pdf", "docx", "xlsx", "pptx", "hwp", "hwpx", "txt", "csv", "md", "png", "jpg", "jpeg", "gif",
    "zip", "wav", "mp3", "m4a", "ogg",
];

pub const BLOCKED_EXT: &[&str] = &[
    "php", "phtml", "phar", "php3", "php4", "php5", "php7", "php8", "phps", "html", "htm",
    "xhtml", "shtml", "svg", "js", "mjs", "jsp", "jspx", "asp", "aspx", "exe", "sh", "bash",
    "bat", "cmd", "com", "dll", "so", "msi", "scr", "pif", "vbs", "ps1", "py", "pl", "rb", "cgi",
    "htaccess",
];

/// Normalizes a client-supplied filename and validates allowlisted extension + blocked double extensions.
pub fn sanitize_original_name(raw: &str) -> Result<(String, String), AppError> {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if base.is_empty() || base.chars().count() > 255 || base.chars().any(char::is_control) {
        return Err(AppError::BadRequest("파일 이름이 올바르지 않습니다".to_string()));
    }
    if base == "." || base == ".." {
        return Err(AppError::BadRequest("파일 이름이 올바르지 않습니다".to_string()));
    }

    let segments: Vec<&str> = base.split('.').collect();
    if segments.len() < 2 {
        return Err(AppError::BadRequest("허용되지 않는 파일 형식입니다".to_string()));
    }

    let ext = segments.last().unwrap_or(&"").to_ascii_lowercase();
    if !ALLOWED_EXT.contains(&ext.as_str()) {
        return Err(AppError::BadRequest("허용되지 않는 파일 형식입니다".to_string()));
    }

    // Reject hidden executable/script markers embedded in earlier filename segments.
    for seg in &segments[..segments.len() - 1] {
        let low = seg.to_ascii_lowercase();
        if !low.is_empty() && BLOCKED_EXT.contains(&low.as_str()) {
            return Err(AppError::BadRequest("허용되지 않는 이중 확장자입니다".to_string()));
        }
    }

    Ok((base.to_string(), ext))
}

/// Validates file content bytes against extension expectations (fail closed, ignores client MIME).
pub fn verify_magic_and_mime(
    ext: &str,
    head: &[u8],
    tail: &[u8],
) -> Result<&'static str, AppError> {
    if head.is_empty() {
        return Err(AppError::BadRequest("빈 파일은 업로드할 수 없습니다".to_string()));
    }

    match ext {
        "pdf" => {
            if !head.starts_with(b"%PDF-") {
                return Err(AppError::BadRequest("PDF 파일 형식이 일치하지 않습니다".to_string()));
            }
            if contains_pdf_active_content(head) || contains_pdf_active_content(tail) {
                return Err(AppError::BadRequest(
                    "능동 스크립트가 포함된 PDF는 업로드할 수 없습니다".to_string(),
                ));
            }
            Ok("application/pdf")
        }
        "png" => {
            if head.starts_with(b"\x89PNG\r\n\x1a\n") {
                Ok("image/png")
            } else {
                Err(AppError::BadRequest("PNG 파일 형식이 일치하지 않습니다".to_string()))
            }
        }
        "jpg" | "jpeg" => {
            if head.starts_with(b"\xff\xd8\xff") {
                Ok("image/jpeg")
            } else {
                Err(AppError::BadRequest("JPEG 파일 형식이 일치하지 않습니다".to_string()))
            }
        }
        "gif" => {
            if head.starts_with(b"GIF87a") || head.starts_with(b"GIF89a") {
                Ok("image/gif")
            } else {
                Err(AppError::BadRequest("GIF 파일 형식이 일치하지 않습니다".to_string()))
            }
        }
        "zip" => check_zip_magic(head, "application/zip"),
        "docx" => check_zip_magic(
            head,
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
        "xlsx" => check_zip_magic(
            head,
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
        "pptx" => check_zip_magic(
            head,
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ),
        "hwpx" => check_zip_magic(head, "application/hwp+zip"),
        "hwp" => {
            if head.starts_with(b"\xd0\xcf\x11\xe0\xa1\xb1\x1a\xe1") {
                Ok("application/x-hwp")
            } else {
                Err(AppError::BadRequest("HWP 파일 형식이 일치하지 않습니다".to_string()))
            }
        }
        "wav" => {
            if head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"WAVE" {
                Ok("audio/wav")
            } else {
                Err(AppError::BadRequest("WAV 파일 형식이 일치하지 않습니다".to_string()))
            }
        }
        "mp3" => {
            let is_id3 = head.starts_with(b"ID3");
            let is_frame = head.len() >= 2 && head[0] == 0xff && (head[1] & 0xe0) == 0xe0;
            if is_id3 || is_frame {
                Ok("audio/mpeg")
            } else {
                Err(AppError::BadRequest("MP3 파일 형식이 일치하지 않습니다".to_string()))
            }
        }
        "m4a" => {
            if head.len() >= 8 && &head[4..8] == b"ftyp" {
                Ok("audio/mp4")
            } else {
                Err(AppError::BadRequest("M4A 파일 형식이 일치하지 않습니다".to_string()))
            }
        }
        "ogg" => {
            if head.starts_with(b"OggS") {
                Ok("audio/ogg")
            } else {
                Err(AppError::BadRequest("OGG 파일 형식이 일치하지 않습니다".to_string()))
            }
        }
        "txt" | "csv" | "md" => {
            verify_text_like(head)?;
            Ok(match ext {
                "csv" => "text/csv",
                "md" => "text/markdown",
                _ => "text/plain",
            })
        }
        _ => Err(AppError::BadRequest("허용되지 않는 파일 형식입니다".to_string())),
    }
}

fn check_zip_magic(head: &[u8], mime: &'static str) -> Result<&'static str, AppError> {
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") {
        Ok(mime)
    } else {
        Err(AppError::BadRequest("압축·문서 파일 형식이 일치하지 않습니다".to_string()))
    }
}

fn verify_text_like(head: &[u8]) -> Result<(), AppError> {
    if head.contains(&0) {
        return Err(AppError::BadRequest("바이너리 파일은 텍스트 형식으로 올릴 수 없습니다".to_string()));
    }
    match std::str::from_utf8(head) {
        Ok(_) => {}
        Err(err) if err.error_len().is_none() => {}
        Err(_) => {
            return Err(AppError::BadRequest(
                "UTF-8 텍스트 형식이 올바르지 않습니다".to_string(),
            ));
        }
    }

    let trimmed = String::from_utf8_lossy(head);
    let prefix = trimmed.trim_start().to_ascii_lowercase();
    if head.starts_with(b"\x7fELF")
        || head.starts_with(b"MZ")
        || prefix.starts_with("<?php")
        || prefix.starts_with("<?=")
        || prefix.starts_with("<!doctype html")
        || prefix.starts_with("<html")
        || prefix.starts_with("<script")
        || prefix.starts_with("<svg")
    {
        return Err(AppError::BadRequest(
            "실행 또는 스크립트 형식은 업로드할 수 없습니다".to_string(),
        ));
    }
    Ok(())
}

fn contains_pdf_active_content(buf: &[u8]) -> bool {
    const TOKENS: &[&[u8]] = &[b"/javascript", b"/js", b"/openaction", b"/launch", b"/aa"];
    let lower: Vec<u8> = buf.iter().map(u8::to_ascii_lowercase).collect();
    for tok in TOKENS {
        let mut idx = 0;
        while let Some(pos) = lower[idx..].windows(tok.len()).position(|w| w == *tok) {
            let abs = idx + pos;
            let after = abs + tok.len();
            let boundary_ok = lower
                .get(after)
                .is_none_or(|b| !b.is_ascii_alphanumeric() && *b != b'_');
            if boundary_ok {
                return true;
            }
            idx = abs + 1;
        }
    }
    false
}

/// Maps verified file extension (from DB `files.ext`) to preview kind.
pub fn preview_kind_for_ext(ext: &str) -> &'static str {
    match ext.to_ascii_lowercase().as_str() {
        "png" | "jpg" | "jpeg" | "gif" => "image",
        "pdf" => "pdf",
        "txt" | "md" => "text",
        "csv" => "table",
        "wav" | "mp3" | "m4a" | "ogg" => "audio",
        "zip" => "archive",
        "docx" | "pptx" | "xlsx" | "hwpx" => "office",
        _ => "none",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_rejects_bad_and_double_extensions() {
        assert_eq!(
            sanitize_original_name("dir/report-2026.PDF").unwrap(),
            ("report-2026.PDF".to_string(), "pdf".to_string())
        );
        assert!(sanitize_original_name("shell.php.txt").is_err());
        assert!(sanitize_original_name(".htaccess.txt").is_err());
        assert!(sanitize_original_name("script.js").is_err());
        assert!(sanitize_original_name("noext").is_err());
        assert!(sanitize_original_name("bad\0name.txt").is_err());
    }

    #[test]
    fn magic_verification_catches_spoofing_and_active_pdf() {
        assert_eq!(verify_magic_and_mime("png", b"\x89PNG\r\n\x1a\nxyz", b"").unwrap(), "image/png");
        assert!(verify_magic_and_mime("png", b"<?php echo 1;", b"").is_err());
        assert_eq!(verify_magic_and_mime("pdf", b"%PDF-1.7\n1 0 obj", b"%%EOF").unwrap(), "application/pdf");
        assert!(verify_magic_and_mime("pdf", b"%PDF-1.7\n/OpenAction << /JS (1) >>", b"").is_err());
        assert_eq!(verify_magic_and_mime("txt", b"hello moa", b"").unwrap(), "text/plain");
        assert!(verify_magic_and_mime("txt", b"  <script>alert(1)</script>", b"").is_err());
    }

    #[test]
    fn preview_kind_matches_contract() {
        assert_eq!(preview_kind_for_ext("PNG"), "image");
        assert_eq!(preview_kind_for_ext("pdf"), "pdf");
        assert_eq!(preview_kind_for_ext("md"), "text");
        assert_eq!(preview_kind_for_ext("csv"), "table");
        assert_eq!(preview_kind_for_ext("mp3"), "audio");
        assert_eq!(preview_kind_for_ext("zip"), "archive");
        assert_eq!(preview_kind_for_ext("docx"), "office");
        assert_eq!(preview_kind_for_ext("hwp"), "none");
    }
}
