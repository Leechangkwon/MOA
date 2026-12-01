use std::fmt::Write as _;
use std::path::Path;

use crate::assets::{asset_hash_12, asset_url, load_apps, load_version_changelog};
use crate::html::{escape_html, DesignPrefs};
use crate::pages::PageUser;

pub struct ShellOptions<'a> {
    pub title: &'a str,
    pub active_nav: &'a str,
    pub page_key: &'a str,
    pub msg_top: bool,
    pub help_key: Option<&'a str>,
    pub alerts_pwa: bool,
    pub acting: bool,
    pub real_role: &'a str,
    pub acting_team_name: Option<&'a str>,
    pub sidebar_collapsed: bool,
}

pub fn render_moa_wordmark() -> &'static str {
    r##"<span class="moa-wordmark" role="img" aria-label="모아"><span class="moa-wordmark__mo">모</span><span class="moa-wordmark__a">아</span><span class="moa-wordmark__dot" aria-hidden="true">.</span></span>"##
}

pub fn render_moa_icon(key: &str) -> String {
    match key {
        "apps" => r##"<svg width="20" height="20" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><rect x="3" y="3" width="8" height="8" rx="2.5"/><rect x="13" y="3" width="8" height="8" rx="2.5"/><rect x="3" y="13" width="8" height="8" rx="2.5"/><rect x="13" y="13" width="8" height="8" rx="2.5"/></svg>"##.to_string(),
        "library" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 8V5a2 2 0 0 1 2-2h8l4 4v3M13 3v5h5M3 9h6l2 3h10l-2 8H5a2 2 0 0 1-2-2V9zM7 6h3"/></svg>"##.to_string(),
        "work" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7 3h10a4 4 0 0 1 4 4v10a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V7a4 4 0 0 1 4-4zM8 12l3 3 5-6"/></svg>"##.to_string(),
        "spaces" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 4.5a3 3 0 1 1 0 6 3 3 0 1 1 0-6zM6.5 20v-.5a5.5 5.5 0 0 1 11 0v.5M5.5 7.5a2 2 0 1 1 0 4 2 2 0 1 1 0-4zM2 18.5a3.5 3.5 0 0 1 4.3-3.4M18.5 7.5a2 2 0 1 1 0 4 2 2 0 1 1 0-4zM22 18.5a3.5 3.5 0 0 0-4.3-3.4"/></svg>"##.to_string(),
        "community" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M13 15H8l-5 4V7a3 3 0 0 1 3-3h8a3 3 0 0 1 3 3v5a3 3 0 0 1-3 3zM8 19h7l5 3V11a3 3 0 0 0-1-2M7 8h6M7 11h4"/></svg>"##.to_string(),
        "messages" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H8l-5 3V6a2 2 0 0 1 2-2zM7 9h10M7 13h6"/></svg>"##.to_string(),
        "assistant" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2l2.5 6.5L21 11l-6.5 2.5L12 20l-2.5-6.5L3 11l6.5-2.5L12 2zM20 17v5M17.5 19.5h5"/></svg>"##.to_string(),
        "shield" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2 4 5v6c0 5 3.4 9.4 8 11 4.6-1.6 8-6 8-11V5z"/></svg>"##.to_string(),
        _ => r##"<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="5" height="5" rx="1.2"/><rect x="9.5" y="3" width="5" height="5" rx="1.2"/><rect x="16" y="3" width="5" height="5" rx="1.2"/><rect x="3" y="9.5" width="5" height="5" rx="1.2"/><rect x="9.5" y="9.5" width="5" height="5" rx="1.2"/><rect x="16" y="9.5" width="5" height="5" rx="1.2"/><rect x="3" y="16" width="5" height="5" rx="1.2"/><rect x="9.5" y="16" width="5" height="5" rx="1.2"/><rect x="16" y="16" width="5" height="5" rx="1.2"/></svg>"##.to_string(),
    }
}

pub fn render_icon_templates() -> &'static str {
    r##"<template id="tpl-icon-files"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/></svg></template>
