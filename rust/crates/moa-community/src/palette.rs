use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::doc::{is_palette_name, schema};

/// Maximum number of active custom palette rows (`Palette::MAX_LIVE`).
pub const MAX_LIVE: usize = 12;

/// Light/dark canvas background colors from `public/assets/app.css` (`Palette::LIGHT_BG`, `Palette::DARK_BG`).
pub const LIGHT_BG: &str = "#ffffff";
pub const DARK_BG: &str = "#09090b";

/// Blend weights (percentage of registered color, `Palette::LIGHT_WEIGHT`, `Palette::DARK_WEIGHT`).
pub const LIGHT_WEIGHT: u32 = 12;
pub const DARK_WEIGHT: u32 = 24;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaletteRow {
    pub name: String,
    pub light: String,
    pub dark: String,
}

/// Reserved palette names (9 built-in doc schema colors + `none`).
pub fn reserved() -> Vec<String> {
    let mut out: Vec<String> = schema().colors.clone();
    out.push("none".to_string());
    out
}

/// Validates a palette name without normalizing it (`bad_name`, `reserved`, or `None`).
pub fn name_problem(name: &str) -> Option<&'static str> {
    if !is_palette_name(name) {
        return Some("bad_name");
    }
    if reserved().iter().any(|r| r == name) {
        return Some("reserved");
    }
    None
}

/// Normalizes a color input (`trim` + `lowercase`) if it matches `#rrggbb`, otherwise `None`.
pub fn norm_color(value: &str) -> Option<String> {
    let c = value.trim().to_ascii_lowercase();
    if is_color(&c) {
        Some(c)
    } else {
        None
    }
}

/// Returns true iff `value` is `#` followed by 6 lowercase hex digits.
pub fn is_color(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 7
        && bytes[0] == b'#'
        && bytes[1..]
            .iter()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Checks whether a palette row has a valid non-reserved name and valid lowercase `#rrggbb` light/dark colors.
pub fn row_ok(row: &PaletteRow) -> bool {
    name_problem(&row.name).is_none() && is_color(&row.light) && is_color(&row.dark)
}

/// Linearly interpolates two `#rrggbb` sRGB colors per channel with integer rounding:
/// `(color * weight + base * (100 - weight) + 50) / 100`.
pub fn tint(color: &str, base: &str, weight: u32) -> Result<String, &'static str> {
    if !is_color(color) || !is_color(base) || weight > 100 {
        return Err("팔레트 색 섞기 — 모양 밖 값");
    }
    let mut out = String::with_capacity(7);
    out.push('#');
    for i in (1..=5).step_by(2) {
        let c = u32::from_str_radix(&color[i..i + 2], 16)
            .map_err(|_| "팔레트 색 섞기 — 모양 밖 값")?;
        let b = u32::from_str_radix(&base[i..i + 2], 16)
            .map_err(|_| "팔레트 색 섞기 — 모양 밖 값")?;
        let mixed = (c * weight + b * (100 - weight) + 50) / 100;
        out.push_str(&format!("{mixed:02x}"));
    }
    Ok(out)
}

/// Light background tint (`12%` color + `88%` `#ffffff`).
pub fn bg_light(light: &str) -> Result<String, &'static str> {
    tint(light, LIGHT_BG, LIGHT_WEIGHT)
}

/// Dark background tint (`24%` color + `76%` `#09090b`).
pub fn bg_dark(dark: &str) -> Result<String, &'static str> {
    tint(dark, DARK_BG, DARK_WEIGHT)
}

/// Returns palette rows sorted by byte order of `name`.
pub fn sorted(rows: &[PaletteRow]) -> Vec<PaletteRow> {
    let mut out = rows.to_vec();
    out.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    out
}

/// Computes the 12-char SHA-256 hex version digest of sorted `name|light|dark` lines.
pub fn version(rows: &[PaletteRow]) -> String {
    let lines: Vec<String> = sorted(rows)
        .into_iter()
        .map(|r| format!("{}|{}|{}", r.name, r.light, r.dark))
        .collect();
    let mut hasher = Sha256::new();
    hasher.update(lines.join("\n").as_bytes());
    let digest = hex::encode(hasher.finalize());
    digest[..12].to_string()
}

