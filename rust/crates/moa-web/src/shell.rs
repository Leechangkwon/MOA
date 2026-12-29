use std::fmt::Write as _;
use std::path::Path;

use crate::assets::{asset_hash_12, asset_url, load_apps, load_version_changelog};
use crate::html::{escape_html, DesignPrefs};
use crate::p3_pages::{render_messenger_unavailable, render_messenger_window};
use crate::pages::PageUser;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellModule {
    Tbox,
    Community,
    Story,
    Fpa,
    Review,
    Sql,
    Atlas,
    Hub,
}

#[derive(Debug, Clone)]
pub struct ShellProjectItem {
    pub id: String,
    pub title: String,
    pub color: Option<String>,
    pub purpose: String,
    pub can_delete: bool,
}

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

pub struct ModuleShellExtra<'a> {
    pub module: ShellModule,
    pub cafe_area: bool,
    pub palette_ver: Option<&'a str>,
    pub page_css: &'a [&'a str],
    pub extra_defer_scripts: &'a [&'a str],
    pub page_kind: Option<&'a str>,
    pub sidebar_projects: &'a [ShellProjectItem],
    pub sidebar_projects_more: bool,
}

impl Default for ModuleShellExtra<'_> {
    fn default() -> Self {
        Self {
            module: ShellModule::Tbox,
            cafe_area: false,
            palette_ver: None,
            page_css: &[],
            extra_defer_scripts: &[],
            page_kind: None,
            sidebar_projects: &[],
            sidebar_projects_more: false,
        }
    }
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
        "erp" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M3 10h18M9 10v10M15 10v10M7 7h3"/></svg>"##.to_string(),
        "community" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M13 15H8l-5 4V7a3 3 0 0 1 3-3h8a3 3 0 0 1 3 3v5a3 3 0 0 1-3 3zM8 19h7l5 3V11a3 3 0 0 0-1-2M7 8h6M7 11h4"/></svg>"##.to_string(),
        "fpa" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 20h18M6 20v-7M11 20V6M16 20v-10M21 20v-4M4.5 9l5-4 4 3 6-5"/></svg>"##.to_string(),
        "review" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="14" height="16" rx="2.2"/><path d="M7 9h6M7 13h4M15.5 14.5l4.5-4.5a1.5 1.5 0 0 1 2.1 2.1l-4.5 4.5-2.8.7z"/></svg>"##.to_string(),
        "sql" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><ellipse cx="12" cy="5.5" rx="7.5" ry="3"/><path d="M4.5 5.5v6.5c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3V5.5M4.5 12v6.5c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3V12"/></svg>"##.to_string(),
        "atlas" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a13 13 0 0 1 0 18M12 3a13 13 0 0 0 0 18"/></svg>"##.to_string(),
        "messages" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H8l-5 3V6a2 2 0 0 1 2-2zM7 9h10M7 13h6"/></svg>"##.to_string(),
        "assistant" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2l2.5 6.5L21 11l-6.5 2.5L12 20l-2.5-6.5L3 11l6.5-2.5L12 2zM20 17v5M17.5 19.5h5"/></svg>"##.to_string(),
        "shield" => r##"<svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2 4 5v6c0 5 3.4 9.4 8 11 4.6-1.6 8-6 8-11V5z"/></svg>"##.to_string(),
        _ => r##"<svg width="22" height="22" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="5" height="5" rx="1.2"/><rect x="9.5" y="3" width="5" height="5" rx="1.2"/><rect x="16" y="3" width="5" height="5" rx="1.2"/><rect x="3" y="9.5" width="5" height="5" rx="1.2"/><rect x="9.5" y="9.5" width="5" height="5" rx="1.2"/><rect x="16" y="9.5" width="5" height="5" rx="1.2"/><rect x="3" y="16" width="5" height="5" rx="1.2"/><rect x="9.5" y="16" width="5" height="5" rx="1.2"/><rect x="16" y="16" width="5" height="5" rx="1.2"/></svg>"##.to_string(),
    }
}

pub fn render_icon_templates() -> &'static str {
    r##"<template id="tpl-icon-shield"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2 4 5v6c0 5 3.4 9.4 8 11 4.6-1.6 8-6 8-11V5z"/></svg></template>
<template id="tpl-icon-files"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 6a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg></template>
<template id="tpl-icon-library"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 8V5a2 2 0 0 1 2-2h8l4 4v3M13 3v5h5M3 9h6l2 3h10l-2 8H5a2 2 0 0 1-2-2V9zM7 6h3"/></svg></template>
<template id="tpl-icon-community"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M13 15H8l-5 4V7a3 3 0 0 1 3-3h8a3 3 0 0 1 3 3v5a3 3 0 0 1-3 3zM8 19h7l5 3V11a3 3 0 0 0-1-2M7 8h6M7 11h4"/></svg></template>
<template id="tpl-icon-work"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M7 3h10a4 4 0 0 1 4 4v10a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V7a4 4 0 0 1 4-4zM8 12l3 3 5-6"/></svg></template>
<template id="tpl-icon-messages"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M5 4h14a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H8l-5 3V6a2 2 0 0 1 2-2zM7 9h10M7 13h6"/></svg></template>
<template id="tpl-icon-assistant"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 2l2.5 6.5L21 11l-6.5 2.5L12 20l-2.5-6.5L3 11l6.5-2.5L12 2zM20 17v5M17.5 19.5h5"/></svg></template>
<template id="tpl-icon-spaces"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 4.5a3 3 0 1 1 0 6 3 3 0 1 1 0-6zM6.5 20v-.5a5.5 5.5 0 0 1 11 0v.5M5.5 7.5a2 2 0 1 1 0 4 2 2 0 1 1 0-4zM2 18.5a3.5 3.5 0 0 1 4.3-3.4M18.5 7.5a2 2 0 1 1 0 4 2 2 0 1 1 0-4zM22 18.5a3.5 3.5 0 0 0-4.3-3.4"/></svg></template>
<template id="tpl-icon-erp"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="18" height="16" rx="2.5"/><path d="M3 10h18M9 10v10M15 10v10M7 7h3"/></svg></template>
<template id="tpl-icon-fpa"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 20h18M6 20v-7M11 20V6M16 20v-10M21 20v-4M4.5 9l5-4 4 3 6-5"/></svg></template>
<template id="tpl-icon-review"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="4" width="14" height="16" rx="2.2"/><path d="M7 9h6M7 13h4M15.5 14.5l4.5-4.5a1.5 1.5 0 0 1 2.1 2.1l-4.5 4.5-2.8.7z"/></svg></template>
<template id="tpl-icon-sql"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><ellipse cx="12" cy="5.5" rx="7.5" ry="3"/><path d="M4.5 5.5v6.5c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3V5.5M4.5 12v6.5c0 1.66 3.36 3 7.5 3s7.5-1.34 7.5-3V12"/></svg></template>
<template id="tpl-icon-atlas"><svg class="moa-module-icon" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3a13 13 0 0 1 0 18M12 3a13 13 0 0 0 0 18"/></svg></template>
<template id="tpl-icon-trash"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16M10 11v6M14 11v6M6 7l1 12a2 2 0 0 0 2 2h6a2 2 0 0 0 2-2l1-12M9 7V4h6v3"/></svg></template>
<template id="tpl-icon-settings"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z"/></svg></template>
<template id="tpl-icon-users"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/><circle cx="9" cy="7" r="4"/><path d="M22 21v-2a4 4 0 0 0-3-3.9M16 3.1a4 4 0 0 1 0 7.8"/></svg></template>
<template id="tpl-icon-org"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/></svg></template>
<template id="tpl-icon-grid"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="3" width="5" height="5" rx="1.2"/><rect x="9.5" y="3" width="5" height="5" rx="1.2"/><rect x="16" y="3" width="5" height="5" rx="1.2"/><rect x="3" y="9.5" width="5" height="5" rx="1.2"/><rect x="9.5" y="9.5" width="5" height="5" rx="1.2"/><rect x="16" y="9.5" width="5" height="5" rx="1.2"/><rect x="3" y="16" width="5" height="5" rx="1.2"/><rect x="9.5" y="16" width="5" height="5" rx="1.2"/><rect x="16" y="16" width="5" height="5" rx="1.2"/></svg></template>
<template id="tpl-icon-inbox"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="22 12 16 12 14 15 10 15 8 12 2 12"/><path d="M5.45 5.11 2 12v6a2 2 0 0 0 2 2h16a2 2 0 0 0 2-2v-6l-3.45-6.89A2 2 0 0 0 16.76 4H7.24a2 2 0 0 0-1.79 1.11z"/></svg></template>
<template id="tpl-icon-chevron"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m7 10 5 5 5-5"/></svg></template>
<template id="tpl-icon-home"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 11 12 4l9 7"/><path d="M5 10v9a1 1 0 0 0 1 1h4v-6h4v6h4a1 1 0 0 0 1-1v-9"/></svg></template>
<template id="tpl-icon-search"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg></template>
<template id="tpl-icon-log"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M8 6h13M8 12h13M8 18h13M3 6h.01M3 12h.01M3 18h.01"/></svg></template>
<template id="tpl-icon-bell"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"/><path d="M10.3 21a1.9 1.9 0 0 0 3.4 0"/></svg></template>
<template id="tpl-icon-logout"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9"/></svg></template>
<template id="tpl-icon-menu"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M4 7h16M4 12h16M4 17h16"/></svg></template>
<template id="tpl-icon-upload"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 16V4M6 10l6-6 6 6M4 20h16"/></svg></template>
<template id="tpl-icon-link"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M10 14a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-1 1M14 10a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l1-1"/></svg></template>
<template id="tpl-icon-download"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 4v12M6 10l6 6 6-6M4 20h16"/></svg></template>
<template id="tpl-icon-edit"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 20h9M16.5 3.5a2.1 2.1 0 0 1 3 3L7 19l-4 1 1-4z"/></svg></template>
<template id="tpl-icon-eye"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M2 12s3.5-7 10-7 10 7 10 7-3.5 7-10 7S2 12 2 12z"/><circle cx="12" cy="12" r="3"/></svg></template>
<template id="tpl-icon-restore"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M3 12a9 9 0 1 0 3-6.7L3 8"/><path d="M3 3v5h5"/></svg></template>
<template id="tpl-icon-check"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m5 12 5 5L20 7"/></svg></template>
<template id="tpl-icon-lock"><svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="4" y="11" width="16" height="10" rx="2"/><path d="M8 11V7a4 4 0 0 1 8 0v4"/></svg></template>
<template id="tpl-icon-plus"><svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 5v14M5 12h14"/></svg></template>
<template id="tpl-icon-x"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></template>
<template id="tpl-icon-help"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="9"/><path d="M9.6 9.3a2.5 2.5 0 0 1 4.9.7c0 1.7-2.5 2-2.5 3.6"/><path d="M12 17.2h.01"/></svg></template>
<template id="tpl-icon-key"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="8" cy="15" r="4"/><path d="m10.8 12.2 8.2-8.2M17 6l2 2M14 9l2 2"/></svg></template>
<template id="tpl-icon-sun"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41"/></svg></template>
<template id="tpl-icon-moon"><svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z"/></svg></template>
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