<template id="tpl-icon-settings"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.09a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.09a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.09a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg></template>
<template id="tpl-icon-users"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.87"/><path d="M16 3.13a4 4 0 0 1 0 7.75"/></svg></template>
<template id="tpl-icon-org"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="9" y="2" width="6" height="5" rx="1"/><rect x="2" y="17" width="6" height="5" rx="1"/><rect x="16" y="17" width="6" height="5" rx="1"/><path d="M12 7v5M5 17v-3a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2v3"/></svg></template>
<template id="tpl-icon-lock"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg></template>
<template id="tpl-icon-log"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6M8 13h8M8 17h6"/></svg></template>
<template id="tpl-icon-trash"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6h18M8 6V4a1 1 0 0 1 1-1h6a1 1 0 0 1 1 1v2M19 6l-1 14a2 2 0 0 1-2 2H8a2 2 0 0 1-2-2L5 6"/></svg></template>
<template id="tpl-icon-shield"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2 4 5v6c0 5 3.4 9.4 8 11 4.6-1.6 8-6 8-11V5z"/></svg></template>
<template id="tpl-icon-menu"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h16"/></svg></template>
<template id="tpl-icon-logout"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9"/></svg></template>
<template id="tpl-icon-sun"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41"/></svg></template>
<template id="tpl-icon-moon"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/></svg></template>
<template id="tpl-icon-plus"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg></template>
<template id="tpl-icon-x"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" aria-hidden="true"><path d="m18 6-12 12M6 6l12 12"/></svg></template>
<template id="tpl-icon-link"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg></template>
<template id="tpl-icon-key"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="7.5" cy="15.5" r="4.5"/><path d="m21 2-9.6 9.6M15.5 7.5l3 3L22 7l-3-3"/></svg></template>
<template id="tpl-icon-help"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M9.5 9a2.5 2.5 0 0 1 4.9.8c0 1.6-2.4 2.2-2.4 3.7M12 17.5h.01"/></svg></template>
<template id="tpl-icon-search"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m21 21-4.3-4.3"/></svg></template>
<template id="tpl-icon-chevron"><svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg></template>
<template id="tpl-icon-home"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5.5v-6h-5v6H4a1 1 0 0 1-1-1v-9.5z"/></svg></template>
<template id="tpl-icon-library"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 8V5a2 2 0 0 1 2-2h8l4 4v3M13 3v5h5M3 9h6l2 3h10l-2 8H5a2 2 0 0 1-2-2V9zM7 6h3"/></svg></template>
<template id="tpl-icon-work"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16v11a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7z"/><path d="M9 7V5a2 2 0 0 1 2-2h2a2 2 0 0 1 2 2v2"/></svg></template>
<template id="tpl-icon-spaces"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="9" cy="8" r="3"/><path d="M3 19c0-3 2.5-5 6-5s6 2 6 5"/><circle cx="17" cy="9" r="2.2"/><path d="M16 14.2c2.8.3 5 2 5 4.8"/></svg></template>
<template id="tpl-icon-community"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 6h16v10H8l-4 4V6z"/></svg></template>
<template id="tpl-icon-grid"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="5" height="5" rx="1.2"/><rect x="9.5" y="3" width="5" height="5" rx="1.2"/><rect x="16" y="3" width="5" height="5" rx="1.2"/><rect x="3" y="9.5" width="5" height="5" rx="1.2"/><rect x="9.5" y="9.5" width="5" height="5" rx="1.2"/><rect x="16" y="9.5" width="5" height="5" rx="1.2"/><rect x="3" y="16" width="5" height="5" rx="1.2"/><rect x="9.5" y="16" width="5" height="5" rx="1.2"/><rect x="16" y="16" width="5" height="5" rx="1.2"/></svg></template>
<template id="tpl-icon-bell"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"/></svg></template>
<template id="tpl-icon-messages"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 11.5a8.5 8.5 0 0 1-12.6 7.4L3 20l1.1-5.1A8.5 8.5 0 1 1 21 11.5z"/></svg></template>
<template id="tpl-icon-check"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m5 12 5 5L20 7"/></svg></template>
<template id="tpl-icon-fingerprint"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 10a2 2 0 0 0-2 2c0 1.02-.1 2.51-.26 4"/><path d="M14 13.12c0 2.38 0 6.38-1 8.88"/><path d="M17.29 21.02c.12-.6.43-2.3.5-3.02"/><path d="M2 12a10 10 0 0 1 18-6"/><path d="M2 16h.01"/><path d="M21.8 16c.2-2 .131-5.354 0-6"/><path d="M5 19.5C5.5 18 6 15 6 12a6 6 0 0 1 .34-2"/><path d="M8.65 22c.21-.66.45-1.32.57-2"/><path d="M9 6.8a6 6 0 0 1 9 5.2v2"/></svg></template>"##
}