/// Returns true iff `v` is 12 lowercase hex characters.
pub fn is_version(v: &str) -> bool {
    v.len() == 12
        && v.bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Generates the full `:root` + dark-mode + `.pal-*` CSS stylesheet matching `Palette::css()`.
pub fn css(rows: &[PaletteRow], ver: &str) -> Result<String, &'static str> {
    if !is_version(ver) {
        return Err("팔레트 버전 — 모양 밖 값");
    }
    let mut out = format!("/* qaredi palette v{ver} */\n");
    let mut light = Vec::new();
    let mut dark = Vec::new();
    let mut rules = String::new();

    for r in sorted(rows) {
        if !row_ok(&r) {
            continue;
        }
        let n = &r.name;
        let l_bg = bg_light(&r.light)?;
        let d_bg = bg_dark(&r.dark)?;
        light.push(format!("--pal-{n}:{};--pal-{n}-bg:{l_bg}", r.light));
        dark.push(format!("--pal-{n}:{};--pal-{n}-bg:{d_bg}", r.dark));
        rules.push_str(&format!(
            ".pal-{n}{{color:var(--pal-{n})}}.pal-{n}-bg{{background:var(--pal-{n}-bg)}}"
        ));
    }

    if light.is_empty() {
        return Ok(out);
    }

    let d = dark.join(";");
    out.push_str(&format!(":root{{{}}}\n", light.join(";")));
    out.push_str(&format!(":root[data-theme=\"dark\"]{{{d}}}\n"));
    out.push_str(&format!(
        "@media (prefers-color-scheme: dark){{:root:not([data-theme=\"light\"]){{{d}}}}}\n"
    ));
    out.push_str(&rules);
    out.push('\n');
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_names_and_colors() {
        assert_eq!(name_problem("brand"), None);
        assert_eq!(name_problem("red"), Some("reserved"));
        assert_eq!(name_problem("none"), Some("reserved"));
        assert_eq!(name_problem("x-bg"), Some("bad_name"));
        assert_eq!(name_problem("Brand"), Some("bad_name"));
        assert_eq!(name_problem(""), Some("bad_name"));

        assert_eq!(norm_color("  #0055AA "), Some("#0055aa".to_string()));
        assert_eq!(norm_color("#05a"), None);
        assert_eq!(norm_color("blue"), None);
        assert_eq!(norm_color("0055aa"), None);
        assert!(!is_color("#0055AA"));
        assert!(is_color("#0055aa"));
    }

    #[test]
    fn tint_and_bg_match_integer_formula() {
        // #000000 mixed 12% with #ffffff: (0*12 + 255*88 + 50) / 100 = 22490 / 100 = 224 = 0xe0
        assert_eq!(bg_light("#000000").unwrap(), "#e0e0e0");
        // #ffffff mixed 24% with #09090b:
        // R/G: (255*24 + 9*76 + 50)/100 = (6120 + 684 + 50)/100 = 6854/100 = 68 = 0x44
        // B:   (255*24 + 11*76 + 50)/100 = (6120 + 836 + 50)/100 = 7006/100 = 70 = 0x46
        assert_eq!(bg_dark("#ffffff").unwrap(), "#444446");
        assert!(tint("#fff", LIGHT_BG, 12).is_err());
        assert!(tint("#ffffff", LIGHT_BG, 101).is_err());
    }

    #[test]
    fn empty_and_populated_version_and_css() {
        assert_eq!(version(&[]), "e3b0c44298fc");
        let empty_css = css(&[], "e3b0c44298fc").unwrap();
        assert_eq!(empty_css, "/* qaredi palette ve3b0c44298fc */\n");

        let rows = vec![
            PaletteRow {
                name: "zeta".to_string(),
                light: "#112233".to_string(),
                dark: "#445566".to_string(),
            },
            PaletteRow {
                name: "alpha".to_string(),
                light: "#0055aa".to_string(),
                dark: "#66aaff".to_string(),
            },
            PaletteRow {
                name: "red".to_string(), // reserved -> skipped in css()
                light: "#ff0000".to_string(),
                dark: "#ff0000".to_string(),
            },
        ];
        let v = version(&rows[..2]);
        assert!(is_version(&v));
        let rendered = css(&rows, &v).unwrap();
        assert!(rendered.contains(":root{--pal-alpha:#0055aa;--pal-alpha-bg:"));
        assert!(rendered.contains(":root[data-theme=\"dark\"]{--pal-alpha:#66aaff;--pal-alpha-bg:"));
        assert!(rendered.contains("@media (prefers-color-scheme: dark){:root:not([data-theme=\"light\"]){"));
        assert!(rendered.contains(".pal-alpha{color:var(--pal-alpha)}.pal-alpha-bg{background:var(--pal-alpha-bg)}"));
        assert!(!rendered.contains("--pal-red"));
        assert!(css(&rows, "bad").is_err());
    }
}