fn help_content(key: &str) -> Option<(&'static str, Vec<(&'static str, Vec<&'static str>)>)> {
    match key {
        "files" => Some((
            "자료실 사용하기",
            vec![
                (
                    "자료실에서는 무엇을 하나요?",
                    vec![
                        "자료실은 문서·사진·업무 파일 원본을 보관하고 찾고 공유하는 곳입니다. 파일에 대한 설명이나 질문을 함께 남기고 싶을 때는 업무 문서를 함께 쓰세요.",
                        "처음에는 폴더를 하나 고르고 「파일 올리기」를 눌러 보세요. 이름과 설명을 적어 두면 다음 사람이 검색해서 찾기 쉽습니다.",
                        "자주 보는 파일은 별을 눌러 즐겨찾기에 모으세요. 「작업」의 「공유 링크 만들기」는 공유할 수 있는 파일에 표시됩니다.",
                    ],
                ),
                (
                    "올리기",
                    vec![
                        "「파일 올리기」로 여러 개를 한 번에 올릴 수 있습니다. 허용 형식 pdf·docx·xlsx·pptx·hwp·hwpx·txt·csv·md·png·jpg·jpeg·gif·zip, 한 파일 최대 100MB, 한 사람 하루 2GB.",
                        "모두 올라가면 창이 저절로 닫히고 새 파일 줄로 데려가 잠깐 파랗게 표시합니다. 하나라도 거부되면 창이 열린 채 줄마다 까닭이 남습니다.",
                        "등급은 공개·사내·팀·관리자·개인 다섯이고, 올릴 때 고릅니다. 민감정보(주민등록번호·카드번호·급여 등)가 보이는 파일은 팀·관리자·개인 등급으로만 올릴 수 있습니다. 검사는 도움 장치이며, 등급을 고르는 책임은 올리는 사람에게 있습니다.",
                    ],
                ),
                (
                    "URL 로 가져오기",
                    vec![
                        "허용된 사이트의 https 주소만 받습니다. 허용 목록은 아래에 나옵니다 — 없는 사이트는 관리자에게 등록을 요청하세요.",
                        "주소는 파일을 가리키는 주소여야 합니다. 여는 화면(공유 페이지)이 아니라 그 파일 자체입니다.",
                        "구글 드라이브·OneDrive 는 「링크가 있는 모든 사용자」로 공개된 링크만 가져옵니다. 보이는 주소를 그대로 붙이면 됩니다.",
                    ],
                ),
                (
                    "즐겨찾기 · 최근",
                    vec![
                        "파일 줄 이름 앞의 별(☆)을 누르면 즐겨찾기에 들어갑니다. 한 번 더 누르면 빠집니다. 폴더는 그 폴더를 연 뒤 왼쪽 아래 「즐겨찾기에 넣기」를 누릅니다.",
                        "「최근」에는 최근 30일 동안 내가 미리보기·받기로 연 파일이 마지막으로 연 순서대로 20개까지 나옵니다. 나만 봅니다.",
                    ],
                ),
            ],
        )),
        "settings" => Some((
            "내 계정",
            vec![
                (
                    "화면",
                    vec![
                        "고대비 화면을 켜면 글자와 배경의 차이가 커집니다. 밝은·어두운 화면 모두에 적용되고, 어느 기기에서 로그인해도 같습니다.",
                    ],
                ),
                (
                    "비밀번호와 2단계 인증",
                    vec![
                        "바꾸면 다른 기기의 로그인과 개인 프로그램 토큰, 등록한 지문·얼굴 로그인이 모두 해제됩니다.",
                        "관리자 권한이 있는 계정은 2단계 인증(6자리 TOTP)을 반드시 켜야 하고, 그 밖의 역할은 선택입니다.",
                    ],
                ),
                (
                    "지문·얼굴 로그인",
                    vec![
                        "이 휴대폰을 등록하면 다음부터 비밀번호와 2단계 인증 코드 없이 지문이나 얼굴(또는 휴대폰 화면 잠금 PIN)로 로그인합니다. 한 사람 5대까지입니다.",
                        "90일 동안 쓰지 않은 휴대폰은 저절로 꺼집니다. 목록에서 해제하고 다시 등록하세요.",
                    ],
                ),
            ],
        )),
        "activity" => Some((
            "내 활동",
            vec![(
                "",
                vec![
                    "내가 한 일(올리기·받기·지우기·공유 등)이 최근 순서로 나옵니다. 20건씩 넘겨 봅니다.",
                    "다른 사람의 활동은 여기 나오지 않습니다. 전체 기록은 관리자가 「감사 로그」에서 봅니다.",
                ],
            )],
        )),
        "admin" => Some((
            "관리자 페이지",
            vec![
                (
                    "",
                    vec![
                        "관리 기능의 입구입니다. 들어올 때 비밀번호를 한 번 더 확인하고, 잠시 뒤에는 다시 묻습니다.",
                    ],
                ),
                (
                    "역할로 보기",
                    vec![
                        "다른 역할·팀의 눈으로 화면과 권한을 확인합니다. 보는 동안에는 실제로 그 역할의 권한만 쓸 수 있고 30분 뒤 자동으로 원래 역할로 돌아옵니다.",
                    ],
                ),
                (
                    "휴대폰 경보",
                    vec![
                        "「휴대폰 경보」(/tbox/alerts-app)에서 알림 받을 기기를 등록·해지할 수 있습니다. 한 사람 3대까지 등록합니다.",
                    ],
                ),
            ],
        )),
        "users" => Some((
            "계정 관리",
            vec![(
                "원칙과 관리",
                vec![
                    "계정은 1인 1개이며 지우지 않고 「비활성화」합니다. 역할 변경·비활성화·재활성화에는 사유가 필요합니다.",
                    "임시 비밀번호 재발급·2단계 인증 초기화 시 대상의 로그인·개인 프로그램 토큰·지문·얼굴 로그인이 모두 해제됩니다.",
                ],
            )],
        )),
        "org" => Some((
            "조직·권한",
            vec![(
                "팀과 권한 매트릭스",
                vec![
                    "팀 만들기·이름 바꾸기·구성원 배정에는 사유가 필요합니다. 활성 구성원이 0명일 때만 비활성화할 수 있습니다.",
                    "권한 매트릭스는 관리자 페이지 → 권한 매트릭스 편집에서 바꿉니다.",
                ],
            )],
        )),
        "fetch-hosts" => Some((
            "URL 가져오기 허용 사이트",
            vec![(
                "무엇",
                vec![
                    "「URL 로 가져오기」가 접속할 수 있는 호스트 목록입니다. https 주소만 허용되며 사내망·IP 주소는 거부됩니다.",
                    "저장에는 사유와 인증 앱의 6자리 코드가 필요합니다.",
                ],
            )],
        )),
        "permissions" => Some((
            "권한 매트릭스 편집",
            vec![(
                "",
                vec![
                    "역할(관리자·팀장·직원·손님) × 등급(공개·사내·팀·관리자)의 읽기·올리기 허용을 바꿉니다.",
                    "저장에는 사유와 인증 앱 코드가 필요하고, 이미 로그인해 있는 사람에게도 바로 적용됩니다.",
                ],
            )],
        )),
        "admin-servers" => Some((
            "서버 · 워치독",
            vec![
                (
                    "무엇을 보나요?",
                    vec![
                        "MOA와 연결 노드의 자원(CPU·메모리·디스크·스왑), 도커 컨테이너, systemd 서비스, 외부 노출(Cloudflare 터널·Tailscale), 보안 점검 결과를 한곳에서 확인합니다.",
                        "운영 자료 폴더(OPS_DATA_DIR)가 연결되지 않은 환경에서는 합성 데모 데이터로 동작하며, 화면 위에 「합성 데모」 배지가 표시됩니다.",
                    ],
                ),
                (
                    "허용 목록 조치와 보안",
                    vec![
                        "임의 셸 명령은 실행할 수 없으며 미리 등록된 허용 목록 작업만 실행할 수 있습니다. 모든 작업에는 사유 입력과 감사 로그 기록이 남습니다.",
                        "컨테이너 중지·인터넷 입구 닫기·보안 업데이트·서버 재부팅 같은 고위험 작업에는 인증 앱의 6자리 코드(OTP)가 추가로 필요합니다.",
                    ],
                ),
                (
                    "외부 워치독 연동",
                    vec![
                        "모아 밖에서 독립 실행되는 워치독(moa-watchdog)이 장애·복구를 감지하면 자동 복구 후 경보(AL-30·AL-31)와 메신저 알림으로 전달합니다.",
                    ],
                ),
            ],
        )),
        "audit" => Some((
            "감사 로그",
            vec![(
                "",
                vec![
                    "누가 · 언제 · 어디서 · 무엇을 · 어떻게 · 왜 — 여섯 가지로 찾습니다. 행을 펼치면 자세한 내용이 나옵니다.",
                    "ip·기기 정보는 개인정보이며 보안 사고 조사·감사 목적으로만 봅니다.",
                ],
            )],
        )),
        "trash" => Some((
            "휴지통",
            vec![(
                "",
                vec![
                    "지운 파일을 되살립니다. 되살리면 원래 폴더·등급으로 돌아가고, 폴더가 지워졌다면 맨 위로 되살아납니다.",
                    "보존 기간이 지난 파일은 목록에 나오지 않고 되살릴 수 없습니다.",
                ],
            )],
        )),
        "community-today" => Some((
            "업무 홈 · 내 작업 · 포트폴리오",
            vec![
                (
                    "내 작업",
                    vec![
                        "나에게 맡겨진 작업과, 맡긴 사람이 없는 내 작업 중 상태나 기한이 있는 것을 기한으로 묶어 보여 줍니다 — 지난 기한 · 오늘 · 이번 주 · 나중에 · 기한 없음.",
                        "줄 맨 앞 동그라미를 누르면 완료, 다시 누르면 할 일로 돌아갑니다. 「끝난 작업 보기」로 끝낸 작업을 다시 볼 수 있습니다.",
                        "「오늘」과 「기한 없음」 끝의 「＋ 작업 추가」에서 바로 적고 Enter 를 누르면 저장하고 다음 줄로 갑니다. 프로젝트 없이 적은 작업은 나만 보는 「내 할 일」에 모입니다.",
                        "지금 볼 수 없는 작업은 나에게 맡겨져 있어도 목록에 나오지 않습니다.",
                    ],
                ),
                (
                    "작업 상세와 맡기기",
                    vec![
                        "작업 이름을 누르면 오른쪽에 상세가 열리고 주소가 그 작업을 가리킵니다. 뒤로 가기를 누르면 앞 작업으로 돌아가거나 닫힙니다. 좁은 화면에서는 상세가 목록을 대신하고 「‹ 목록」으로 돌아옵니다.",
                        "담당자 「바꾸기」에서 이름이나 아이디를 찾으면 이 작업을 고칠 수 있는 사람만 나옵니다. 작업을 맡겨도 소유자와 볼 수 있는 곳은 바뀌지 않습니다.",
                        "마감 · 상태 · 제목 · 설명은 고칠 수 있는 사람에게만 바꾸는 칸이 보입니다. 모든 활동에는 상태 · 기한 · 담당 변경과 댓글이 한 줄기로 남습니다.",
                    ],
                ),
                (
                    "업무 홈과 포트폴리오",
                    vec![
                        "업무 홈은 내 작업 요약(지난 기한 · 오늘 · 이번 주), 내 프로젝트의 진행률, 아직 읽지 않은 공지 한 줄을 보여 줍니다.",
                        "포트폴리오는 팀 공간에 두고 팀이 함께 보는 프로젝트 묶음입니다. 내가 볼 수 있는 프로젝트와 작업만 보이고, 진행률도 내가 볼 수 있는 작업만 세어 사람마다 숫자가 다를 수 있습니다.",
                        "「프로젝트 넣기」에서는 내가 볼 수 있는 프로젝트만 고를 수 있습니다. 넣어도 그 프로젝트를 볼 수 있는 사람은 바뀌지 않습니다.",
                    ],
                ),
            ],
        )),
        "community-threads" => Some((
            "스레드 사용 방법",
            vec![
                (
                    "일상과 사진 기록",
                    vec![
                        "작성란이나 왼쪽 「＋ 새 이야기」에서 짧은 글과 사진·영상을 남깁니다. 기본 공개 범위는 나만 보기입니다.",
                        "왼쪽에서 팔로잉 스레드 · 나의 스레드 · 새로운 이야기 발견을 오가고, 「여행 계획」에서 여행 창을 엽니다.",
                        "모든 스레드·나의 스레드·공유 스레드를 오가며 피드 또는 앨범으로 볼 수 있습니다.",
                        "임시 저장은 이 기기의 브라우저에 남습니다. 게시하려면 인터넷 연결 후 저장해야 합니다.",
                    ],
                ),
                (
                    "공유와 대화",
                    vec![
                        "링크 공유로 저장한 기록만 친구에게 보낼 수 있습니다. 링크는 30일 뒤 만료되며 직접 해제할 수 있습니다.",
                        "메신저는 어느 화면에서나 여는 떠 있는 창입니다. 사이드바의 「메신저」(폰은 윗줄의 말풍선 단추)를 누르면 보던 화면 위에 열리고, 다른 화면으로 옮겨도 대화와 쓰던 글이 이어집니다. 전체 화면은 창 머리의 「크게 보기」입니다.",
                        "메신저의 모아 AI는 회사 공용 AI로 답합니다. AI에게 보낸 내용과 최근 AI 대화가 Google로 전송되니 개인정보·기밀은 입력하지 마세요.",
                        "업무 문서와 게시판은 「업무」 앱에 있습니다. 휴대폰에서는 맨 위 줄의 앱 이름(「모아 이야기 ▾」)을 눌러 옮겨 갑니다.",
                    ],
                ),
            ],
        )),
        "community-home" => Some((
            "업무 문서 활용하기",
            vec![
                (
                    "무엇부터 시작할까요?",
                    vec![
                        "소식이나 질문은 게시판에서 나누세요. 첫 화면의 게시판 이름을 누르면 해당 게시판으로 이동합니다.",
                        "회의 메모·업무 방법·인수인계는 왼쪽 「＋ 새로 만들기」 → 「문서」(또는 화면 위 「새 문서」)로 작성하세요. 이곳에서 문서 한 장을 「페이지」라고도 부릅니다.",
                        "「내 문서」는 개인 기록을, 팀 공간은 팀이 함께 쓸 문서를 정리하는 곳입니다. 새 문서는 현재 선택한 공간에 만들어집니다.",
                        "업무 문서에 담당자·기한·상태를 정하면 왼쪽 「내 작업」에서 다시 확인할 수 있습니다. 파일 원본은 자료실에 보관하고 문서에 링크와 설명을 함께 남겨 보세요.",
                    ],
                ),
                (
                    "즐겨찾기 · 최근 · 찾기",
                    vec![
                        "왼쪽 「즐겨찾기」에는 내가 즐겨찾기에 넣은 페이지가, 그 아래 「최근」에는 최근에 연 페이지 5개가 보입니다.",
                        "지금 볼 수 있는 페이지만 나옵니다. 볼 수 없게 된 페이지는 저절로 빠집니다.",
                    ],
                ),
            ],
        )),
        "community-page" => Some((
            "페이지",
            vec![
                (
                    "프로젝트 화면",
                    vec![
                        "프로젝트는 섹션으로 묶인 작업 목록과 보드 · 타임라인 · 달력 보기로 보입니다. 섹션 끝 「＋ 작업 추가」에서 바로 적고, 「＋ 섹션 추가」로 섹션을 더합니다.",
                        "작업을 누르면 목록은 그대로 두고 오른쪽 칸에 상세가 열립니다. 하위 작업이 있으면 줄 앞 ▸ 로 펼칩니다.",
                        "머리의 상태 단추로 순조로움 · 위험 · 늦어짐 · 보류 · 완료와 짧은 글을 남깁니다.",
                    ],
                ),
                (
                    "읽기와 편집",
                    vec![
                        "처음에는 읽기 모드입니다. 오른쪽 위 「편집」을 누르면 고칠 수 있고, 「편집 마침」을 누르면 다시 읽기 모드가 됩니다.",
                        "적는 동안 자동으로 저장됩니다. 오른쪽 위에 「저장 중」·「저장됨」이 잠깐 나옵니다.",
                        "로그인이 끊겨도 쓰던 글은 이 브라우저에 7일까지 암호화해 남습니다. 로그아웃하면 지워집니다.",
                    ],
                ),
                (
                    "내보내기 · 인쇄",
                    vec![
                        "「더보기 → 내보내기」에서 Markdown·HTML 파일을 받거나 인쇄 화면을 엽니다. 인쇄에서 「PDF로 저장」도 선택할 수 있습니다.",
                        "한 번에 200개 문서·20MB까지입니다. 한도를 넘으면 하위 페이지를 나누어 내보내 주세요.",
                    ],
                ),
            ],
        )),
        "community-board" => Some((
            "게시판",
            vec![
                (
                    "무엇을 하는 곳인가",
                    vec![
                        "여럿이 함께 보는 글을 올리는 곳입니다. 게시판마다 볼 수 있는 사람이 정해져 있습니다 — 공개(손님까지) · 사내 · 팀 · 관리자.",
                        "목록에는 게시판에서 바로 쓴 글과, 사람들이 자기 공간에서 게시한 페이지가 함께 나옵니다.",
                    ],
                ),
                (
                    "글 쓰기와 관리",
                    vec![
                        "오른쪽 위 「새 글」을 누르고 제목(과 태그)을 적은 뒤 「만들고 쓰기」를 누르면 그 글이 편집 화면으로 열립니다.",
                        "쓴 글은 쓴 사람만 고치고 지웁니다. 게시판 관리자는 글을 목록에서 숨길 수 있습니다.",
                    ],
                ),
            ],
        )),
        "community-form" => Some((
            "폼 응답과 데이터 보기",
            vec![(
                "응답하기",
                vec![
                    "필수 질문에 답하고 응답 보내기를 누르세요. 앞선 선택에 따라 추가 질문이 나타납니다.",
                    "화면 익명 폼도 담당자·관리자·감사 기록에는 응답자가 남습니다.",
                ],
            )],
        )),
        "community-integrations" => Some((
            "공유·연동 설정",
            vec![(
                "모음과 그룹 · 웹 공개 · 연결",
                vec![
                    "모음은 나만 보는 정리 목록입니다. 관리자와 매니저가 권한 그룹을 만들고 관리할 수 있습니다.",
                    "공간의 웹 게시를 관리자가 허용한 뒤 페이지 관리자가 공개 주소를 만들 수 있습니다.",
                ],
            )],
        )),
        "fpa" => Some((
            "경영통계 (FP&A)",
            vec![
                (
                    "무엇을 보나요",
                    vec![
                        "사업장별 병원·MSO 손익, 자금수지, 퍼널(매출·마케팅·DB), 목표 달성률을 한곳에서 봅니다. 「6개월 추정손익」에서는 Index 가정(현금 하한·보수율·인력·신규 차입·월별 목표)을 바꿔 보고월 이후 6개월 손익·자금을 다시 계산합니다. 관리자와 팀장만 열 수 있습니다.",
                        "숫자는 부서가 올린 엑셀 값을 그대로 읽은 것이며 AI가 만들지 않습니다. 알림도 고정 기준(이익률 3%p 이상 하락, 목표 90% 미만 등)으로만 표시합니다.",
                    ],
                ),
                (
                    "데이터 구분",
                    vec![
                        "「실제 수집」은 서버에 연결된 사업장 자료, 「합성 데모」는 연결 전 예시 숫자입니다.",
                        "병원과 MSO는 내부거래가 겹칠 수 있어 별도 값과 단순합산(내부거래 제거 전 참고)을 구분해 보여 줍니다.",
                    ],
                ),
                (
                    "개인정보",
                    vec![
                        "급여대장은 서버가 합계 행(금액)과 재직 인원만 뽑아 보냅니다. 성명·사번·주민등록번호·개인 급여는 화면으로 나가지 않습니다. 차입금 명세의 개인 이름도 「개인/기타」로 가립니다.",
                    ],
                ),
                (
                    "추정 시뮬레이션",
                    vec![
                        "최근 실적에 매출 증감, 원가율, 마케팅비, 판관비 변화를 얹어 6개월을 가늠하는 참고용 계산입니다. 보고용 확정 숫자가 아닙니다.",
                    ],
                ),
            ],
        )),
        "community-ai" => Some((
            "문서 AI",
            vec![(
                "자료 사용 허용과 초안 확인",
                vec![
                    "문서의 더보기에서 현재 판의 외부 AI 사용을 허용할 수 있습니다. 문서가 바뀌면 다시 허용해야 합니다.",
                    "요약은 초안으로만 보이며 문서 끝에 넣기를 눌러야 저장됩니다.",
                ],
            )],
        )),
        "review" => Some((
            "문서 리뷰 · 피드백",
            vec![
                (
                    "지원 형식과 화면 구성",
                    vec![
                        "HTML 교육자료·PDF·PPT/PPTX·이미지 파일을 올리거나 자료실·업무 문서 첨부에서 바로 열어 페이지별로 검토합니다.",
                        "HTML 문서는 샌드박스 프레임에서 직접 시연하면서 Excalidraw 드로잉과 문구 직접 수정을 함께 할 수 있습니다.",
                    ],
                ),
                (
                    "실시간 공동 주석과 리포트",
                    vec![
                        "페이지마다 Excalidraw 판서·댓글 스레드·상태(스킵/피드백/수정 요청/승인)·태그를 남기면 같은 문서에 접속한 팀원과 실시간으로 공유됩니다.",
                        "수정한 HTML 파일은 즉시 내려받거나 v+1 새 버전으로 보관하고, 전체 피드백을 Markdown/HTML 리포트로 내보낼 수 있습니다.",
                    ],
                ),
            ],
        )),
        "sql" => Some((
            "SQL 워크벤치 · 병원 데이터 오케스트레이션",
            vec![
                (
                    "로컬 격리 실행과 개인정보(PHI) 보호",
                    vec![
                        "CSV·TSV·Excel(.xlsx)·JSON·Parquet·Google Sheets 복사 데이터는 MOA 서버로 업로드되지 않고 브라우저 내 DuckDB-Wasm에서만 처리됩니다.",
                        "적재 시 환자명·주민번호·연락처·차트번호 같은 개인정보(PHI)를 자동 감지해 해시·마스킹하거나 제외할 수 있습니다.",
                    ],
                ),
                (
                    "형식 무관 SQL 관리 · 방언 변환 · 오케스트레이션",
                    vec![
                        "BigQuery·DuckDB·PostgreSQL·MySQL·LookML·Google Sheets 수식·Dataform SQLX를 한곳에서 버전 관리하고, BigQuery 문법을 로컬 DuckDB로 자동 변환해 즉시 검증할 수 있습니다.",
                        "원천(Source)→정제(Staging)→마트(Mart)→보고서(Report) 4계층 DAG와 합계 대사(DQ) 규칙을 한 번에 실행하고 LookML·BigQuery SQL·HTML 리포트로 내보냅니다.",
                    ],
                ),
            ],
        )),
        "atlas" => Some((
            "데이터 지도 · 통합 수집 콘솔",
            vec![
                (
                    "부서별 업무 · '24~'26 커버리지 레이더",
                    vec![
                        "각 부서(전략기획·재무·운영지원·임상 등)가 해온 업무와 보유한 노션·Google Sheets·Slides·Docs·BigQuery 가공본·Looker Studio 대시보드를 한곳에서 파악합니다.",
                        "주제×연월 매트릭스에서 확보(정형 표)·분산(문서)·미수집 공백을 즉시 확인하고 클릭해 원천을 열어볼 수 있습니다.",
                    ],
                ),
                (
                    "이전 직장 참고자료 2중 잠금",
                    vec![
                        "이전 직장 참고자료는 소유자 본인(pkdkak1)에게만 허용되며, 기본 화면에서는 숨겨져 있습니다. 필요할 때만 상단 스위치를 켜서 조회하세요.",
                    ],
                ),
            ],
        )),
        _ => None,
    }
}