pub fn render_design_dialog(prefs: &DesignPrefs) -> String {
    let themes = [
        ("moa", "모아", "서비스별 컬러 · 차분한 작업 공간", false),
        ("claude", "Claude", "기존의 차분한 흑백", false),
        ("astra", "Astra", "코발트 블루 · 민트", false),
        ("aurora", "Aurora", "에메랄드 · 골드", false),
        ("bloom", "Bloom", "코랄 · 크림", false),
        ("nova", "Nova", "스펙트럼 · 빛의 궤도", true),
    ];
    let mut theme_buttons = String::new();
    for (id, label, desc, is_sig) in themes {
        let pressed = if prefs.design == id { "true" } else { "false" };
        let tag = if is_sig {
            r##"<span class="q-theme-tag">시그니처</span>"##
        } else {
            ""
        };
        let _ = write!(
            theme_buttons,
            r##"<button type="button" class="q-theme-option" data-design-choice="{id}" aria-pressed="{pressed}"><span class="q-theme-swatch" aria-hidden="true"><span>m.</span><i></i><i></i><i></i></span><span class="q-theme-label"><strong>{label}</strong>{tag}</span><span class="q-theme-desc">{desc}</span></button>"##
        );
    }

    let wordmarks = [
        ("d", "D 보라 + 노란 점 (기본)"),
        ("a", "A 보라 → 파랑"),
        ("b", "B 주황 → 분홍"),
        ("c", "C 두 색 (모 보라 · 아 청록)"),
    ];
    let mut wm_inputs = String::new();
    for (code, label) in wordmarks {
        let checked = if prefs.wordmark == code { " checked" } else { "" };
        let _ = write!(
            wm_inputs,
            r##"<label class="q-wordmark-option"><input type="radio" name="q-wordmark" value="{code}"{checked}><span class="q-wordmark-sample" data-wordmark-preview="{code}"><span class="moa-wordmark" aria-hidden="true"><span class="moa-wordmark__mo">모</span><span class="moa-wordmark__a">아</span><span class="moa-wordmark__dot" aria-hidden="true">.</span></span></span><span>{label}</span></label>"##
        );
    }
    let motion_checked = if prefs.motion == "reduce" { " checked" } else { "" };

    format!(
        r##"<dialog id="q-design-dialog" class="q-design-dialog" aria-labelledby="q-design-title" aria-describedby="q-design-description">
  <div class="q-design-heading">
    <div><p class="q-eyebrow">화면 꾸미기</p><h2 id="q-design-title">나에게 맞는 모아</h2></div>
    <button type="button" class="btn btn--quiet" data-design-close aria-label="테마 선택 닫기">닫기</button>
  </div>
  <p id="q-design-description" class="q-design-description">테마를 눌러 미리 보세요. 기본으로 저장하면 이 브라우저의 모든 화면에 적용됩니다.</p>
  <div class="q-theme-grid" role="group" aria-label="디자인 테마">{theme_buttons}</div>
  <fieldset class="q-wordmark-picker"><legend>모아 글씨 색</legend>{wm_inputs}</fieldset>
  <label class="q-motion-control"><input type="checkbox" id="q-motion-reduce"{motion_checked}> 움직임 줄이기<span>기기의 모션 설정도 따릅니다.</span></label>
  <p class="q-design-status" id="q-design-status" role="status" aria-live="polite"></p>
  <div class="q-design-footer"><span>밝은 화면 · 어두운 화면 모두 지원</span><button type="button" class="btn" id="q-design-save">기본으로 저장</button></div>
</dialog>"##
    )
}

fn help_content(key: &str) -> (&'static str, Vec<(&'static str, Vec<&'static str>)>) {
    match key {
        "files" => (
            "자료실 사용 방법",
            vec![
                (
                    "파일 올리기와 폴더",
                    vec![
                        "역할에 맞는 공개 등급(전체 공개·사내 공유·팀 전용·관리자 전용·개인)을 골라 올립니다.",
                        "개인 파일은 본인만 보고, 접근 요청·권한 주기로 다른 사람과 나눌 수 있습니다.",
                    ],
                ),
                (
                    "공유 링크",
                    vec![
                        "만든 링크 주소는 보안상 발급 직후 한 번만 표시됩니다.",
                        "유효 기간(최대 7일)과 다운로드 횟수를 제한하고 언제든 회수할 수 있습니다.",
                    ],
                ),
            ],
        ),
        "settings" => (
            "내 계정 사용 방법",
            vec![
                (
                    "비밀번호와 2단계 인증",
                    vec![
                        "비밀번호는 10자 이상으로 정하고, 2단계 인증(6자리 TOTP)을 켜면 더 안전합니다.",
                        "비밀번호를 바꾸면 다른 기기 세션과 개인 프로그램 토큰이 모두 끊깁니다.",
                    ],
                ),
                (
                    "지문·얼굴 로그인",
                    vec![
                        "휴대폰 또는 PC 인증기를 등록하면 다음부터 지문·얼굴로 로그인합니다.",
                        "한 계정에 최대 5대까지 등록할 수 있고 90일 동안 쓰지 않으면 자동으로 꺼집니다.",
                    ],
                ),
            ],
        ),
        "activity" => (
            "내 활동 사용 방법",
            vec![(
                "기록 범위",
                vec![
                    "내가 수행한 로그인, 비밀번호·보안 변경, 파일 열람 기록만 시간순으로 보입니다.",
                ],
            )],
        ),
        "admin" | "users" | "org" | "audit" | "permissions" => (
            "관리자 화면 사용 방법",
            vec![
                (
                    "재인증과 감사",
                    vec![
                        "관리자 화면과 변경 작업은 15분마다 비밀번호 재확인이 필요합니다.",
                        "역할·팀·권한 매트릭스 변경은 모두 감사 로그에 남고 대상 세션을 다시 확인합니다.",
                    ],
                ),
                (
                    "휴대폰 경보와 위키",
                    vec![
                        "휴대폰 경보(/tbox/alerts-app)에서 알림 받을 기기를 등록·해지할 수 있습니다.",
                        "서비스 구조와 보안 해설은 위키(/tbox/wiki)에 정리되어 있습니다.",
                    ],
                ),
            ],
        ),
        _ => (
            "사용 방법",
            vec![(
                "도움말",
                vec!["현재 화면에서 필요한 작업과 보안 기준을 안내합니다."],
            )],
        ),
    }
}

