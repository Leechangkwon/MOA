use axum::extract::{Extension, Path as AxumPath, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use moa_web::canon_pages;
use moa_web::shell::ShellOptions;
use moa_web::wiki::{book_meta, is_valid_slug, load_article, load_book_index, render_block, LEGACY_BOOK};

use crate::middleware::{parse_design_prefs, require_admin_sudo, sidebar_collapsed_from_headers, RequestContext};
use crate::router::{no_store_html, to_page_user, AppState};

pub async fn wiki_books_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /tbox/wiki",
        true,
        Some("/tbox/wiki"),
        Some("wiki"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: "위키",
        active_nav: "wiki",
        page_key: "wiki",
        msg_top: false,
        help_key: None,
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_wiki_books_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
        ),
    )
}

pub async fn wiki_book_or_legacy_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath(seg): AxumPath<String>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /tbox/wiki/{book}",
        true,
        Some("/tbox/wiki"),
        Some("wiki"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    if let Some(meta) = book_meta(&seg) {
        let index = match load_book_index(&state.config.repo_root, meta.key) {
            Ok(i) => i,
            Err(e) => {
                tracing::error!("wiki index load failed for {}: {e}", meta.key);
                return (StatusCode::NOT_FOUND, "위키 문서를 찾을 수 없습니다").into_response();
            }
        };
        let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
        let team_name = match sess.user.team_id {
            Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
            _ => None,
        };
        let title = format!("{} 위키", meta.name);
        let opts = ShellOptions {
            title: &title,
            active_nav: "wiki",
            page_key: "wiki",
            msg_top: false,
            help_key: None,
            alerts_pwa: false,
            acting: sess.acting,
            real_role: &sess.real_role,
            acting_team_name: team_name.as_deref(),
            sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
        };
        return no_store_html(
            StatusCode::OK,
            canon_pages::render_wiki_index_page(
                &state.config.public_assets_dir,
                &state.config.repo_root,
                &prefs,
                &to_page_user(&sess.user),
                &opts,
                &meta,
                &index,
            ),
        );
    }

    if is_valid_slug(&seg) && load_article(&state.config.repo_root, LEGACY_BOOK, &seg).is_ok() {
        return Redirect::permanent(&format!("/tbox/wiki/{LEGACY_BOOK}/{seg}")).into_response();
    }

    (StatusCode::NOT_FOUND, "찾을 수 없습니다").into_response()
}

pub async fn wiki_article_page(
    State(state): State<AppState>,
    Extension(ctx): Extension<RequestContext>,
    headers: HeaderMap,
    AxumPath((book, slug)): AxumPath<(String, String)>,
) -> Response {
    let sess = match require_admin_sudo(
        &state,
        &ctx,
        &headers,
        "role:Admin",
        "GET /tbox/wiki/{book}/{slug}",
        true,
        Some("/tbox/wiki"),
        Some("wiki"),
        false,
    )
    .await
    {
        Ok(s) => s,
        Err(res) => return res,
    };

    let Some(meta) = book_meta(&book) else {
        return (StatusCode::NOT_FOUND, "찾을 수 없습니다").into_response();
    };
    let article = match load_article(&state.config.repo_root, meta.key, &slug) {
        Ok(a) => a,
        Err(_) => return (StatusCode::NOT_FOUND, "찾을 수 없습니다").into_response(),
    };

    let mut rendered_sections = Vec::with_capacity(article.sections.len());
    for sec in &article.sections {
        let mut s_html = String::new();
        for blk in &sec.blocks {
            match render_block(blk) {
                Ok(h) => s_html.push_str(&h),
                Err(e) => {
                    tracing::error!("wiki render error {book}/{slug}: {e}");
                    return (StatusCode::INTERNAL_SERVER_ERROR, "위키 렌더링 오류").into_response();
                }
            }
        }
        rendered_sections.push(s_html);
    }

    let prefs = parse_design_prefs(&headers, sess.user.high_contrast);
    let team_name = match sess.user.team_id {
        Some(tid) if sess.acting => state.db.get_team_name(tid).await.ok().flatten(),
        _ => None,
    };
    let opts = ShellOptions {
        title: &article.title,
        active_nav: "wiki",
        page_key: "wiki",
        msg_top: false,
        help_key: None,
        alerts_pwa: false,
        acting: sess.acting,
        real_role: &sess.real_role,
        acting_team_name: team_name.as_deref(),
        sidebar_collapsed: sidebar_collapsed_from_headers(&headers),
    };
    no_store_html(
        StatusCode::OK,
        canon_pages::render_wiki_article_page(
            &state.config.public_assets_dir,
            &state.config.repo_root,
            &prefs,
            &to_page_user(&sess.user),
            &opts,
            &meta,
            &article,
            &rendered_sections,
        ),
    )
}

pub async fn legacy_wiki_root_redirect() -> Redirect {
    Redirect::permanent("/tbox/wiki")
}

pub async fn legacy_wiki_one_redirect(AxumPath(seg): AxumPath<String>) -> Redirect {
    Redirect::permanent(&format!("/tbox/wiki/{seg}"))
}

pub async fn legacy_wiki_two_redirect(AxumPath((book, slug)): AxumPath<(String, String)>) -> Redirect {
    Redirect::permanent(&format!("/tbox/wiki/{book}/{slug}"))
}