pub fn render_help_dialog(help_key: Option<&str>) -> String {
    let Some(key) = help_key else {
        return String::new();
    };
    let Some((title, sections)) = help_content(key) else {
        return String::new();
    };
    let mut body_html = String::new();
    for (heading, items) in sections {
        if !heading.is_empty() {
            let _ = write!(
                body_html,
                r##"<h3 class="help-dialog__title">{}</h3>"##,
                escape_html(heading)
            );
        }
        body_html.push_str(r##"<ul class="help-dialog__list">"##);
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

pub fn render_document_trash_dialogs() -> &'static str {
    r##"<dialog id="document-trash-dialog" class="modal modal--form" aria-labelledby="document-trash-title">
  <div class="modal__head"><h2 id="document-trash-title" class="modal__title">휴지통으로 옮기기</h2></div>
  <div class="modal__body">
    <p id="document-trash-lead"></p>
    <ul id="document-trash-items"></ul>
    <p class="help">선택한 문서의 하위 문서도 함께 이동합니다. 30일 동안 휴지통에서 복원할 수 있습니다.</p>
    <p id="document-trash-msg" class="notice" role="status"></p>
  </div>
  <div class="modal__foot">
    <button type="button" class="btn btn--quiet" id="document-trash-cancel">취소</button>
    <button type="button" class="btn" id="document-trash-confirm">휴지통으로 옮기기</button>
  </div>
</dialog>
<dialog id="document-trash-results" class="modal modal--form" aria-label="문서 휴지통 진행">
  <section id="document-trash-panel" hidden>
    <div class="modal__head"><h2 id="document-trash-progress-title" class="modal__title" tabindex="-1"></h2></div>
    <div class="modal__body">
      <table class="upload-status"><thead><tr><th>문서</th><th>결과</th></tr></thead><tbody id="document-trash-body"></tbody></table>
      <div id="document-trash-stop" hidden>
        <p id="document-trash-stop-text" role="status"></p>
        <a id="document-trash-login" target="_blank" rel="noopener" href="/tbox/login" hidden>로그인 화면 열기</a>
        <button class="btn" id="document-trash-resume" type="button">이어서 하기</button>
      </div>
      <p id="document-trash-summary" role="status"></p>
    </div>
    <div class="modal__foot">
      <button class="btn btn--quiet" id="document-trash-undo" type="button" hidden>되돌리기</button>
      <button class="btn btn--quiet" id="document-trash-close" type="button">닫기</button>
    </div>
  </section>
</dialog>"##
}

pub fn render_usage_guide_fragment(assets_dir: &Path) -> String {
    let guide_css = escape_html(&asset_url(assets_dir, "usage-guide.css"));
    let guide_js = escape_html(&asset_url(assets_dir, "usage-guide.js"));
    format!(
        r##"<link rel="stylesheet" href="{guide_css}">
<div id="usage-guide-root" data-base="/community" data-app-base="/tbox">
  <button class="usage-guide-launch" type="button" data-usage-guide-open aria-label="사용 안내 열기">? <span>사용 안내</span></button>
  <p class="usage-guide-notice" id="usage-guide-notice" role="status" hidden></p>
</div>
<script defer src="{guide_js}"></script>"##
    )
}

pub fn render_moa_usage_guide(is_community: bool, can_write: bool) -> String {
    let summary_title = if is_community {
        "문서와 업무 시작 안내"
    } else {
        "자료실 시작 안내"
    };
    let mark_mod = if is_community { "community" } else { "tbox" };
    let icon_svg = render_moa_icon(if is_community { "work" } else { "library" });
    let kicker = if is_community {
        "함께 이야기하고, 함께 기록해요"
    } else {
        "필요한 자료를, 필요할 때 바로"
    };
    let heading = if is_community {
        "여기서 무엇을 해 볼까요?"
    } else {
        "우리 팀의 파일을 한곳에."
    };
    let cards = if is_community {
        let actions = if can_write {
            r##"<button class="btn btn--small" type="button" data-moa-action="community-new">새 문서 작성 ↗</button><button class="btn btn--quiet btn--small" type="button" data-moa-action="community-template-new">양식으로 시작</button>"##
        } else {
            r##"<a class="btn btn--quiet btn--small" href="#moa-my-documents">볼 수 있는 문서로 ↓</a>"##
        };
        format!(
            r##"<article class="moa-purpose-card"><span class="moa-purpose-step">01 · 게시판에 글 올리기</span><h3>소식 읽고, 궁금한 것 묻기</h3><p>공지, 일상의 발견, 동료에게 묻고 싶은 질문까지. 게시판에서 함께 이야기해요.</p><div id="moa-board-doors" class="moa-board-doors" aria-label="볼 수 있는 게시판"><span class="moa-muted">게시판을 불러오는 중…</span></div></article>
    <article class="moa-purpose-card"><span class="moa-purpose-step">02 · 기록 남기기</span><h3>메모를 쓸모 있는 문서로</h3><p>회의 메모, 업무 방법, 인수인계를 남겨요. 내 문서에서 시작하고 공개 범위를 정해 함께 보세요.</p><div class="moa-purpose-actions">{actions}</div></article>
    <article class="moa-purpose-card"><span class="moa-purpose-step">03 · 함께 진행하기</span><h3>할 일과 진행 상황 챙기기</h3><p>문서에 할 일을 적고, 담당자·기한·진행 상태를 정하세요. 「내 작업」에서 다시 모아 볼 수 있어요.</p><a class="btn btn--quiet btn--small" href="/community/my-tasks">내 작업 보기 ↗</a></article>"##
        )
    } else {
        r##"<article class="moa-purpose-card"><span class="moa-purpose-step">01 · 보관하기</span><h3>문서·사진·파일 올리기</h3><p>원하는 폴더를 열고 파일을 올려요. 파일 설명과 볼 수 있는 범위를 함께 정하면 찾기 쉬워집니다.</p><button class="btn btn--small" type="button" data-moa-action="upload-toggle">파일 올리기 ↑</button></article>
    <article class="moa-purpose-card"><span class="moa-purpose-step">02 · 찾아보기</span><h3>필요한 파일 빠르게 찾기</h3><p>이름이나 설명으로 검색하고 내용을 미리 보세요. 자주 쓰는 파일에 별을 달면 즐겨찾기에 모입니다.</p><button class="btn btn--quiet btn--small" type="button" data-moa-action="search-q">파일 검색하기 ↗</button></article>
    <article class="moa-purpose-card"><span class="moa-purpose-step">03 · 전달하기</span><h3>동료에게 자료 공유하기</h3><p>파일의 작업 메뉴에서 ‘공유 링크 만들기’를 선택하세요. 공유할 수 있는 파일에만 표시됩니다.</p><button class="btn btn--quiet btn--small" type="button" data-moa-action="moa-file-list">내 파일에서 시작 ↓</button></article>"##
            .to_string()
    };
    let (tip, cross_href, cross_label) = if is_community {
        (
            "문서는 한 장의 메모부터 시작해도 좋아요. 표·할 일·파일 링크가 필요해질 때 블록을 더하세요.",
            "/tbox/",
            "파일을 보관할 자료실로 가기",
        )
    } else {
        (
            "파일 자체는 자료실에, 파일에 대한 설명·질문·논의는 업무 문서에 모으면 함께 찾기 쉬워요.",
            "/community/",
            "설명과 논의를 남길 업무로 가기",
        )
    };
    format!(
        r##"<details class="moa-purpose" aria-labelledby="moa-purpose-title">
  <summary class="moa-purpose-heading">
    <span id="moa-purpose-title">{summary_title}</span>
    <span class="muted">사용 방법</span>
  </summary>
  <div class="moa-purpose-heading">
    <span class="moa-purpose-mark moa-module-mark--{mark_mod}">{icon_svg}</span>
    <div><p class="moa-kicker">{kicker}</p><h2>{heading}</h2></div>
  </div>
  <div class="moa-purpose-grid">
  {cards}
  </div>
  <details class="moa-use-recipes"><summary>이렇게 함께 쓰면 더 편해요 <span>실제 활용 예시 3가지</span></summary>
    <div class="moa-recipe-grid">
      <article><h3>회의 한 번, 기록 한 장</h3><p>업무에 회의 메모 작성 → 결정 사항과 할 일 정리 → 담당자·기한 설정 → 다음 회의에 이어 보기.</p></article>
      <article><h3>자료와 설명을 함께 전달</h3><p>자료실에 파일 보관 → 업무 문서에 사용 방법과 파일 링크 정리 → 필요한 사람에게 문서 공유.</p></article>
      <article><h3>다음 사람을 위한 인수인계</h3><p>업무 문서에 일의 순서와 체크리스트 작성 → 관련 자료 연결 → 함께 확인하고 문서의 인계 기능으로 담당 변경.</p></article>
    </div>
    <p class="moa-usage-tip">{tip}</p>
    <a href="{cross_href}">{cross_label} ↗</a>
  </details>
</details>"##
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
    for app in apps.iter().filter(|a| a.visible_to_role(&user.role)) {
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
    let admin_hidden = if user.can_admin { "" } else { " hidden" };
    let cur_admin = if active_nav == "admin" { r#" aria-current="page""# } else { "" };
    let cur_servers = if active_nav == "admin-servers" { r#" aria-current="page""# } else { "" };
    let _ = write!(
        apps_list,
        r##"<li><a id="menu-admin" class="app-menu__app" href="/tbox/admin"{admin_hidden}{cur_admin}><span class="app-menu__icon icon" data-icon="lock"></span><span class="app-menu__text"><span class="app-menu__name">관리자 페이지</span><span class="app-menu__desc">계정 · 조직 · 감사</span></span></a></li><li><a id="menu-admin-servers" class="app-menu__app" href="/tbox/admin/servers"{admin_hidden}{cur_servers}><span class="app-menu__icon icon" data-icon="shield"></span><span class="app-menu__text"><span class="app-menu__name">서버 · 워치독</span><span class="app-menu__desc">서버 · 도커 · 보안 · 워치독</span></span></a></li>"##
    );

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
            <li><a class="app-menu__app" href="/"{cur_home}><span class="app-menu__icon icon" data-icon="home"></span><span class="app-menu__text"><span class="app-menu__name">모아 홈</span><span class="app-menu__desc">검색과 바로가기</span></span></a></li>
            <li><button class="app-menu__app" type="button" data-open-app-grid aria-controls="app-grid"><span class="app-menu__icon icon" data-icon="grid"></span><span class="app-menu__text"><span class="app-menu__name">앱 전환</span><span class="app-menu__desc">모든 모아 서비스 이동</span></span></button></li>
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

fn is_allowed_page_css(rel: &str) -> bool {
    matches!(
        rel,
        "community/community.css"
            | "community/memories.css"
            | "community/overview.css"
            | "community/travel-plans.css"
            | "community/whiteboard.css"
            | "community/vendor/excalidraw/editor.css"
            | "fpa.css"
            | "ops.css"
            | "review.css"
            | "sql.css"
            | "atlas.css"
            | "atlas-dashboard.css"
            | "atlas-workbook.css"
            | "mhub.css"
    )
}

fn is_valid_palette_ver(v: &str) -> bool {
    v.len() == 12 && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_valid_project_color(c: &str) -> bool {
    matches!(c, "peach" | "lilac" | "mint" | "sand")
}

pub fn render_canonical_shell(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    body: &str,
) -> String {
    render_module_shell(
        assets_dir,
        repo_root,
        prefs,
        user,
        opts,
        &ModuleShellExtra::default(),
        body,
    )
}

fn render_sidebar_moa_apps(
    user: &PageUser,
    active_nav: &str,
    current_app: &str,
    repo_root: &Path,
) -> String {
    let apps = load_apps(repo_root);
    let mut items = String::from(
        r##"        <a class="nav__item" href="/" data-tip="모아 홈"><span class="icon" data-icon="home"></span><span>모아 홈</span></a>"##,
    );
    for app in apps
        .iter()
        .filter(|a| a.visible_to_role(&user.role) && a.status != "soon")
    {
        let is_cur = app.key == current_app
            && active_nav != "admin"
            && active_nav != "admin-servers";
        let cls = if is_cur { "nav__item is-active" } else { "nav__item" };
        let cur_attr = if is_cur { r#" aria-current="page""# } else { "" };
        let path = escape_html(&app.path);
        let name = escape_html(&app.name);
        let icon = escape_html(if app.icon.is_empty() { "grid" } else { &app.icon });
        let _ = write!(
            items,
            "\n        <a class=\"{cls}\" href=\"{path}\"{cur_attr} data-tip=\"{name}\"><span class=\"icon\" data-icon=\"{icon}\"></span><span>{name}</span></a>"
        );
    }
    if user.can_admin {
        let adm_cur = active_nav == "admin";
        let adm_cls = if adm_cur { "nav__item is-active" } else { "nav__item" };
        let adm_attr = if adm_cur { r#" aria-current="page""# } else { "" };
        let srv_cur = active_nav == "admin-servers";
        let srv_cls = if srv_cur { "nav__item is-active" } else { "nav__item" };
        let srv_attr = if srv_cur { r#" aria-current="page""# } else { "" };
        let _ = write!(
            items,
            "\n        <a class=\"{adm_cls}\" href=\"/tbox/admin\"{adm_attr} data-tip=\"관리자 페이지\"><span class=\"icon\" data-icon=\"lock\"></span><span>관리자 페이지</span></a>\n        <a class=\"{srv_cls}\" href=\"/tbox/admin/servers\"{srv_attr} data-tip=\"서버 · 워치독\"><span class=\"icon\" data-icon=\"shield\"></span><span>서버 · 워치독</span></a>"
        );
    }
    format!(
        r##"    <details id="nav-moa-apps-group" class="sidebar-apps">
      <summary class="nav-title sidebar-apps__summary"><span>모아 서비스</span><span class="icon" data-icon="chevron"></span></summary>
      <nav class="nav" aria-label="모아 전체 서비스">
{items}
      </nav>
    </details>"##
    )
}

pub fn render_module_shell(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    opts: &ShellOptions<'_>,
    extra: &ModuleShellExtra<'_>,
    body: &str,
) -> String {
    let apps = load_apps(repo_root);
    let current_key = match extra.module {
        ShellModule::Tbox => "tbox",
        ShellModule::Community => "community",
        ShellModule::Story => "story",
        ShellModule::Fpa => "fpa",
        ShellModule::Review => "review",
        ShellModule::Sql => "sql",
        ShellModule::Atlas => "atlas",
        ShellModule::Hub => "hub",
    };
    let (default_here_name, default_icon) = match extra.module {
        ShellModule::Tbox => ("자료실", "library"),
        ShellModule::Community => ("업무", "work"),
        ShellModule::Story => ("이야기", "community"),
        ShellModule::Fpa => ("경영통계", "fpa"),
        ShellModule::Review => ("문서 리뷰", "review"),
        ShellModule::Sql => ("SQL 워크벤치", "sql"),
        ShellModule::Atlas => ("데이터 지도", "atlas"),
        ShellModule::Hub => ("통합 메신저", "messages"),
    };
    let mut here_name = default_here_name.to_string();
    let mut brand_icon_key = default_icon.to_string();
    for app in &apps {
        if app.key == current_key {
            here_name = app.name.clone();
            brand_icon_key = app.icon.clone();
        }
    }
    let cafe_area = extra.module == ShellModule::Community && extra.cafe_area;
    let brand_name = if cafe_area {
        brand_icon_key = "spaces".to_string();
        "우리 공간".to_string()
    } else {
        format!("모아 {here_name}")
    };
    let mark_key = if matches!(
        extra.module,
        ShellModule::Tbox
            | ShellModule::Fpa
            | ShellModule::Review
            | ShellModule::Sql
            | ShellModule::Atlas
            | ShellModule::Hub
    ) {
        "tbox"
    } else {
        "community"
    };
    let tools_current_app = if cafe_area {
        "spaces"
    } else {
        current_key
    };
    let brand_href = if cafe_area {
        "/community/cafe"
    } else {
        match extra.module {
            ShellModule::Community => "/community/",
            ShellModule::Story => "/community/memories",
            ShellModule::Tbox => "/tbox/",
            ShellModule::Fpa => "/fpa/",
            ShellModule::Review => "/review/",
            ShellModule::Sql => "/sql/",
            ShellModule::Atlas => "/atlas/",
            ShellModule::Hub => "/hub/",
        }
    };
    let brand_aria_target = if cafe_area {
        "우리 공간"
    } else {
        here_name.as_str()
    };

    let title = escape_html(opts.title);
    let brand_name_esc = escape_html(&brand_name);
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

    let mut page_css_tags = String::new();
    let mut seen_css = Vec::<&str>::new();
    for &rel in extra.page_css {
        if is_allowed_page_css(rel) && !seen_css.contains(&rel) {
            seen_css.push(rel);
            let _ = writeln!(
                page_css_tags,
                r##"<link rel="stylesheet" href="{}">"##,
                asset_url(assets_dir, rel)
            );
        }
    }

    let palette_tag = match extra.palette_ver {
        Some(v) if extra.module != ShellModule::Tbox && is_valid_palette_ver(v) => {
            format!(r##"<link id="palette-css" rel="stylesheet" href="/community/palette.css?v={v}">"##)
        }
        _ => String::new(),
    };

    let editor_module_tag = if extra.module == ShellModule::Community {
        format!(
            r##"<script type="module" src="{}"></script>"##,
            asset_url(assets_dir, "community/editor.js")
        )
    } else {
        String::new()
    };

    let moa_usage_tag = if matches!(opts.page_key, "files" | "community-home") {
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

    let mut extra_defer_tags = String::new();
    for &rel in extra.extra_defer_scripts {
        let _ = writeln!(
            extra_defer_tags,
            r##"<script defer src="{}"></script>"##,
            asset_url(assets_dir, rel)
        );
    }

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

    let data_service = match extra.module {
        ShellModule::Community => "work",
        ShellModule::Story => "story",
        ShellModule::Tbox => "library",
        ShellModule::Fpa => "fpa",
        ShellModule::Review => "review",
        ShellModule::Sql => "sql",
        ShellModule::Atlas => "atlas",
        ShellModule::Hub => "hub",
    };
    let page_kind_attr = match extra.page_kind {
        Some(k) if matches!(k, "project" | "task" | "doc") => format!(r#" data-page-kind="{k}""#),
        _ => String::new(),
    };
    let comm_base_attr = if matches!(
        extra.module,
        ShellModule::Tbox
            | ShellModule::Fpa
            | ShellModule::Review
            | ShellModule::Sql
            | ShellModule::Atlas
            | ShellModule::Hub
    ) {
        ""
    } else {
        r#" data-community-base="/community""#
    };
    let cafe_attr = if cafe_area { r#" data-area="cafe""# } else { "" };

    let nav_cls = |k: &str| {
        if opts.active_nav == k {
            "nav__item is-active"
        } else {
            "nav__item"
        }
    };
    let brand_icon = render_moa_icon(&brand_icon_key);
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
    let can_community_write = user.role != "Guest";
    let can_messenger = can_community_write && !opts.acting;
    let appbar_messenger = if can_messenger {
        r##"<button id="appbar-messenger" class="btn btn--icon btn--plain" type="button" data-messenger-open aria-haspopup="dialog" aria-controls="messenger-window" aria-expanded="false" aria-label="메신저"><span class="icon" data-icon="messages"></span><span class="badge badge--internal" data-message-unread hidden></span></button>"##
    } else {
        r##"<a id="appbar-messenger" class="btn btn--icon btn--plain" href="/tbox/messages" aria-label="메신저 이용 안내"><span class="icon" data-icon="messages"></span></a>"##
    };
    let appbar_bell = if extra.module == ShellModule::Community {
        r##"
      <button id="appbar-bell" class="btn btn--icon btn--plain" type="button" aria-haspopup="dialog" aria-label="알림">
        <span class="icon" data-icon="bell"></span><span id="appbar-bell-count" class="badge badge--internal" hidden></span>
      </button>"##
    } else {
        ""
    };

    let sidebar_nav_html = match extra.module {
        ShellModule::Community if cafe_area => {
            let cls_cafe = nav_cls("community-cafe");
            let cur_cafe = if opts.active_nav == "community-cafe" {
                r#" aria-current="page""#
            } else {
                ""
            };
            let cls_reports = nav_cls("community-reports");
            let cls_reqs = nav_cls("community-board-requests");
            format!(
                r##"    <nav class="nav" aria-label="우리 공간">
      <a id="nav-cafe-home" class="{cls_cafe}" href="/community/cafe"{cur_cafe} data-tip="우리 공간"><span class="icon" data-icon="home"></span><span>우리 공간</span></a>
      <button id="nav-community-bell" class="nav__item" type="button" aria-haspopup="dialog" data-tip="받은 알림">
        <span class="icon" data-icon="bell"></span><span>받은 알림</span>
        <span id="nav-community-bell-count" class="badge badge--internal" hidden></span>
      </button>
    </nav>
    <button id="nav-search" class="nav__item nav-search" type="button" aria-haspopup="dialog" data-tip="검색">
      <span class="icon" data-icon="search"></span><span>검색</span><kbd class="nav-search__key">Ctrl K</kbd>
    </button>
    <dialog id="notify-dialog" class="modal modal--form modal--stack" aria-labelledby="notify-title">
      <div class="modal__head">
        <h2 id="notify-title" class="modal__title">받은 알림</h2>
        <button class="btn btn--icon btn--plain" type="button" data-notify-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="notify-msg" class="msg" role="alert" aria-live="polite"></p>
        <ul id="notify-list" class="list" aria-label="알림 목록"></ul>
        <p id="notify-empty" class="muted" hidden>알림이 없습니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-notify-close>닫기</button>
        <button id="notify-all-read" class="btn" type="button">모두 읽음</button>
      </div>
    </dialog>
    <details id="nav-community-boards-group" data-sidebar-group open>
    <summary id="nav-community-board-title" class="nav-title" hidden>카페 게시판</summary>
    <nav id="nav-community-boards" class="nav" aria-label="카페 게시판" hidden></nav>
    </details>
    <div id="nav-cafe-admin" hidden>
      <p class="nav-title">관리</p>
      <nav class="nav" aria-label="카페 관리">
        <a id="nav-cafe-reports" class="{cls_reports}" href="/community/reports" data-tip="신고함"><span class="icon" data-icon="shield"></span><span>신고함</span></a>
        <a id="nav-cafe-requests" class="{cls_reqs}" href="/community/board-requests" data-tip="게시판 요청"><span class="icon" data-icon="plus"></span><span>게시판 요청</span></a>
      </nav>
    </div>
    <template id="tpl-icon-star"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m12 2.5 2.9 5.9 6.5.9-4.7 4.6 1.1 6.5L12 17.3l-5.8 3.1 1.1-6.5-4.7-4.6 6.5-.9z"/></svg></template>
    <template id="tpl-icon-star-fill"><svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m12 2.5 2.9 5.9 6.5.9-4.7 4.6 1.1 6.5L12 17.3l-5.8 3.1 1.1-6.5-4.7-4.6 6.5-.9z"/></svg></template>"##
            )
        }
        ShellModule::Community => {
            let new_menu = if can_community_write {
                r##"    <details id="nav-new-menu" class="menu">
      <summary class="btn" data-tip="새로 만들기"><span class="icon" data-icon="plus"></span><span>새로 만들기</span></summary>
      <div class="menu__list">
        <button id="nav-new-task" class="menu__item" type="button" hidden><span class="icon" data-icon="check"></span><span>작업</span></button>
        <button id="nav-new-project" class="menu__item" type="button" hidden><span class="icon" data-icon="work"></span><span>프로젝트</span></button>
        <button id="nav-community-new" class="menu__item" type="button"><span class="icon" data-icon="files"></span><span>문서</span></button>
      </div>
    </details>
"##
            } else {
                ""
            };
            let cls_overview = nav_cls("community-overview");
            let cls_today = nav_cls("community-today");
            let cls_inbox = nav_cls("community-inbox");
            let cls_home = nav_cls("community-home");
            let projects_shown = !extra.sidebar_projects.is_empty() || can_community_write;
            let projects_hidden = if projects_shown { "" } else { " hidden" };
            let mut projects_html = String::new();
            for p in extra.sidebar_projects {
                let pid = escape_html(&p.id);
                let ptitle = escape_html(&p.title);
                let color_cls = match p.color.as_deref() {
                    Some(c) if is_valid_project_color(c) => format!(" moa-{c}"),
                    _ => String::new(),
                };
                let del_attr = if p.can_delete { "true" } else { "false" };
                let purpose = if p.purpose == "my_tasks" {
                    "my_tasks"
                } else {
                    "project"
                };
                let _ = writeln!(
                    projects_html,
                    r##"      <a class="nav__item" href="/community/p/{pid}" data-project-id="{pid}" data-can-delete="{del_attr}" data-project-purpose="{purpose}"><span class="task-color{color_cls}" aria-hidden="true"></span><span>{ptitle}</span></a>"##
                );
            }
            let all_projects_link = if extra.sidebar_projects_more {
                r##"      <a id="nav-work-all-projects" class="nav__item" href="/community/#work-projects"><span class="icon" data-icon="log"></span><span>모든 프로젝트</span></a>
"##
            } else {
                ""
            };
            let new_project_btn = if can_community_write {
                r##"      <button id="nav-work-new-project" class="nav__item" type="button" data-work-new-project aria-haspopup="dialog"><span class="icon" data-icon="plus"></span><span>프로젝트</span></button>
"##
            } else {
                ""
            };
            let write_hidden = if can_community_write { "" } else { " hidden" };

            format!(
                r##"{new_menu}    <nav class="nav" aria-label="업무">
      <a id="nav-work-home" class="{cls_overview}" href="/community/" data-tip="업무 홈"><span class="icon" data-icon="home"></span><span>업무 홈</span></a>
      <a id="nav-work-my-tasks" class="{cls_today}" href="/community/my-tasks" data-tip="내 작업"><span class="icon" data-icon="check"></span><span>내 작업</span></a>
      <a id="nav-work-inbox" class="{cls_inbox}" href="/community/inbox" data-tip="수신함">
        <span class="icon" data-icon="inbox"></span><span>수신함</span>
        <span id="nav-work-inbox-count" class="badge badge--internal" hidden></span>
      </a>
      <button id="nav-community-bell" class="nav__item" type="button" aria-haspopup="dialog" data-tip="빠른 알림">
        <span class="icon" data-icon="bell"></span><span>빠른 알림</span>
        <span id="nav-community-bell-count" class="badge badge--internal" hidden></span>
      </button>
    </nav>
    <button id="nav-search" class="nav__item nav-search" type="button" aria-haspopup="dialog" data-tip="검색">
      <span class="icon" data-icon="search"></span><span>검색</span><kbd class="nav-search__key">Ctrl K</kbd>
    </button>
    <dialog id="notify-dialog" class="modal modal--form modal--stack" aria-labelledby="notify-title">
      <div class="modal__head">
        <h2 id="notify-title" class="modal__title">받은 알림</h2>
        <button class="btn btn--icon btn--plain" type="button" data-notify-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="notify-msg" class="msg" role="alert" aria-live="polite"></p>
        <ul id="notify-list" class="list" aria-label="알림 목록"></ul>
        <p id="notify-empty" class="muted" hidden>알림이 없습니다.</p>
      </div>
      <div class="form-actions">
        <button class="btn btn--quiet" type="button" data-notify-close>닫기</button>
        <button id="notify-all-read" class="btn" type="button">모두 읽음</button>
      </div>
    </dialog>
    <div class="sidebar-document-tools">
      <button type="button" class="btn btn--small btn--quiet" id="sidebar-document-select" aria-pressed="false">문서 선택</button>
      <div id="sidebar-document-selection" hidden>
        <span id="sidebar-document-count" aria-live="polite">0개 선택</span>
        <button type="button" class="btn btn--small btn--quiet" id="sidebar-document-all">보이는 문서 전체 선택</button>
        <button type="button" class="btn btn--small btn--quiet" id="sidebar-document-clear">선택 해제</button>
        <button type="button" class="btn btn--small btn--quiet" id="sidebar-document-trash" disabled>선택 휴지통</button>
        <button type="button" class="btn btn--small btn--quiet" id="sidebar-document-done">완료</button>
        <p id="sidebar-document-note" class="help" role="status">한 번에 100개까지 선택합니다.</p>
      </div>
    </div>
    <details id="nav-community-fav-box" data-sidebar-group open hidden>
      <summary class="nav-title">즐겨찾기</summary>
      <nav id="nav-community-fav" class="nav" aria-label="즐겨찾기"></nav>
    </details>
    <details id="nav-community-recent-group" data-sidebar-group>
    <summary id="nav-community-recent-title" class="nav-title" hidden>최근</summary>
    <nav id="nav-community-recent" class="nav" aria-label="최근 본 페이지" hidden></nav>
    </details>
    <dialog id="recent-dialog" class="modal modal--form modal--stack" aria-labelledby="recent-title">
      <div class="modal__head">
        <h2 id="recent-title" class="modal__title">최근 본 페이지</h2>
        <button class="btn btn--icon btn--plain" type="button" data-recent-close aria-label="닫기">
          <span class="icon" data-icon="x"></span>
        </button>
      </div>
      <div class="modal__body">
        <p id="recent-msg" class="msg" role="alert" aria-live="polite"></p>
        <p class="help">내가 연 페이지가 최근 것부터 50개까지 남습니다. 지금 볼 수 없게 된 페이지는 목록에 나오지 않습니다. 지워도 조회수·이력은 그대로입니다.</p>
        <ul id="recent-list" class="list" aria-label="최근 본 페이지 목록"></ul>
        <p id="recent-empty" class="muted" hidden>최근 본 페이지가 없습니다.</p>
      </div>
      <div class="form-actions">
        <button id="recent-clear" class="btn btn--danger" type="button">최근 기록 지우기</button>
        <button class="btn btn--quiet" type="button" data-recent-close>닫기</button>
      </div>
    </dialog>
    <details id="nav-work-projects-group" data-sidebar-group>
    <summary id="nav-work-projects-title" class="nav-title"{projects_hidden}>프로젝트</summary>
    <nav id="nav-work-projects" class="nav" aria-label="프로젝트"{projects_hidden}>
{projects_html}{all_projects_link}{new_project_btn}    </nav>
    </details>
    <details id="nav-work-portfolios-group" data-sidebar-group open>
    <summary id="nav-work-portfolios-title" class="nav-title" hidden>포트폴리오</summary>
    <nav id="nav-work-portfolios" class="nav" aria-label="포트폴리오" hidden></nav>
    </details>
    <details id="nav-community-teams-group" data-sidebar-group open>
    <summary id="nav-community-team-title" class="nav-title" hidden>팀</summary>
    <nav id="nav-community-teams" class="nav" aria-label="팀 공간" hidden></nav>
    </details>
    <details id="nav-community-documents-box" data-sidebar-group>
    <summary class="nav-title">문서</summary>
    <nav class="nav" aria-label="문서">
      <a id="nav-community-home" class="{cls_home}" href="/community/workspace">
        <span class="icon" data-icon="files"></span><span>내 문서</span>
      </a>
      <div id="nav-community-tree" class="nav-tree-box"></div>
      <a class="nav__item" href="/community/procedures"><span class="icon" data-icon="log"></span><span>절차서</span></a>
    </nav>
    </details>
    <details id="nav-community-boards-group" data-sidebar-group open>
    <summary id="nav-community-board-title" class="nav-title" hidden>게시판</summary>
    <nav id="nav-community-boards" class="nav" aria-label="게시판" hidden></nav>
    </details>
    <details id="nav-community-shared-group" data-sidebar-group open>
    <summary id="nav-community-shared-title" class="nav-title" hidden>공유받은 페이지</summary>
    <nav id="nav-community-shared" class="nav" aria-label="공유받은 페이지" hidden></nav>
    </details>
    <details id="nav-community-more-box" data-sidebar-group>
      <summary class="nav-title">더보기</summary>
      <nav class="nav" aria-label="더보기">
        <a class="nav__item" href="/community/automations"><span class="icon" data-icon="log"></span><span>자동 작업</span></a>
        <a class="nav__item" href="/community/suggestions"{write_hidden}><span class="icon" data-icon="files"></span><span>내 제안</span></a>
        <a class="nav__item" href="/community/integrations"><span class="icon" data-icon="link"></span><span>공유·연동 설정</span></a>
        <a class="nav__item" href="/community/ai" hidden><span class="icon" data-icon="assistant"></span><span>문서 AI</span></a>
        <a id="nav-community-trash" class="nav__item" href="/community/workspace?trash=1"{write_hidden}>
          <span class="icon" data-icon="trash"></span><span>내 휴지통</span>
        </a>
      </nav>
    </details>
    <template id="tpl-icon-star"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m12 2.5 2.9 5.9 6.5.9-4.7 4.6 1.1 6.5L12 17.3l-5.8 3.1 1.1-6.5-4.7-4.6 6.5-.9z"/></svg></template>
    <template id="tpl-icon-star-fill"><svg width="16" height="16" viewBox="0 0 24 24" fill="currentColor" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m12 2.5 2.9 5.9 6.5.9-4.7 4.6 1.1 6.5L12 17.3l-5.8 3.1 1.1-6.5-4.7-4.6 6.5-.9z"/></svg></template>"##
            )
        }
        ShellModule::Story => {
            let story_new = if can_community_write {
                r##"    <button id="nav-story-new" class="btn" type="button" data-story-compose aria-haspopup="dialog" aria-controls="compose-dialog" data-tip="새 이야기"><span class="icon" data-icon="plus"></span><span>새 이야기</span></button>
"##
            } else {
                ""
            };
            let travel_link = if can_community_write {
                r##"      <a id="nav-story-travel" class="nav__item" href="/community/memories?travel=1" data-tip="여행 계획"><span class="icon" data-icon="log"></span><span>여행 계획</span></a>
"##
            } else {
                ""
            };
            format!(
                r##"{story_new}    <nav class="nav" aria-label="이야기">
      <a class="nav__item" data-thread-nav="feed" href="/community/memories" data-tip="팔로잉 스레드"><span class="icon" data-icon="home"></span><span>팔로잉 스레드</span></a>
      <a class="nav__item" data-thread-nav="mine" href="/community/memories?view=mine" data-tip="나의 스레드"><span class="icon" data-icon="users"></span><span>나의 스레드</span></a>
      <a class="nav__item" data-thread-nav="discover" href="/community/memories?view=discover" data-tip="새로운 이야기 발견"><span class="icon" data-icon="search"></span><span>새로운 이야기 발견</span></a>
{travel_link}    </nav>
    <button id="nav-search" class="nav__item nav-search" type="button" aria-haspopup="dialog" data-tip="검색">
      <span class="icon" data-icon="search"></span><span>검색</span><kbd class="nav-search__key">Ctrl K</kbd>
    </button>"##
            )
        }
        ShellModule::Fpa => r##"    <button id="nav-search" class="nav__item nav-search" type="button" aria-haspopup="dialog" data-tip="검색"><span class="icon" data-icon="search"></span><span>검색</span><kbd class="nav-search__key">Ctrl K</kbd></button>
    <p class="nav-title">경영통계</p>
    <nav class="nav" aria-label="경영통계 보기" data-fpa-sidebar>
      <a class="nav__item is-active" href="#overview" data-fpa-nav="overview" data-tip="전사 경영 요약"><span class="icon" data-icon="home"></span><span>전사 경영 요약</span></a>
      <a class="nav__item" href="#sim" data-fpa-nav="sim" data-tip="6개월 추정손익"><span class="icon" data-icon="edit"></span><span>6개월 추정손익</span></a>
      <a class="nav__item" href="#pl" data-fpa-nav="pl" data-tip="손익 · 수익성"><span class="icon" data-icon="log"></span><span>손익 · 수익성</span></a>
      <a class="nav__item" href="#cash" data-fpa-nav="cash" data-tip="자금 · 현금흐름"><span class="icon" data-icon="files"></span><span>자금 · 현금흐름</span></a>
      <a class="nav__item" href="#funnel" data-fpa-nav="funnel" data-tip="퍼널 · 마케팅"><span class="icon" data-icon="users"></span><span>퍼널 · 마케팅</span></a>
      <a class="nav__item" href="#health" data-fpa-nav="health" data-tip="자료 수집 현황"><span class="icon" data-icon="check"></span><span>자료 수집 현황</span></a>
    </nav>"##
            .to_string(),
        ShellModule::Review => {
            let cls_list = nav_cls("review-list");
            let upload_btn = if can_community_write {
                r##"    <button id="nav-review-upload" class="btn" type="button" data-review-upload-open data-tip="새 문서 업로드"><span class="icon" data-icon="plus"></span><span>새 문서 올리기</span></button>
"##
            } else {
                ""
            };
            format!(
                r##"{upload_btn}    <nav class="nav" aria-label="문서 리뷰">
      <a id="nav-review-list" class="{cls_list}" href="/review/" data-tip="전체 목록"><span class="icon" data-icon="review"></span><span>전체 문서</span></a>
      <a id="nav-review-mine" class="nav__item" href="/review/?scope=mine" data-tip="내가 올린 문서"><span class="icon" data-icon="files"></span><span>내가 올린 문서</span></a>
      <a id="nav-review-team" class="nav__item" href="/review/?scope=team" data-tip="우리 팀 문서"><span class="icon" data-icon="users"></span><span>우리 팀 문서</span></a>
      <a id="nav-review-company" class="nav__item" href="/review/?scope=company" data-tip="전사 공유 문서"><span class="icon" data-icon="home"></span><span>전사 공유 문서</span></a>
    </nav>
    <p class="nav-title">가져오기</p>
    <nav class="nav" aria-label="다른 앱에서 가져오기">
      <a class="nav__item" href="/tbox/" data-tip="자료실"><span class="icon" data-icon="library"></span><span>자료실에서 열기</span></a>
      <a class="nav__item" href="/community/workspace" data-tip="업무 문서"><span class="icon" data-icon="work"></span><span>업무 첨부에서 열기</span></a>
    </nav>"##
            )
        }
        ShellModule::Sql => {
            let cls_wb = nav_cls("sql-workbench");
            format!(
                r##"    <button id="nav-sql-new" class="btn" type="button" data-sql-action="new-asset" data-tip="새 SQL 자산 작성"><span class="icon" data-icon="plus"></span><span>새 SQL 자산</span></button>
    <nav class="nav" aria-label="SQL 워크벤치">
      <a id="nav-sql-workbench" class="{cls_wb}" href="#workbench" data-sql-tab="workbench" data-tip="로컬 SQL 실행기"><span class="icon" data-icon="sql"></span><span>SQL 워크벤치</span></a>
      <a id="nav-sql-library" class="nav__item" href="#library" data-sql-tab="library" data-tip="형식 무관 SQL 라이브러리"><span class="icon" data-icon="files"></span><span>SQL 라이브러리</span></a>
      <a id="nav-sql-pipelines" class="nav__item" href="#pipelines" data-sql-tab="pipelines" data-tip="4계층 오케스트레이션 DAG"><span class="icon" data-icon="org"></span><span>오케스트레이션 DAG</span></a>
      <a id="nav-sql-glossary" class="nav__item" href="#glossary" data-sql-tab="glossary" data-tip="병원 KPI · 용어 사전"><span class="icon" data-icon="log"></span><span>병원 KPI 사전</span></a>
      <a id="nav-sql-gcp" class="nav__item" href="#gcp" data-sql-tab="gcp" data-tip="BigQuery · LookML · Sheets 변환"><span class="icon" data-icon="link"></span><span>GCP · Looker 출력</span></a>
    </nav>
    <p class="nav-title">샌드박스 · 연계</p>
    <nav class="nav" aria-label="데이터 불러오기">
      <button id="nav-sql-load-hospital" class="nav__item" type="button" data-sql-action="load-hospital-sandbox" data-tip="가상 병원 데이터 5종 적재"><span class="icon" data-icon="check"></span><span>가상 병원 데이터 적재</span></button>
      <a class="nav__item" href="/tbox/" data-tip="자료실에서 CSV·XLSX 열기"><span class="icon" data-icon="library"></span><span>자료실</span></a>
      <a class="nav__item" href="/review/" data-tip="문서 리뷰로 리포트 검토"><span class="icon" data-icon="review"></span><span>문서 리뷰</span></a>
    </nav>"##
            )
        }
        ShellModule::Atlas => {
            let cls_atlas = nav_cls("atlas");
            format!(
                r##"    <button id="nav-atlas-new-wb" class="btn" type="button" data-atlas-action="new-workbook" data-tip="새 웹 엑셀"><span class="icon" data-icon="plus"></span><span>새 웹 엑셀</span></button>
    <p class="nav-title">현황 · 분석</p>
    <nav class="nav" aria-label="데이터 지도 현황">
      <a id="nav-atlas-workboard" class="{cls_atlas}" href="#workboard" data-atlas-tab="workboard" data-tip="업무 보드"><span class="icon" data-icon="check"></span><span>업무 보드</span></a>
      <a id="nav-atlas-rag" class="nav__item" href="#rag" data-atlas-tab="rag" data-tip="질의 · 보고서 (RAG)"><span class="icon" data-icon="assistant"></span><span>질의 · 보고서</span></a>
      <a id="nav-atlas-departments" class="nav__item" href="#departments" data-atlas-tab="departments" data-tip="부서별 지도"><span class="icon" data-icon="org"></span><span>부서별 지도</span></a>
      <a id="nav-atlas-coverage" class="nav__item" href="#coverage" data-atlas-tab="coverage" data-tip="'24~'26 커버리지"><span class="icon" data-icon="fpa"></span><span>커버리지</span></a>
    </nav>
    <p class="nav-title">문서 · 수집</p>
    <nav class="nav" aria-label="문서 편집 및 수집">
      <a id="nav-atlas-explorer" class="nav__item" href="#explorer" data-atlas-tab="explorer" data-tip="문서 · 웹 엑셀 편집"><span class="icon" data-icon="edit"></span><span>문서 · 웹 엑셀</span></a>
      <a id="nav-atlas-collector" class="nav__item" href="#collector" data-atlas-tab="collector" data-tip="데이터 수집기"><span class="icon" data-icon="upload"></span><span>데이터 수집기</span></a>
      <a id="nav-atlas-connectors" class="nav__item" href="#connectors" data-atlas-tab="connectors" data-tip="계보 · 커넥터"><span class="icon" data-icon="link"></span><span>계보 · 커넥터</span></a>
    </nav>"##
            )
        }
        ShellModule::Hub => {
            let cls_hub = nav_cls("hub");
            format!(
                r##"    <button id="nav-hub-sync" class="btn" type="button" data-hub-action="sync" data-tip="대화방 동기화"><span class="icon" data-icon="restore"></span><span>대화방 동기화</span></button>
    <p class="nav-title">브리핑 · 승인</p>
    <nav class="nav" aria-label="대표 브리핑 및 승인함">
      <button id="nav-hub-briefing" class="{cls_hub}" type="button" data-hub-view="briefing" aria-current="page" data-tip="실시간 대표 브리핑"><span class="icon" data-icon="assistant"></span><span>대표 브리핑</span><span class="badge badge--internal" data-hub-briefing-badge hidden></span></button>
      <button id="nav-hub-drafts" class="nav__item" type="button" data-hub-view="drafts" data-tip="승인 대기함 · 나와의 채팅"><span class="icon" data-icon="edit"></span><span>승인 대기함</span><span class="badge" data-hub-drafts-badge hidden></span></button>
    </nav>
    <p class="nav-title">메신저</p>
    <nav class="nav" aria-label="메신저 플랫폼">
      <button id="nav-hub-all" class="nav__item" type="button" data-hub-platform="all" data-tip="전체 대화"><span class="icon" data-icon="inbox"></span><span>전체 대화</span><span class="badge badge--internal" data-hub-unread="all" hidden></span></button>
      <button id="nav-hub-kakao" class="nav__item" type="button" data-hub-platform="kakao" data-tip="카카오톡 · Iris"><span class="icon" data-icon="messages"></span><span>카카오톡 · Iris</span><span class="badge badge--internal" data-hub-unread="kakao" hidden></span></button>
      <button id="nav-hub-telegram" class="nav__item" type="button" data-hub-platform="telegram" data-tip="텔레그램"><span class="icon" data-icon="community"></span><span>텔레그램</span><span class="badge badge--internal" data-hub-unread="telegram" hidden></span></button>
    </nav>
    <p class="nav-title">보기</p>
    <nav class="nav" aria-label="대화방 보기 필터">
      <button id="nav-hub-fav" class="nav__item" type="button" data-hub-scope="favorite" data-tip="즐겨찾기"><span class="icon" data-icon="check"></span><span>즐겨찾기</span><span class="badge" data-hub-fav-count hidden></span></button>
      <button id="nav-hub-unread" class="nav__item" type="button" data-hub-scope="unread" data-tip="안읽은 대화"><span class="icon" data-icon="bell"></span><span>안읽은 대화</span></button>
    </nav>
    <p class="nav-title">설정</p>
    <nav class="nav" aria-label="메신저 연결 설정">
      <button id="nav-hub-config" class="nav__item" type="button" data-hub-action="config" data-tip="연결 · 봇 설정"><span class="icon" data-icon="settings"></span><span>연결 · 봇 설정</span></button>
    </nav>"##
            )
        }
        ShellModule::Tbox => {
            let cls_files = nav_cls("files");
            let cls_programs = nav_cls("programs");
            let cls_trash = nav_cls("trash");
            let cls_settings = nav_cls("settings");
            let cls_activity = nav_cls("activity");
            let cls_admin = nav_cls("admin");
            let cls_servers = nav_cls("admin-servers");
            let cls_users = nav_cls("users");
            let cls_org = nav_cls("org");
            let cls_audit = nav_cls("audit");
            let cls_wiki = nav_cls("wiki");
            format!(
                r##"    <button id="nav-search" class="nav__item nav-search" type="button" aria-haspopup="dialog" data-tip="검색"><span class="icon" data-icon="search"></span><span>검색</span><kbd class="nav-search__key">Ctrl K</kbd></button>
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
        <a id="nav-admin-servers" class="{cls_servers}" href="/tbox/admin/servers" hidden><span class="icon" data-icon="shield"></span><span>서버 · 워치독</span></a>
        <a id="nav-users" class="{cls_users}" href="/tbox/users" hidden><span class="icon" data-icon="users"></span><span>계정 관리</span></a>
        <a id="nav-org" class="{cls_org}" href="/tbox/org" hidden><span class="icon" data-icon="org"></span><span>조직 · 권한</span></a>
        <a id="nav-admin-permissions" class="nav__item" href="/tbox/admin/permissions" hidden><span class="icon" data-icon="lock"></span><span>권한 매트릭스</span></a>
        <a id="nav-admin-fetch-hosts" class="nav__item" href="/tbox/admin/fetch-hosts" hidden><span class="icon" data-icon="link"></span><span>가져오기 허용 사이트</span></a>
        <a id="nav-audit" class="{cls_audit}" href="/tbox/audit" hidden><span class="icon" data-icon="log"></span><span>감사 로그</span></a>
        <a id="nav-trash" class="{cls_trash}" href="/tbox/trash" hidden><span class="icon" data-icon="trash"></span><span>휴지통</span></a>
        <a id="nav-wiki" class="{cls_wiki}" href="/tbox/wiki" hidden><span class="icon" data-icon="shield"></span><span>위키</span></a>
      </nav>
    </div>"##
            )
        }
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

    let sidebar_apps_html =
        render_sidebar_moa_apps(user, opts.active_nav, tools_current_app, repo_root);
    let shell_tools =
        render_shell_tools_for_app(user, opts.active_nav, tools_current_app, opts.acting, repo_root);
    let msg_bottom = if opts.msg_top {
        ""
    } else {
        r##"<p id="msg" class="msg" role="alert" aria-live="polite"></p>"##
    };
    let help_dialog = render_help_dialog(opts.help_key);
    let changelog_dialog = render_changelog_dialog(repo_root, user.can_admin);
    let design_dialog = render_design_dialog(prefs);
    let icons = render_icon_templates();
    let messenger_frag = if can_messenger {
        render_messenger_window(assets_dir, user.id, user.can_admin)
    } else {
        render_messenger_unavailable(assets_dir)
    };
    let doc_trash_frag = render_document_trash_dialogs();
    let usage_guide_frag = render_usage_guide_fragment(assets_dir);

    format!(
        r##"<!doctype html>
<html lang="ko"{html_attrs}{contrast_attr}>
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="color-scheme" content="light dark">
<title>{title} · {brand_name_esc}</title>
<link rel="icon" type="image/svg+xml" href="{favicon}">
<link rel="stylesheet" href="{app_css}">
{page_css_tags}{palette_tag}
{editor_module_tag}
<script defer src="{search_js}"></script>
{moa_usage_tag}
<script defer src="{passkey_js}"></script>
{manifest_head}
<link rel="stylesheet" href="{design_css}">
<link rel="stylesheet" href="{moa_css}">
<script defer src="{design_js}"></script>
</head>
<body{page_kind_attr} data-service="{data_service}" data-page="{page_key}" data-base="/tbox"{comm_base_attr}{cafe_attr}{sidebar_attr}>
<a class="skip" href="#main">본문으로 건너뛰기</a>
<div class="app">
  <header class="appbar">
    <button id="nav-toggle" class="btn btn--icon" type="button" aria-expanded="false" aria-controls="sidebar" aria-label="메뉴 열기"><span class="icon" data-icon="menu"></span></button>
    <button id="appbar-apps" class="appbar__brand" type="button" aria-controls="app-grid" aria-expanded="false" aria-label="{brand_name_esc} — 앱 전환">{brand_name_esc}<span class="icon" data-icon="chevron"></span></button>
    <span class="appbar__page">{title}</span>
    <span class="appbar__tools">
      <button id="appbar-search" class="btn btn--icon btn--plain" type="button" aria-haspopup="dialog" aria-controls="search-dialog" aria-label="검색"><span class="icon" data-icon="search"></span></button>
      {appbar_messenger}{appbar_bell}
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
      <a class="moa-brand-home" href="{brand_href}" aria-label="{brand_aria_target} 첫 화면으로"><span class="brand__mark moa-module-mark moa-module-mark--{mark_key}">{brand_icon}</span></a>
    </div>
{sidebar_nav_html}
{sidebar_apps_html}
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
{extra_defer_tags}{msg_bottom}
  </main>
</div>
{help_dialog}
{changelog_dialog}
{icons}
<script id="app-script" data-performance-version="{perf_ver}" data-files-version="{files_ver}" src="{app_js}"></script>
{alerts_js_tag}
{messenger_frag}
{doc_trash_frag}
{usage_guide_frag}
{design_dialog}
</body>
</html>"##
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn assert_canonical_shell_contract(html: &str) {
        assert!(html.contains(r#"<header class="appbar">"#));
        assert!(html.contains(r#"<dialog id="mobile-nav-dialog" class="mobile-nav-dialog""#));
        assert!(html.contains(r#"<aside id="sidebar" class="sidebar" hidden>"#));
        assert!(html.contains("design.css"));
        assert!(html.contains("moa.css"));
        assert!(html.contains("design.js"));
        assert!(html.contains("usage-guide.js"));

        assert!(!html.contains("app-rail"));
        assert!(!html.contains("skip-link"));
        assert!(!html.contains(r#"class="topbar""#));
        assert!(!html.contains("mobile-app-switcher"));
        assert!(!html.contains("comm-sidebar"));

        let mut seen = HashSet::new();
        let mut rest = html;
        while let Some(pos) = rest.find("id=\"") {
            let after = &rest[pos + 4..];
            if let Some(end) = after.find('"') {
                let id_val = &after[..end];
                assert!(
                    seen.insert(id_val.to_string()),
                    "duplicate id attribute in shell HTML: {id_val}"
                );
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
    }

    fn test_user(role: &str) -> PageUser {
        PageUser {
            id: 7,
            username: "tester".to_string(),
            display_name: Some("테스터".to_string()),
            role: role.to_string(),
            mfa_enabled: true,
            high_contrast: false,
            can_admin: role == "Admin",
        }
    }

    #[test]
    fn module_shell_renders_canonical_layout_for_all_three_apps() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let assets_dir = repo_root.join("public/assets");
        let prefs = DesignPrefs::default();
        let user = test_user("Employee");
        let projects = [ShellProjectItem {
            id: "11111111-1111-4111-8111-111111111111".to_string(),
            title: "테스트 프로젝트".to_string(),
            color: Some("peach".to_string()),
            purpose: "project".to_string(),
            can_delete: true,
        }];

        let tbox_html = render_module_shell(
            &assets_dir,
            &repo_root,
            &prefs,
            &user,
            &ShellOptions {
                title: "파일",
                active_nav: "files",
                page_key: "files",
                msg_top: false,
                help_key: Some("files"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra::default(),
            r#"<div id="files-body">ok</div>"#,
        );
        assert_canonical_shell_contract(&tbox_html);
        assert!(tbox_html.contains(r#"data-service="library""#));

        let comm_work_html = render_module_shell(
            &assets_dir,
            &repo_root,
            &prefs,
            &user,
            &ShellOptions {
                title: "업무 홈",
                active_nav: "community-overview",
                page_key: "community-overview",
                msg_top: false,
                help_key: Some("community-today"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra {
                module: ShellModule::Community,
                cafe_area: false,
                palette_ver: Some("abcdef012345"),
                page_css: &["community/community.css"],
                extra_defer_scripts: &[],
                page_kind: None,
                sidebar_projects: &projects,
                sidebar_projects_more: false,
            },
            r#"<div id="work-home">ok</div>"#,
        );
        assert_canonical_shell_contract(&comm_work_html);
        assert!(comm_work_html.contains(r#"<script type="module" src="/tbox/assets/community/editor.js"#));
        assert!(comm_work_html.contains(r#"href="/community/palette.css?v=abcdef012345""#));

        let comm_cafe_html = render_module_shell(
            &assets_dir,
            &repo_root,
            &prefs,
            &user,
            &ShellOptions {
                title: "우리 공간",
                active_nav: "community-cafe",
                page_key: "community-cafe",
                msg_top: false,
                help_key: Some("community-board"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra {
                module: ShellModule::Community,
                cafe_area: true,
                palette_ver: None,
                page_css: &["community/community.css"],
                extra_defer_scripts: &[],
                page_kind: None,
                sidebar_projects: &[],
                sidebar_projects_more: false,
            },
            r#"<section id="cafe-home"></section>"#,
        );
        assert_canonical_shell_contract(&comm_cafe_html);
        assert!(comm_cafe_html.contains(r#"data-area="cafe""#));

        let story_html = render_module_shell(
            &assets_dir,
            &repo_root,
            &prefs,
            &user,
            &ShellOptions {
                title: "스레드",
                active_nav: "community-threads",
                page_key: "community-threads",
                msg_top: false,
                help_key: Some("community-threads"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra {
                module: ShellModule::Story,
                cafe_area: false,
                palette_ver: None,
                page_css: &[
                    "community/community.css",
                    "community/memories.css",
                    "community/travel-plans.css",
                ],
                extra_defer_scripts: &["community/memories.js", "community/travel-plans.js"],
                page_kind: None,
                sidebar_projects: &[],
                sidebar_projects_more: false,
            },
            r#"<section id="community-threads"></section>"#,
        );
        assert_canonical_shell_contract(&story_html);
        assert!(story_html.contains(r#"data-service="story""#));
        assert!(story_html.contains("memories.css"));
    }

    fn render_fpa_for(role: &str) -> String {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let assets_dir = repo_root.join("public/assets");
        render_module_shell(
            &assets_dir,
            &repo_root,
            &DesignPrefs::default(),
            &test_user(role),
            &ShellOptions {
                title: "경영통계",
                active_nav: "fpa-overview",
                page_key: "fpa",
                msg_top: false,
                help_key: Some("fpa"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra {
                module: ShellModule::Fpa,
                cafe_area: false,
                palette_ver: None,
                page_css: &["fpa.css"],
                extra_defer_scripts: &["fpa.js"],
                page_kind: None,
                sidebar_projects: &[],
                sidebar_projects_more: false,
            },
            r#"<section id="fpa-app"></section>"#,
        )
    }

    #[test]
    fn fpa_shell_renders_canonical_layout_with_six_views() {
        let html = render_fpa_for("Admin");
        assert_canonical_shell_contract(&html);
        assert!(html.contains(r#"data-service="fpa""#));
        assert!(html.contains("fpa.css"));
        assert!(html.contains("fpa.js"));
        assert!(html.contains(r#"href="/fpa/""#));
        for view in ["overview", "pl", "cash", "funnel", "sim", "health"] {
            assert!(
                html.contains(&format!(r#"data-fpa-nav="{view}""#)),
                "missing sidebar view {view}"
            );
        }
        assert!(html.contains(r#"id="tpl-icon-fpa""#));
        assert!(html.contains("경영통계 (FP&amp;A)"));
    }

    #[test]
    fn fpa_app_is_listed_only_for_admin_and_manager() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for role in ["Admin", "Manager"] {
            let tools = render_shell_tools_for_app(&test_user(role), "", "home", false, &repo_root);
            assert!(tools.contains(r#"href="/fpa/""#), "{role} must see 경영통계");
        }
        for role in ["Employee", "Guest"] {
            let tools = render_shell_tools_for_app(&test_user(role), "", "home", false, &repo_root);
            assert!(!tools.contains("/fpa/"), "{role} must not see 경영통계");
            assert!(tools.contains(r#"href="/erp/""#), "other apps stay visible");
        }
    }

    #[test]
    fn admin_servers_shell_renders_canonical_layout_and_sidebar_link() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let assets_dir = repo_root.join("public/assets");
        let html = render_module_shell(
            &assets_dir,
            &repo_root,
            &DesignPrefs::default(),
            &test_user("Admin"),
            &ShellOptions {
                title: "서버 · 워치독",
                active_nav: "admin-servers",
                page_key: "admin-servers",
                msg_top: false,
                help_key: Some("admin-servers"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra {
                module: ShellModule::Tbox,
                cafe_area: false,
                palette_ver: None,
                page_css: &["ops.css"],
                extra_defer_scripts: &["ops.js"],
                page_kind: None,
                sidebar_projects: &[],
                sidebar_projects_more: false,
            },
            r#"<section id="ops-app"></section>"#,
        );
        assert_canonical_shell_contract(&html);
        assert!(html.contains("ops.css"));
        assert!(html.contains("ops.js"));
        assert!(html.contains(r#"id="nav-admin-servers""#));
        assert!(html.contains(r#"href="/tbox/admin/servers""#));
        assert!(html.contains(r#"id="nav-moa-apps-group""#));
        assert!(html.contains(r#"id="menu-admin-servers""#));
        assert!(html.contains(r#"href="/review/""#));
        assert!(html.contains(r#"href="/sql/""#));
        assert!(html.contains(r#"href="/fpa/""#));
        assert!(html.contains(r#"href="/erp/""#));
        assert!(html.contains(r#"href="/community/""#));
    }

    #[test]
    fn non_admin_sidebar_switcher_shows_apps_without_admin_links() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let assets_dir = repo_root.join("public/assets");
        let html = render_module_shell(
            &assets_dir,
            &repo_root,
            &DesignPrefs::default(),
            &test_user("Employee"),
            &ShellOptions {
                title: "파일",
                active_nav: "files",
                page_key: "files",
                msg_top: false,
                help_key: Some("files"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra::default(),
            r#"<div id="files-body">ok</div>"#,
        );
        assert_canonical_shell_contract(&html);
        assert!(html.contains(r#"id="nav-moa-apps-group""#));
        assert!(html.contains(r#"href="/review/""#));
        assert!(html.contains(r#"href="/sql/""#));
        assert!(!html.contains(r#"href="/fpa/""#));
        let start = html.find(r#"id="nav-moa-apps-group""#).unwrap();
        let end = start + html[start..].find("</details>").unwrap();
        let apps_group = &html[start..end];
        assert!(!apps_group.contains(r#"href="/tbox/admin""#));
        assert!(!apps_group.contains(r#"href="/tbox/admin/servers""#));
    }

    #[test]
    fn review_shell_renders_canonical_layout_and_sidebar_link() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let assets_dir = repo_root.join("public/assets");
        let html = render_module_shell(
            &assets_dir,
            &repo_root,
            &DesignPrefs::default(),
            &test_user("Employee"),
            &ShellOptions {
                title: "문서 리뷰 · 피드백",
                active_nav: "review-list",
                page_key: "review-index",
                msg_top: false,
                help_key: Some("review"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra {
                module: ShellModule::Review,
                cafe_area: false,
                palette_ver: None,
                page_css: &["review.css"],
                extra_defer_scripts: &["review.js"],
                page_kind: None,
                sidebar_projects: &[],
                sidebar_projects_more: false,
            },
            r#"<section id="review-index-app"></section>"#,
        );
        assert_canonical_shell_contract(&html);
        assert!(html.contains(r#"data-service="review""#));
        assert!(html.contains("review.css"));
        assert!(html.contains("review.js"));
        assert!(html.contains(r#"id="tpl-icon-review""#));
        assert!(html.contains(r#"href="/review/""#));
    }

    #[test]
    fn sql_shell_renders_canonical_layout_and_sidebar() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let assets_dir = repo_root.join("public/assets");
        let html = render_module_shell(
            &assets_dir,
            &repo_root,
            &DesignPrefs::default(),
            &test_user("Employee"),
            &ShellOptions {
                title: "SQL 워크벤치",
                active_nav: "sql-workbench",
                page_key: "sql-workbench",
                msg_top: false,
                help_key: Some("sql"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra {
                module: ShellModule::Sql,
                cafe_area: false,
                palette_ver: None,
                page_css: &["sql.css"],
                extra_defer_scripts: &["sql-engine.js", "sql-hospital-pack.js", "sql.js"],
                page_kind: None,
                sidebar_projects: &[],
                sidebar_projects_more: false,
            },
            r#"<section id="sql-workbench-app"></section>"#,
        );
        assert_canonical_shell_contract(&html);
        assert!(html.contains(r#"data-service="sql""#));
        assert!(html.contains("sql.css"));
        assert!(html.contains("sql-engine.js"));
        assert!(html.contains("sql.js"));
        assert!(html.contains(r#"id="tpl-icon-sql""#));
        assert!(html.contains(r#"href="/sql/""#));
    }

    #[test]
    fn atlas_shell_renders_canonical_layout_and_sidebar() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let assets_dir = repo_root.join("public/assets");
        let html = render_module_shell(
            &assets_dir,
            &repo_root,
            &DesignPrefs::default(),
            &test_user("Employee"),
            &ShellOptions {
                title: "데이터 지도",
                active_nav: "atlas",
                page_key: "atlas",
                msg_top: false,
                help_key: Some("atlas"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: false,
            },
            &ModuleShellExtra {
                module: ShellModule::Atlas,
                cafe_area: false,
                palette_ver: None,
                page_css: &["atlas.css"],
                extra_defer_scripts: &["atlas.js"],
                page_kind: None,
                sidebar_projects: &[],
                sidebar_projects_more: false,
            },
            r#"<section id="atlas-app"></section>"#,
        );
        assert_canonical_shell_contract(&html);
        assert!(html.contains(r#"data-service="atlas""#));
        assert!(html.contains("atlas.css"));
        assert!(html.contains("atlas.js"));
        assert!(html.contains(r#"id="tpl-icon-atlas""#));
        assert!(html.contains(r#"href="/atlas/""#));
    }

    #[test]
    fn hub_shell_renders_canonical_layout_and_sidebar() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        let assets_dir = repo_root.join("public/assets");
        let html = render_module_shell(
            &assets_dir,
            &repo_root,
            &DesignPrefs::default(),
            &test_user("Admin"),
            &ShellOptions {
                title: "통합 메신저",
                active_nav: "hub",
                page_key: "hub",
                msg_top: false,
                help_key: Some("hub"),
                alerts_pwa: false,
                acting: false,
                real_role: "",
                acting_team_name: None,
                sidebar_collapsed: true,
            },
            &ModuleShellExtra {
                module: ShellModule::Hub,
                cafe_area: false,
                palette_ver: None,
                page_css: &["mhub.css"],
                extra_defer_scripts: &["mhub.js"],
                page_kind: None,
                sidebar_projects: &[],
                sidebar_projects_more: false,
            },
            r#"<section id="mhub-app"></section>"#,
        );
        assert_canonical_shell_contract(&html);
        assert!(html.contains(r#"data-service="hub""#));
        assert!(html.contains("mhub.css"));
        assert!(html.contains("mhub.js"));
        assert!(html.contains(r#"href="/hub/""#));
    }
}