pub fn render_help_dialog(help_key: Option<&str>) -> String {
    let Some(key) = help_key else {
        return String::new();
    };
    let (title, sections) = help_content(key);
    let mut body_html = String::new();
    for (heading, items) in sections {
        let _ = write!(
            body_html,
            r##"<h3 class="help-dialog__title">{}</h3><ul class="help-dialog__list">"##,
            escape_html(heading)
        );
        for item in items {
            let _ = write!(body_html, "<li>{}</li>", escape_html(item));
        }
        body_html.push_str("</ul>");
    }
    if key == "files" {
        body_html.push_str(r##"<div data-fetch-hosts-box><h3 class="help-dialog__title">URL로 가져오기 허용 사이트</h3><p class="muted" data-fetch-hosts>목록을 불러오는 중…</p></div>"##);
    }
    format!(
        r##"<dialog id="help-dialog" class="modal help-dialog" aria-labelledby="help-title">
  <div class="modal__head">
    <h2 id="help-title" class="modal__title">{}</h2>
    <button class="btn btn--icon btn--plain" type="button" data-help-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
  </div>
  <div class="modal__body">{body_html}</div>
  <div class="modal__foot"><button class="btn btn--quiet" type="button" data-help-close>닫기</button></div>
</dialog>"##,
        escape_html(title)
    )
}

fn changelog_level_label(level: &str) -> &'static str {
    match level {
        "major" => "대규모",
        "minor" => "기능",
        "patch" => "수정",
        _ => "안내",
    }
}

pub fn render_changelog_dialog(repo_root: &Path, show_details: bool) -> String {
    let (_ver, entries) = load_version_changelog(repo_root);
    let mut items_html = String::new();
    for entry in entries.into_iter().take(20) {
        let v = escape_html(&entry.version);
        let lvl = escape_html(changelog_level_label(&entry.level));
        let at = escape_html(&entry.released_at);
        let title = escape_html(&entry.title);
        let mut lis = String::new();
        if show_details && !entry.changes.is_empty() {
            lis.push_str(r##"<ul class="changelog__list">"##);
            for ch in &entry.changes {
                let _ = write!(lis, "<li>{}</li>", escape_html(ch));
            }
            lis.push_str("</ul>");
        }
        let _ = write!(
            items_html,
            r##"<section class="changelog__entry"><h3 class="changelog__ver"><span class="changelog__num">v{v}</span> <span class="badge">{lvl}</span> <time class="changelog__at">{at}</time></h3><p class="changelog__title">{title}</p>{lis}</section>"##
        );
    }
    if items_html.is_empty() {
        items_html.push_str(r##"<p class="changelog__empty">기록이 없습니다.</p>"##);
    }
    format!(
        r##"<dialog id="changelog-dialog" class="modal changelog-dialog" aria-labelledby="changelog-title">
  <div class="modal__head">
    <h2 id="changelog-title" class="modal__title">변경 이력</h2>
    <button class="btn btn--icon btn--plain" type="button" data-changelog-close aria-label="닫기"><span class="icon" data-icon="x"></span></button>
  </div>
  <div class="modal__body">{items_html}</div>
  <div class="modal__foot"><button class="btn btn--quiet" type="button" data-changelog-close>닫기</button></div>
</dialog>"##
    )
}

fn user_initial(user: &PageUser) -> String {
    let raw = user
        .display_name
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(&user.username);
    match raw.chars().next() {
        Some(c) if c.is_ascii_lowercase() => c.to_ascii_uppercase().to_string(),
        Some(c) => c.to_string(),
        None => "?".to_string(),
    }
}

pub fn render_shell_tools(
    user: &PageUser,
    active_nav: &str,
    acting: bool,
    repo_root: &Path,
) -> String {
    render_shell_tools_for_app(user, active_nav, "tbox", acting, repo_root)
}

pub fn render_shell_tools_for_app(
    user: &PageUser,
    active_nav: &str,
    current_app: &str,
    acting: bool,
    repo_root: &Path,
) -> String {
    let apps = load_apps(repo_root);
    let label = escape_html(&user.person_label());
    let username = escape_html(&user.username);
    let role_kr = escape_html(user.role_korean());
    let initial = escape_html(&user_initial(user));
    let can_messenger = user.role != "Guest" && !acting;

    let messenger_html = if can_messenger {
        r##"<button id="messenger-open" class="btn btn--quiet shell-tools__messenger" type="button" data-messenger-open aria-haspopup="dialog" aria-controls="messenger-window" aria-expanded="false"><span class="icon" data-icon="messages"></span><span>메신저</span><span class="badge badge--internal" data-message-unread hidden></span></button>"##.to_string()
    } else {
        r##"<a class="btn btn--quiet shell-tools__messenger" href="/tbox/messages" aria-label="메신저 이용 안내"><span class="icon" data-icon="messages"></span><span aria-hidden="true">메신저</span></a>"##.to_string()
    };

    let cur_home = if current_app == "home" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let mut apps_list = String::new();
    let _ = write!(
        apps_list,
        r##"<li><a class="app-menu__app" href="/"{cur_home}><span class="app-menu__icon icon" data-icon="home"></span><span class="app-menu__text"><span class="app-menu__name">모아 홈</span><span class="app-menu__desc">검색과 바로가기</span></span></a></li>"##
    );
    let mut drawn = 0usize;
    let mut sep_added = false;
    for app in &apps {
        if !sep_added && app.group == "more" && drawn > 0 {
            sep_added = true;
            apps_list.push_str(r##"<li class="app-menu__sep" role="separator"></li>"##);
        }
        drawn += 1;
        let name = escape_html(&app.name);
        let desc = escape_html(&app.desc);
        let icon = escape_html(if app.icon.is_empty() { "grid" } else { &app.icon });
        let cur = if app.key == current_app {
            r#" aria-current="page""#
        } else {
            ""
        };
        if app.status == "soon" {
            let _ = write!(
                apps_list,
                r##"<li><span class="app-menu__app is-soon"><span class="app-menu__icon icon" data-icon="{icon}"></span><span class="app-menu__text"><span class="app-menu__name">{name}</span><span class="app-menu__desc">{desc}</span></span><span class="badge">준비 중</span></span></li>"##
            );
        } else {
            let path = escape_html(&app.path);
            let _ = write!(
                apps_list,
                r##"<li><a class="app-menu__app" href="{path}"{cur}><span class="app-menu__icon icon" data-icon="{icon}"></span><span class="app-menu__text"><span class="app-menu__name">{name}</span><span class="app-menu__desc">{desc}</span></span></a></li>"##
            );
        }
    }
    apps_list.push_str(r##"<li><a id="menu-admin" class="app-menu__app" href="/tbox/admin" hidden><span class="app-menu__icon icon" data-icon="lock"></span><span class="app-menu__text"><span class="app-menu__name">관리자 페이지</span><span class="app-menu__desc">계정 · 조직 · 감사</span></span></a></li>"##);

    let apps_icon = render_moa_icon("apps");
    let cur_settings = if active_nav == "settings" {
        r#" aria-current="page""#
    } else {
        ""
    };
    let cur_activity = if active_nav == "activity" {
        r#" aria-current="page""#
    } else {
        ""
    };

    format!(
        r##"    <div class="shell-tools">
      {messenger_html}
      <details class="appbar__apps" id="app-grid">
        <summary class="btn btn--quiet" aria-label="앱 — 앱 바꾸기">
          <span class="icon" data-icon="apps">{apps_icon}</span><span aria-hidden="true">앱</span>
        </summary>
        <div class="panel app-menu">
          <ul class="app-menu__apps">{apps_list}</ul>
        </div>
      </details>
      <details class="shell-account" id="account-menu">
        <summary class="shell-tools__me" aria-label="내 계정 메뉴 — {label}"><span aria-hidden="true">{initial}</span><span class="shell-tools__name" aria-hidden="true"><span>{label}</span>님</span><span class="icon" data-icon="chevron"></span></summary>
        <div class="panel app-menu">
          <div class="app-menu__head"><span aria-hidden="true">{initial}</span><span><strong>{label}</strong><span>{username} · {role_kr}</span></span></div>
          <ul class="app-menu__apps">
            <li><a id="menu-settings" class="app-menu__app" href="/tbox/settings"{cur_settings}><span class="app-menu__icon icon" data-icon="settings"></span><span class="app-menu__text"><span class="app-menu__name">내 계정</span><span class="app-menu__desc">비밀번호 · 보안 · 화면 설정</span></span></a></li>
            <li><a id="menu-activity" class="app-menu__app" href="/tbox/activity"{cur_activity}><span class="app-menu__icon icon" data-icon="log"></span><span class="app-menu__text"><span class="app-menu__name">내 활동</span><span class="app-menu__desc">내가 한 일 기록</span></span></a></li>
            <li><button class="app-menu__app" type="button" data-design-open aria-haspopup="dialog" aria-controls="q-design-dialog"><span class="app-menu__icon icon" data-icon="sun"></span><span class="app-menu__text"><span class="app-menu__name">테마</span><span class="app-menu__desc">화면 색 · 모양 · 움직임</span></span></button></li>
          </ul>
          <button id="logout" class="app-menu__logout" type="button"><span class="icon" data-icon="logout"></span><span>로그아웃</span></button>
        </div>
      </details>
    </div>
    <dialog id="search-dialog" class="modal modal--form search-dialog" aria-label="통합 검색" data-community-base="/community">
      <div class="search-dialog__bar">
        <span class="icon" data-icon="search"></span>
        <input id="search-input" type="search" maxlength="100" autocomplete="off" spellcheck="false" placeholder="찾기 — 페이지·댓글·파일" aria-label="찾을 말" aria-controls="search-results">
        <button class="btn btn--small btn--quiet" type="button" data-search-close>닫기</button>
      </div>
      <ul id="search-results" class="search-results" role="listbox" aria-label="검색 결과"></ul>
      <p id="search-note" class="search-dialog__note muted" role="status"></p>
    </dialog>"##
    )
}

pub fn render_canonical_shell(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    body: &str,
) -> String {
    let title = escape_html(opts.title);
    let favicon = asset_url(assets_dir, "moa-favicon.svg");
    let app_css = asset_url(assets_dir, "app.css");
    let design_css = asset_url(assets_dir, "design.css");
    let moa_css = asset_url(assets_dir, "moa.css");
    let design_js = asset_url(assets_dir, "design.js");
    let search_js = asset_url(assets_dir, "search.js");
    let passkey_js = asset_url(assets_dir, "passkey.js");
    let app_js = asset_url(assets_dir, "app.js");
    let perf_ver = asset_hash_12(assets_dir, "performance-diagnostics.js");
    let files_ver = asset_hash_12(assets_dir, "files-page.js");
    let moa_usage_tag = if opts.page_key == "files" {
        format!(
            r##"<script defer src="{}"></script>"##,
            asset_url(assets_dir, "moa-usage.js")
        )
    } else {
        String::new()
    };

    let manifest_head = if opts.alerts_pwa {
        let icon192 = asset_url(assets_dir, "alerts-icon-192.png");
        format!(
            r##"<link rel="manifest" href="/tbox/alerts-app.webmanifest" crossorigin="use-credentials">
<link rel="apple-touch-icon" href="{icon192}">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-title" content="모아 경보">"##
        )
    } else {
        let icon192 = asset_url(assets_dir, "qaredi-icon-192.png");
        format!(
            r##"<link rel="manifest" href="/tbox/app.webmanifest">
<link rel="apple-touch-icon" href="{icon192}">
<meta name="apple-mobile-web-app-capable" content="yes">
<meta name="mobile-web-app-capable" content="yes">
<meta name="apple-mobile-web-app-title" content="모아">"##
        )
    };

    let alerts_js_tag = if opts.alerts_pwa {
        format!(
            r##"<script src="{}"></script>"##,
            asset_url(assets_dir, "alerts-app.js")
        )
    } else {
        String::new()
    };

    let html_attrs = prefs.html_attrs();
    let contrast_attr = if user.high_contrast && !prefs.high_contrast {
        r#" data-contrast="high""#
    } else {
        ""
    };

    let sidebar_open = !opts.sidebar_collapsed;
    let sidebar_attr = if sidebar_open {
        ""
    } else {
        r#" data-sidebar="collapsed""#
    };
    let sidebar_expanded = if sidebar_open { "true" } else { "false" };
    let sidebar_label = if sidebar_open {
        "메뉴 접기"
    } else {
        "메뉴 펼치기"
    };

    let nav_cls = |k: &str| {
        if opts.active_nav == k {
            "nav__item is-active"
        } else {
            "nav__item"
        }
    };
    let lib_icon = render_moa_icon("library");
    let (ver, _) = load_version_changelog(repo_root);
    let ver_esc = escape_html(&ver);
    let label = escape_html(&user.person_label());
    let initial = escape_html(&user_initial(user));
    let mut role_text = user.role_korean().to_string();
    if opts.acting {
        role_text.push_str(" (보기)");
    }
    let role_esc = escape_html(&role_text);
    let role_title = escape_html(&user.role);
    let page_key = escape_html(opts.page_key);
    let can_messenger = user.role != "Guest" && !opts.acting;
    let appbar_messenger = if can_messenger {
        r##"<button id="appbar-messenger" class="btn btn--icon btn--plain" type="button" data-messenger-open aria-haspopup="dialog" aria-controls="messenger-window" aria-expanded="false" aria-label="메신저"><span class="icon" data-icon="messages"></span><span class="badge badge--internal" data-message-unread hidden></span></button>"##
    } else {
        r##"<a id="appbar-messenger" class="btn btn--icon btn--plain" href="/tbox/messages" aria-label="메신저 이용 안내"><span class="icon" data-icon="messages"></span></a>"##
    };

    let acting_banner = if opts.acting {
        let what = match opts.acting_team_name {
            Some(t) if !t.is_empty() => format!("{} · {t}", user.role_korean()),
            _ => user.role_korean().to_string(),
        };
        let actual_role = match opts.real_role {
            "Admin" => "관리자",
            "Manager" => "팀장",
            "Employee" => "직원",
            "Guest" => "손님",
            other => other,
        };
        format!(
            r##"<div class="act-banner notice" role="status"><span>지금 <b>{}</b> 으로 보는 중 — 실제 계정 {}({})</span> <button type="button" data-act-stop class="btn btn--quiet btn--small">원래대로</button></div>"##,
            escape_html(&what),
            escape_html(&user.username),
            escape_html(actual_role),
        )
    } else {
        String::new()
    };

    let shell_tools = render_shell_tools(user, opts.active_nav, opts.acting, repo_root);
    let msg_bottom = if opts.msg_top {
        ""
    } else {
        r##"<p id="msg" class="msg" role="alert" aria-live="polite"></p>"##
    };
    let help_dialog = render_help_dialog(opts.help_key);
    let changelog_dialog = render_changelog_dialog(repo_root, user.can_admin);
    let design_dialog = render_design_dialog(prefs);
    let icons = render_icon_templates();

    format!(
        r##"<!doctype html>
<html lang="ko"{html_attrs}{contrast_attr}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>{title} · 모아 자료실</title>
<link rel="icon" type="image/svg+xml" href="{favicon}">
<link rel="stylesheet" href="{app_css}">
<script defer src="{search_js}"></script>
{moa_usage_tag}
<script defer src="{passkey_js}"></script>
{manifest_head}
<link rel="stylesheet" href="{design_css}">
<link rel="stylesheet" href="{moa_css}">
<script defer src="{design_js}"></script>
</head>
<body data-service="library" data-page="{page_key}" data-base="/tbox"{sidebar_attr}>
<a class="skip" href="#main">본문으로 건너뛰기</a>
<div class="app">
  <header class="appbar">
    <button id="nav-toggle" class="btn btn--icon" type="button" aria-expanded="false" aria-controls="sidebar" aria-label="메뉴 열기"><span class="icon" data-icon="menu"></span></button>
    <button id="appbar-apps" class="appbar__brand" type="button" aria-controls="app-grid" aria-expanded="false" aria-label="모아 자료실 — 앱 전환">모아 자료실<span class="icon" data-icon="chevron"></span></button>
    <span class="appbar__page">{title}</span>
    <span class="appbar__tools">
      <button id="appbar-search" class="btn btn--icon btn--plain" type="button" aria-haspopup="dialog" aria-controls="search-dialog" aria-label="검색"><span class="icon" data-icon="search"></span></button>
      {appbar_messenger}
      <button id="appbar-account" class="btn btn--icon btn--plain" type="button" aria-controls="account-menu" aria-expanded="false" aria-label="내 계정 메뉴 — {label}"><span aria-hidden="true">{initial}</span></button>
    </span>
  </header>
  <dialog id="mobile-nav-dialog" class="mobile-nav-dialog" aria-label="탐색 메뉴">
    <div class="mobile-nav-dialog__head">
      <button id="mobile-nav-close" class="btn btn--icon btn--plain" type="button" aria-label="메뉴 닫기"><span class="icon" data-icon="x"></span></button>
    </div>
  </dialog>
  <aside id="sidebar" class="sidebar" hidden>
    <div class="brand moa-brand">
      <button id="sidebar-collapse" class="btn btn--icon btn--plain" type="button" aria-controls="sidebar" aria-expanded="{sidebar_expanded}" aria-label="{sidebar_label}"><span class="icon" data-icon="menu"></span></button>
      <a class="moa-brand-home" href="/tbox/" aria-label="자료실 첫 화면으로"><span class="brand__mark moa-module-mark moa-module-mark--tbox">{lib_icon}</span></a>
    </div>
    <button id="nav-search" class="nav__item nav-search" type="button" aria-haspopup="dialog" data-tip="검색"><span class="icon" data-icon="search"></span><span>검색</span><kbd class="nav-search__key">Ctrl K</kbd></button>
    <p class="nav-title">파일</p>
    <nav class="nav" aria-label="파일">
      <a id="nav-files" class="{cls_files}" href="/tbox/" data-tip="파일"><span class="icon" data-icon="files"></span><span>파일</span></a>
      <a id="nav-programs" class="{cls_programs}" href="/tbox/programs"><span class="icon" data-icon="files"></span><span>PC 비서 받기</span></a>
      <a id="nav-my-trash" class="{cls_trash}" href="/tbox/trash" data-no-reauth hidden><span class="icon" data-icon="trash"></span><span>내 휴지통</span></a>
      <a id="nav-shared" class="nav__item" href="/tbox/?view=shared"><span class="icon" data-icon="users"></span><span>공유받음</span></a>
      <a id="nav-access-requests" class="nav__item" href="/tbox/?requests=in" hidden><span class="icon" data-icon="users"></span><span>권한 요청</span><span id="nav-access-requests-count" class="badge badge--internal"></span></a>
    </nav>
    <p class="nav-title">설정</p>
    <nav class="nav" aria-label="설정">
      <a id="nav-settings" class="{cls_settings}" href="/tbox/settings"><span class="icon" data-icon="settings"></span><span>내 계정</span></a>
      <a id="nav-activity" class="{cls_activity}" href="/tbox/activity"><span class="icon" data-icon="log"></span><span>내 활동</span></a>
    </nav>
    <div id="nav-admin-group" hidden>
      <p class="nav-title">관리</p>
      <nav class="nav" aria-label="관리">
        <a id="nav-admin" class="{cls_admin}" href="/tbox/admin" hidden><span class="icon" data-icon="lock"></span><span>관리자 페이지</span></a>
        <a id="nav-users" class="{cls_users}" href="/tbox/users" hidden><span class="icon" data-icon="users"></span><span>계정 관리</span></a>
        <a id="nav-org" class="{cls_org}" href="/tbox/org" hidden><span class="icon" data-icon="org"></span><span>조직 · 권한</span></a>
        <a id="nav-admin-permissions" class="nav__item" href="/tbox/admin/permissions" hidden><span class="icon" data-icon="lock"></span><span>권한 매트릭스</span></a>
        <a id="nav-admin-fetch-hosts" class="nav__item" href="/tbox/admin/fetch-hosts" hidden><span class="icon" data-icon="link"></span><span>가져오기 허용 사이트</span></a>
        <a id="nav-audit" class="{cls_audit}" href="/tbox/audit" hidden><span class="icon" data-icon="log"></span><span>감사 로그</span></a>
        <a id="nav-trash" class="{cls_trash}" href="/tbox/trash" hidden><span class="icon" data-icon="trash"></span><span>휴지통</span></a>
        <a id="nav-wiki" class="{cls_wiki}" href="/tbox/wiki" hidden><span class="icon" data-icon="shield"></span><span>위키</span></a>
      </nav>
    </div>
    <div class="sidebar__spacer"></div>
    <button type="button" class="btn btn--quiet q-design-open" data-design-open aria-haspopup="dialog" aria-controls="q-design-dialog"><span class="q-design-dot" aria-hidden="true"></span><span data-design-name>Astra</span><span>테마</span></button>
    <div class="sidebar__foot">
      <button type="button" class="sidebar__version" data-changelog-open title="변경 이력" aria-haspopup="dialog" aria-controls="changelog-dialog">v{ver_esc}</button>
      <button type="button" class="btn btn--icon btn--plain theme-toggle" data-theme-toggle aria-label="어두운 화면으로"><span class="icon icon--moon" data-icon="moon"></span><span class="icon icon--sun" data-icon="sun"></span></button>
    </div>
    <p class="legal-links"><a href="/tbox/privacy"><strong>개인정보 처리방침</strong></a> · <a href="/tbox/terms">이용약관</a></p>
    <div class="userchip">
      <span class="userchip__avatar" aria-hidden="true">{initial}</span>
      <span class="userchip__text"><span class="userchip__name">{label}</span><span class="userchip__role" title="{role_title}">{role_esc}</span></span>
    </div>
  </aside>
  <main id="main" class="main">
{shell_tools}
{acting_banner}
{body}
{msg_bottom}
  </main>
</div>
{help_dialog}
{changelog_dialog}
{icons}
<script id="app-script" data-performance-version="{perf_ver}" data-files-version="{files_ver}" src="{app_js}"></script>
{alerts_js_tag}
{design_dialog}
</body>
</html>"##,
        cls_files = nav_cls("files"),
        cls_programs = nav_cls("programs"),
        cls_trash = nav_cls("trash"),
        cls_settings = nav_cls("settings"),
        cls_activity = nav_cls("activity"),
        cls_admin = nav_cls("admin"),
        cls_users = nav_cls("users"),
        cls_org = nav_cls("org"),
        cls_audit = nav_cls("audit"),
        cls_wiki = nav_cls("wiki"),
    )
}
