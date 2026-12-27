use std::fmt::Write as _;
use std::path::Path;

use crate::assets::asset_url;
use crate::html::{escape_html, DesignPrefs};
use crate::pages::PageUser;
use crate::shell::{
    render_design_dialog, render_icon_templates, render_moa_icon, render_moa_wordmark,
    render_shell_tools_for_app,
};

fn render_design_css_js(assets_dir: &Path) -> String {
    format!(
        r##"<link rel="stylesheet" href="{}">
<link rel="stylesheet" href="{}">
<script defer src="{}"></script>"##,
        asset_url(assets_dir, "design.css"),
        asset_url(assets_dir, "moa.css"),
        asset_url(assets_dir, "design.js"),
    )
}

fn render_moa_footer() -> String {
    let wm = render_moa_wordmark();
    format!(
        r##"<footer class="moa-footer"><a class="moa-logo" href="/">{wm}<span>moa</span></a><p>우리 회사의 일과 자료를 한곳에 모아.</p><p class="legal-links"><a href="/tbox/privacy"><strong>개인정보 처리방침</strong></a> · <a href="/tbox/terms">이용약관</a></p></footer>"##
    )
}

fn render_member_local_buddy() -> &'static str {
    r##"<div class="moa-install-note">
  <p><a class="btn btn--quiet" href="/tbox/welcome?section=pc-assistant" target="_blank" rel="noopener noreferrer">설치부터 GPT 연결까지 · 단계별 안내</a></p>
  <p>처음 사용하는 PC라면 <a href="/tbox/programs">PC 비서 받기</a>로 시작하세요. 설치한 뒤에는 기존 비서가 트레이에서 연결을 기다립니다.</p>
  <details><summary>처음 설치 · 연결 도움말</summary>
    <ol>
      <li>비서를 종료하고 업데이트 ZIP을 모두 푼 뒤 <code>update.cmd</code>로 기존 비서 폴더를 선택합니다. 기존 바로가기로 실행하세요.</li>
      <li>PC 비서의 ‘개인 ChatGPT · 연결 설정’에서 <strong>Continue with ChatGPT</strong>로 로그인합니다.</li>
      <li>같은 PC의 모아 웹에서 ‘GPT 연결’을 누르고 PC 승인창에서 브라우저 기억을 승인합니다. 이후에는 GPT를 선택하면 다시 연결됩니다.</li>
      <li>웹에서 원문을 확인하고 ‘GPT로 처리’를 누릅니다. 결과를 확인한 뒤 ‘작성란에 넣기’를 누르세요. 상대에게 보내기는 별도입니다.</li>
    </ol>
    <p>ChatGPT 토큰을 웹에 입력하지 않습니다. 본인 요금제와 사용 가능한 크레딧이 적용되며 유료 API로 자동 전환하지 않습니다. 연결 기억은 최대 30일이며 ‘연결 해제’ 또는 PC의 ‘연결 중지’로 지울 수 있습니다.</p>
    <p>‘PC 비서 실행’이 열리지 않으면 업데이트한 비서를 기존 바로가기로 한 번 실행한 뒤 다시 누르세요. 브라우저가 로컬 네트워크 접근을 물으면 허용합니다. 구버전은 아래 코드 연결을 사용할 수 있습니다.</p>
    <p>휴대폰에서 다른 PC의 비서로 연결하는 기능은 아직 없습니다. 휴대폰에서는 기본 Gemini 또는 ‘ChatGPT 웹’을 이용하세요. 이 PC 연결은 문장 도구용입니다.</p>
  </details>
</div>"##
}

pub fn render_member_assist_dialog(user_id: i64, can_manage_users: bool) -> String {
    let settings_link = if can_manage_users {
        r##"<a id="assist-settings" class="moa-assist-settings" href="/tbox/users#member-ai-settings">Gemini 사용·이미지 생성 설정 ↗</a>"##
    } else {
        ""
    };
    let local_buddy = render_member_local_buddy();
    format!(
        r##"<dialog id="message-assist-dialog" data-pc-user="{user_id}" class="moa-assist-dialog" aria-labelledby="assist-title">
  <header class="moa-assist-head modal__head"><div><p class="moa-kicker">모아 AI 로 다듬기</p><h2 id="assist-title">말이 조금 더 잘 전해지도록</h2><p id="assist-recipient" class="moa-muted"></p></div><button id="assist-close" type="button" class="btn btn--icon btn--plain" aria-label="닫기"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></button></header>
  <div class="moa-assist-body">
    <div class="moa-assist-providers" role="group" aria-label="AI 사용 방법 선택">
      <button type="button" data-assist-provider="gemini" aria-pressed="true"><strong>모아 AI · 기본</strong><small>Gemini · 모아에서 바로 처리</small></button>
      <button type="button" data-assist-provider="local" aria-pressed="false"><strong>GPT · 내 ChatGPT</strong><small>내 구독 · Windows PC 연결</small></button>
      <button type="button" data-assist-provider="web" aria-pressed="false"><strong>ChatGPT 웹</strong><small>새 창에서 직접 작업</small></button>
    </div>
    <div class="moa-assist-actions" role="group" aria-label="AI 도구 선택">
      <button type="button" data-assist-action="polish" aria-pressed="true"><b aria-hidden="true">✎</b><strong>문장 다듬기</strong><small>자연스럽고 정중하게</small></button>
      <button type="button" data-assist-action="spelling" aria-pressed="false"><b aria-hidden="true">✓</b><strong>맞춤법</strong><small>오탈자·띄어쓰기 확인</small></button>
      <button type="button" data-assist-action="translate" aria-pressed="false"><b aria-hidden="true">A↔가</b><strong>번역</strong><small>읽기도, 답장도 편하게</small></button>
      <button type="button" data-assist-action="image" aria-pressed="false"><b aria-hidden="true">▧</b><strong>이미지 만들기</strong><small>설명을 그림으로 · 유료</small></button>
    </div>
    <div class="moa-assist-options">
      <label id="assist-language-field" class="field" hidden><span>번역할 언어</span><select id="assist-language"><option value="en">영어</option><option value="ko">한국어</option><option value="ja">일본어</option><option value="zh">중국어 간체</option><option value="vi">베트남어</option><option value="es">스페인어</option></select></label>
      <label id="assist-aspect-field" class="field" hidden><span>이미지 비율</span><select id="assist-aspect"><option value="1:1">정사각형</option><option value="16:9">가로로 넓게</option><option value="9:16">세로로 길게</option></select></label>
      <label id="assist-history-field" class="field"><span>이 대화에서 내가 쓴 Gemini 도구</span><select id="assist-history"><option value="">최근 결과 다시 보기</option></select></label>
    </div>
    <label class="field"><span id="assist-input-label">다듬을 문장</span><textarea id="assist-input" rows="4" aria-describedby="assist-input-count" placeholder="동료에게 전하고 싶은 내용을 적어 주세요."></textarea></label>
    <div class="moa-assist-run"><small id="assist-input-count" class="moa-muted">0 / 4,000자</small><button id="assist-restore-input" type="button" class="btn btn--quiet btn--small">처음 원문으로</button></div>
    <p id="assist-source-note" class="moa-muted" hidden>선택한 메시지만 번역합니다. 결과는 나에게만 보입니다.</p>
    <p id="assist-disclosure" class="moa-assist-disclosure">위 내용만 Google AI로 보냅니다. 무료 API에는 개인정보·기밀을 입력하지 마세요. 결과를 확인한 뒤 작성란에 넣거나 첨부할 수 있습니다.</p>
    <div id="assist-gemini-run" class="moa-assist-run"><button type="button" id="assist-run" class="btn btn--quiet" disabled>문장 다듬기</button><span id="assist-quota" class="moa-muted"></span></div>
    <section id="assist-local" class="moa-assist-result" aria-label="내 ChatGPT로 처리하기" hidden>
      <h3>내 PC에서 작업하고, 여기서 이어 쓰세요.</h3>
      {local_buddy}
      <p id="assist-local-task"></p>
      <p id="assist-local-image-note" hidden>개인 ChatGPT 로컬 연결은 이미지 생성을 지원하지 않습니다. 위에서 모아 AI 또는 ChatGPT 웹을 선택해 주세요.</p>
      <div id="assist-local-text-steps">
        <h3>처음 한 번만 PC에서 승인하세요</h3>
        <p>같은 Windows PC의 비서에 ChatGPT로 로그인한 뒤 ‘GPT 연결’을 누르세요. 승인한 브라우저는 30일간 기억합니다.</p>
        <div class="moa-assist-run"><button id="assist-local-connect" type="button" class="btn btn--quiet">GPT 연결</button><a class="btn btn--quiet" href="tbox-buddy://connect">PC 비서 실행</a><button id="assist-local-unpair" type="button" class="btn btn--quiet">연결 해제</button><button id="assist-local-run" type="button" class="btn btn--quiet">GPT로 처리</button><button id="assist-local-cancel" type="button" class="btn btn--quiet">요청 취소</button></div>
        <p id="assist-local-state" role="status">PC 연결 전</p>
        <details><summary>구버전 비서 · 코드로 연결</summary>
          <label class="field"><span>PC 비서의 일회용 페어링 코드</span><input id="assist-local-code" type="text" maxlength="32" autocomplete="off" spellcheck="false"></label>
          <button id="assist-local-pair" type="button" class="btn btn--quiet">코드로 PC 연결</button>
          <p>PC 앱의 ‘모아 웹 연결’에서 코드를 만드세요. 이 방식은 원문 처리 때마다 PC에서 확인합니다.</p>
        </details>
        <details><summary>연결 없이 직접 복사하기</summary>
        <ol><li>아래 버튼으로 <strong>원문만 복사</strong>합니다.</li><li>PC 비서에서 위 작업·언어를 선택하고 원문을 붙여 넣어 처리합니다.</li><li>PC 비서의 ‘완료 결과 복사’를 누른 뒤 아래 결과 칸에 붙여 넣습니다.</li></ol>
        <button id="assist-local-copy" type="button" class="btn btn--quiet">원문만 복사</button>
        </details>
      </div>
    </section>
    <details id="assist-external" class="moa-assist-external" open hidden><summary>내 ChatGPT에서 직접 작업하기 ↗</summary><p>요청문을 복사하고 ChatGPT를 열어 붙여 넣으세요. 그곳에 로그인한 계정의 요금제와 한도로 사용합니다. 모아에 계정이 연결되거나 결과가 자동으로 돌아오지는 않습니다.</p><div><button id="assist-external-copy" type="button" class="btn btn--quiet btn--small">요청문 복사</button><a href="https://chatgpt.com/" target="_blank" rel="noopener noreferrer" class="btn btn--quiet btn--small">ChatGPT 열기 ↗</a></div><textarea id="assist-external-prompt" rows="4" readonly aria-label="ChatGPT에 붙여 넣을 요청문" hidden></textarea></details>
    <section id="assist-manual-result" class="moa-assist-result" aria-label="직접 가져온 결과" hidden>
      <label class="field"><span>2. 가져온 결과 붙여 넣기</span><textarea id="assist-manual-input" rows="4" placeholder="PC 비서 또는 ChatGPT에서 복사한 결과를 직접 붙여 넣으세요." aria-describedby="assist-manual-count"></textarea></label>
      <p id="assist-manual-count" class="moa-muted">0 / 4,000자 · 상대에게 아직 보내지 않습니다.</p>
      <button id="assist-manual-preview" type="button" class="btn btn--quiet">결과 미리보기</button>
    </section>
    <p id="assist-status" role="status" aria-live="polite"></p>
    {settings_link}
    <section id="assist-result" class="moa-assist-result" aria-label="AI 결과 미리보기" hidden>
      <div class="moa-assist-result-head"><h3>보내기 전에 확인해 주세요.</h3><span>나에게만 보이는 미리보기</span></div>
      <p id="assist-result-origin" class="moa-muted"></p>
      <label id="assist-text-result" class="field"><span class="sr-only">AI가 제안한 문장</span><textarea id="assist-output" rows="5" readonly></textarea></label>
      <img id="assist-image" alt="AI로 만든 이미지 미리보기" hidden>
      <div class="moa-assist-result-actions"><button type="button" id="assist-apply" class="btn btn--quiet">작성란에 넣기</button><button type="button" id="assist-copy" class="btn btn--quiet">결과 복사</button></div>
    </section>
  </div>
  <form method="dialog" class="modal__foot"><button type="submit" class="btn btn--quiet">닫기</button></form>
</dialog>"##
    )
}

pub fn render_messenger_window(assets_dir: &Path, user_id: i64, can_manage_users: bool) -> String {
    let settings_link = if can_manage_users {
        r##"<a href="/tbox/users#member-ai-settings">AI 연결 설정 ↗</a>"##
    } else {
        ""
    };
    let ops_alert_link = if can_manage_users {
        r##"<a id="message-ops-alerts" class="moa-person moa-person--ops" href="/tbox/admin/servers#watchdog" hidden><span class="moa-avatar" aria-hidden="true">!</span><span>서버 · 워치독 알림</span><small>장애·복구 경보 확인</small><span id="message-ops-unread" class="moa-unread" hidden></span></a>"##
    } else {
        ""
    };
    let mut resize_handles = String::new();
    for (edge, edge_name) in [
        ("n", "위쪽"),
        ("e", "오른쪽"),
        ("s", "아래쪽"),
        ("w", "왼쪽"),
        ("ne", "오른쪽 위"),
        ("se", "오른쪽 아래"),
        ("sw", "왼쪽 아래"),
        ("nw", "왼쪽 위"),
    ] {
        let _ = write!(
            resize_handles,
            r##"<button type="button" class="messenger-resize-handle" data-messenger-resize="{edge}" aria-label="메신저 {edge_name} 크기 조절" aria-describedby="messenger-resize-help"></button>"##
        );
    }
    let assist_dlg = render_member_assist_dialog(user_id, can_manage_users);
    let ai_js = asset_url(assets_dir, "member-ai.js");
    let assist_js = asset_url(assets_dir, "member-assist.js");
    let msg_js = asset_url(assets_dir, "messenger.js");

    format!(
        r##"<dialog id="messenger-window" class="floating" aria-labelledby="messenger-window-title" data-view="list">
  <div class="modal__head">
    <button type="button" id="messenger-back" class="btn btn--quiet btn--small" hidden>‹ 목록</button>
    <h2 id="messenger-window-title" class="modal__title"><span id="messenger-move-handle" class="messenger-move-handle" tabindex="0" role="button" aria-label="메신저 창 이동" aria-describedby="messenger-move-help">메신저</span></h2>
    <button type="button" id="messenger-position-reset" class="btn btn--quiet btn--small" aria-label="메신저 창을 기본 위치와 크기로">기본</button>
    <button type="button" class="btn btn--quiet btn--small messenger-help" data-usage-guide-open aria-label="메신저 사용 안내">?</button>
    <a class="btn btn--quiet btn--small" href="/tbox/messages">크게 보기</a>
    <button type="button" class="btn btn--icon btn--plain" data-messenger-close aria-label="닫기"><svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg></button>
  </div>
  <span id="messenger-move-help" class="sr-only">창 제목을 끌거나 방향키로 이동하세요. Shift와 방향키를 함께 누르면 크게 이동합니다.</span>
  <span id="messenger-resize-help" class="sr-only">창 테두리를 끌거나 손잡이에서 방향키로 크기를 조절하세요. Shift와 방향키는 크게 조절합니다. 휴대폰에서는 위쪽 손잡이로 높이를 조절합니다.</span>
  <p id="messenger-window-status" role="status" aria-live="polite"></p>
  <div class="moa-messenger">
    <aside class="moa-people" aria-label="대화 상대">
      <button id="message-ai" class="moa-person moa-person--ai" type="button" aria-pressed="false">
        <span class="moa-avatar moa-ai-spark" aria-hidden="true">✦</span><span>모아 AI <b class="moa-ai-badge">AI</b></span><small>회사 공용 AI · 내 대화는 나만 봐요</small>
      </button>
      {ops_alert_link}
      <label class="field"><span>동료 · 1:1 대화</span><input type="search" id="message-search" placeholder="이름 또는 아이디" maxlength="64"></label>
      <div id="message-people"></div>
    </aside>
    <section class="moa-conversation" aria-label="대화">
      <header>
        <div class="moa-chat-heading"><div><h3 id="message-peer-name">대화 상대를 선택하세요</h3><p id="message-peer-meta" class="moa-muted">대화 상대를 골라 주세요.</p></div><button id="message-ai-new" type="button" class="btn btn--quiet btn--small" hidden>＋ 새 대화</button></div>
        <div id="message-ai-tools" class="moa-ai-tools" hidden><label><span class="sr-only">내 AI 대화 기록</span><select id="message-ai-threads" aria-label="내 AI 대화 기록"><option value="0">새 대화</option></select></label><span id="message-ai-remaining"></span></div>
      </header>
      <details id="message-ai-notice" class="moa-ai-notice" hidden><summary>Google 전송 · 개인정보·기밀 주의</summary><div id="message-ai-notice-details"><p>AI에게 보낸 내용과 최근 AI 대화가 Google로 전송됩니다. 무료 API에는 개인정보·기밀을 입력하지 마세요.</p>{settings_link}</div></details>
      <button class="btn btn--quiet" id="message-older" type="button" hidden>이전 대화 불러오기</button>
      <div id="message-list" class="moa-message-list" role="log" aria-label="메시지" aria-live="polite"></div>
    </section>
  </div>
  <div id="message-assist-toolbar" class="moa-compose-tools" hidden><button id="message-assist" type="button" class="btn btn--quiet btn--small" aria-haspopup="dialog">✦ AI 도구</button><span>문장 다듬기 · 맞춤법 · 번역 · 이미지</span><button id="message-assist-undo" type="button" class="btn btn--quiet btn--small" hidden>적용 전으로</button></div>
  <form id="message-form" class="moa-compose"><div id="message-attachment" class="moa-attachment-draft" hidden><img id="message-attachment-image" alt="보낼 AI 이미지"><div><strong>AI 이미지 첨부</strong><small>보내기를 누르면 상대에게 전달됩니다.</small></div><button id="message-attachment-remove" type="button" class="btn btn--quiet btn--small">첨부 취소</button></div><label class="field"><span class="sr-only">메시지</span><textarea id="message-text" rows="2" placeholder="메시지를 입력하세요. Enter로 전송, Shift+Enter로 줄바꿈" required disabled></textarea></label><button type="button" class="btn btn--quiet" data-messenger-close>닫기</button><button id="message-send" class="btn" type="submit" disabled>보내기 ↑</button></form>
  {resize_handles}
</dialog>
{assist_dlg}
<script defer src="{ai_js}"></script>
<script defer src="{assist_js}"></script>
<script type="module" src="{msg_js}"></script>"##
    )
}

pub fn render_messenger_unavailable(assets_dir: &Path) -> String {
    let js = asset_url(assets_dir, "messenger-access.js");
    format!(
        r##"<dialog id="messenger-unavailable" class="modal modal--form" aria-labelledby="messenger-unavailable-title" data-path="/tbox/messages">
  <div class="modal__head"><h2 class="modal__title" id="messenger-unavailable-title">메신저 이용 안내</h2></div>
  <div class="modal__body"><p>메신저는 동료와 1:1로 대화하는 기능입니다.</p><p>현재 계정 또는 역할로 보기 상태에서는 이용할 수 없습니다. 손님 계정은 허용된 게시글과 자료를 읽을 수 있습니다.</p><p class="muted">업무상 이용이 필요하면 관리자에게 계정 권한을 확인해 주세요.</p></div>
  <form method="dialog" class="modal__foot"><button class="btn" autofocus>확인</button></form>
</dialog>
<script defer src="{js}"></script>"##
    )
}

pub struct LauncherRenderCtx<'a> {
    pub user: Option<(&'a PageUser, i64)>,
    pub acting: bool,
    pub consent_pending: bool,
    pub home_tasks_open: bool,
    pub resume_journey: Option<&'a str>,
    pub can_upload_any: bool,
}

pub fn render_launcher_page(
    assets_dir: &Path,
    repo_root: &Path,
    prefs: &DesignPrefs,
    ctx: &LauncherRenderCtx<'_>,
) -> String {
    let signed = ctx.user.is_some();
    let launcher_live = signed && !ctx.consent_pending;
    let launcher_messenger = ctx.user.is_some_and(|(u, _)| u.role != "Guest" && !ctx.acting) && !ctx.consent_pending;

    let community_href = if signed { "/community/" } else { "/tbox/login?to=community" };
    let erp_href = if signed { "/erp/" } else { "/tbox/login?to=erp" };
    let story_href = if signed { "/community/memories" } else { "/tbox/login?to=%2Fcommunity%2Fmemories" };
    let name_display = ctx
        .user
        .map(|(u, _)| {
            u.display_name
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&u.username)
                .to_string()
        })
        .unwrap_or_default();

    let favicon = asset_url(assets_dir, "moa-favicon.svg");
    let app_css = asset_url(assets_dir, "app.css");
    let design_assets = render_design_css_js(assets_dir);
    let moa_js = asset_url(assets_dir, "moa.js");

    let live_head = if launcher_live {
        format!(
            r##"<link rel="stylesheet" href="{}"><script defer src="{}"></script><link rel="stylesheet" href="{}"><script defer src="{}"></script><script defer src="{}"></script><script defer src="{}"></script><script defer src="{}"></script>"##,
            asset_url(assets_dir, "dashboard-canvas.css"),
            asset_url(assets_dir, "dashboard-canvas.js"),
            asset_url(assets_dir, "dashboard-widgets.css"),
            asset_url(assets_dir, "dashboard-widgets.js"),
            asset_url(assets_dir, "home-dashboard.js"),
            asset_url(assets_dir, "search.js"),
            asset_url(assets_dir, "app.js"),
        )
    } else {
        String::new()
    };

    let mut html_attrs = prefs.html_attrs();
    if ctx.user.is_some_and(|(u, _)| u.high_contrast && !prefs.high_contrast) {
        html_attrs.push_str(r#" data-contrast="high""#);
    }

    let body_cls = if launcher_live {
        "moa-site moa-home home-compact"
    } else {
        "moa-site moa-home"
    };
    let signed_attr = if launcher_live { "yes" } else { "no" };

    let wm_nav = render_moa_wordmark();
    let header_html = if launcher_live {
        let (u, _) = ctx.user.unwrap();
        let tools = render_shell_tools_for_app(u, "", "home", ctx.acting, repo_root);
        format!(r#"<header class="moa-nav">{tools}</header>"#)
    } else if !signed {
        format!(
            r##"<header class="moa-nav"><a class="moa-logo" href="/">{wm_nav}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a><nav aria-label="주 메뉴"><a class="btn moa-nav-join" href="/tbox/login">로그인</a></nav></header>"##
        )
    } else {
        let escaped_name = escape_html(&name_display);
        format!(
            r##"<header class="moa-nav"><a class="moa-logo" href="/">{wm_nav}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a><nav aria-label="주 메뉴"><a href="/" aria-current="page">모아 홈</a><a href="#services">서비스</a><a href="/tbox/welcome?section=pc-assistant">PC 비서 연결</a><a class="moa-account" href="/tbox/settings">{escaped_name} 님</a></nav></header>"##
        )
    };

    let wm_hero = render_moa_wordmark();
    let main_top = if !signed {
        let landing_cards: [(&str, &str, &str, &[&str]); 4] = [
            ("work", "업무", "작업 · 프로젝트 · 문서", &["오늘 할 일을 중요한 순서로 봐요", "작업을 열면 오른쪽 칸에서 설명 · 그림 · 첨부 · 댓글", "@ 로 동료를 불러요"]),
            ("library", "자료실", "파일 보관 · 공유", &["팀 · 공개 범위를 정해 파일을 나눠요", "문서 · 파일을 한 번에 검색해요", "즐겨찾기 · 최근으로 다시 찾아요"]),
            ("messages", "메신저", "대화 · AI 도움", &["어느 화면에서나 떠 있는 창으로 대화해요", "모아 AI 에게 묻고 글을 다듬어요"]),
            ("spaces", "우리 공간", "카페 · 익명게시판", &["자유게시판 · 익명게시판 · 공지", "회사 · 모임 공간에서 함께 이야기해요"]),
        ];
        let mut grid = String::new();
        for (icon, name, sub, uses) in landing_cards {
            let ic = render_moa_icon(icon);
            let mut lis = String::new();
            for u_txt in uses {
                let _ = write!(lis, "<li>{}</li>", escape_html(u_txt));
            }
            let _ = write!(
                grid,
                r##"<article class="card card--pad"><div class="landing-features__head"><span class="landing-features__icon">{ic}</span><div><h3>{name}</h3><p class="help">{sub}</p></div></div><p class="landing-features__label">이렇게 써요</p><ul>{lis}</ul></article>"##
            );
        }
        let mut trust_lis = String::new();
        for (icon, txt) in [
            ("spaces", "초대받은 사람만 가입해요"),
            ("shield", "로그인 보호 — 일회용 비밀번호 · 패스키"),
            ("library", "팀 · 공개 범위로 볼 사람을 정해요"),
            ("work", "누가 언제 무엇을 했는지 기록해요"),
        ] {
            let ic = render_moa_icon(icon);
            let _ = write!(trust_lis, "<li>{ic}<span>{}</span></li>", escape_html(txt));
        }
        format!(
            r##"<section class="landing-hero" aria-labelledby="landing-title"><p class="home-wordmark" aria-hidden="true">{wm_hero}</p><h1 id="landing-title">우리 회사의 일과 자료를 한곳에 모아.</h1><p class="landing-hero__lead">업무 · 자료실 · 메신저 · 우리 공간을 계정 하나로 — 초대받은 동료만 들어올 수 있어요.</p><div class="landing-hero__actions"><a class="btn" href="/tbox/login">로그인</a><a class="btn btn--quiet" href="/tbox/request-invite">초대 요청하기</a></div><p class="help"><a href="/tbox/join">초대 링크를 받았나요? 가입하기 <span aria-hidden="true">→</span></a></p></section>
<section class="landing-features" aria-labelledby="landing-features-title"><h2 id="landing-features-title">가입하면 할 수 있는 일</h2><div class="landing-features__grid">{grid}</div><p class="help">이야기(사진 · 여행 기록) · PC 비서도 함께 써요.</p></section>
<section class="landing-steps" aria-labelledby="landing-steps-title"><h2 id="landing-steps-title">이렇게 시작해요</h2><ol><li><span class="landing-steps__num" aria-hidden="true">1</span><div><h3>초대 링크 받기</h3><p>동료나 관리자에게 받거나, <a href="/tbox/request-invite">초대 요청</a>을 남겨요.</p></div></li><li><span class="landing-steps__num" aria-hidden="true">2</span><div><h3>가입하기</h3><p>이름 · 아이디 · 비밀번호를 정하고, 일회용 비밀번호나 패스키로 로그인을 지켜요.</p></div></li><li><span class="landing-steps__num" aria-hidden="true">3</span><div><h3>모아 홈에서 시작</h3><p>검색 칸과 바로가기로 업무 · 자료실 · 우리 공간에 들어가요.</p></div></li></ol></section>
<section class="landing-trust" aria-labelledby="landing-trust-title"><h2 id="landing-trust-title">안전하게 써요</h2><ul>{trust_lis}</ul></section>
<section class="landing-faq" aria-labelledby="landing-faq-title"><h2 id="landing-faq-title">자주 묻는 질문</h2><details><summary>초대 없이 가입할 수 있나요?</summary><p>아니요. 모아는 초대받은 동료만 가입해요. 초대 링크가 없다면 <a href="/tbox/request-invite">초대 요청</a>을 남겨 주세요 — 관리자가 확인해요.</p></details><details><summary>회사 밖 사람도 쓸 수 있나요?</summary><p>관리자가 초대한 사람만 쓸 수 있어요.</p></details><details><summary>내 파일과 글은 누가 보나요?</summary><p>내가 정한 공개 범위 안의 사람만 봐요. 관리자는 관리에 필요한 범위에서만 볼 수 있어요.</p></details><details><summary>AI 에 보내는 내용은?</summary><p>AI 기능에 동의한 뒤 질문할 때만 보내요. 국외 전송(받는 곳 · 나라 · 보관)은 <a href="/tbox/privacy">개인정보 처리방침 제7조</a>에 적혀 있어요.</p></details></section>"##
        )
    } else if !launcher_live {
        let escaped_name = escape_html(&name_display);
        format!(
            r##"<div class="moa-greeting"><p>{escaped_name} 님, 오늘은 무엇을 시작할까요?</p><button class="moa-theme-button" type="button" data-design-open aria-controls="q-design-dialog" aria-haspopup="dialog">화면 꾸미기 <span aria-hidden="true">☼</span></button></div>
<section class="moa-service-hero" aria-labelledby="moa-hero-title"><div><h1 id="moa-hero-title">우리 회사의 일과 자료를<br><span>한곳에 모아.</span></h1><p>오늘 할 일 · 팀 파일 · 회의록 · 한마디를 계정 하나로 해요.<br>필요한 도구를 골라 우리에게 맞는 하루를 이어가세요.</p><a class="btn" id="home-open-dashboard" href="/tbox/consent">동의하고 모아 홈 열기 <span aria-hidden="true">↗</span></a><p class="help">필수 동의를 마치면 내 위젯과 바로가기가 열려요.</p></div><aside class="moa-home-route" aria-label="바로 시작하기"><p class="moa-kicker">어디서 시작할지 고민이라면</p><a data-service="work" href="/community/my-tasks"><span>오늘 할 일을 확인하고 싶어요</span><strong>내 작업 <span aria-hidden="true">↗</span></strong></a><a data-service="library" href="/tbox/"><span>필요한 파일을 찾고 싶어요</span><strong>자료실 <span aria-hidden="true">↗</span></strong></a><a data-service="assistant" href="/tbox/messages"><span>AI에게 질문하고 싶어요</span><strong>메신저에서 모아 AI 선택 <span aria-hidden="true">↗</span></strong></a></aside></section>"##
        )
    } else {
        let (u, uid) = ctx.user.unwrap();
        let mut shortcuts = vec![
            ("work", "업무 홈", "/community/", "work", Some("작업 요약 · 프로젝트 · 공지와 내 할 일 · 담당 작업을 함께 확인해요.")),
            ("library", "자료실", "/tbox/", "library", None),
            ("erp", "ERP", "/erp/", "erp", Some("재고 · 구매 · 단가 · 전표를 관리해요.")),
            ("review", "문서 리뷰", "/review/", "review", Some("HTML · PDF · PPT 페이지별 주석 · 피드백")),
            ("sql", "SQL 워크벤치", "/sql/", "sql", Some("로컬 DuckDB · 병원 오케스트레이션")),
            ("atlas", "데이터 지도", "/atlas/", "atlas", Some("부서별 업무 · 노션/구글/BQ 데이터 지도")),
            ("messages", "메신저", "/tbox/messages", "messages", None),
            ("spaces", "우리 공간", "/community/cafe", "spaces", None),
            ("story", "이야기", story_href, "community", None),
            ("assistant", "PC 비서", "/tbox/welcome?section=pc-assistant", "assistant", None),
            ("account", "계정", "/tbox/settings", "shield", None),
        ];
        if matches!(u.role.as_str(), "Admin" | "Manager") {
            shortcuts.insert(
                3,
                ("fpa", "경영통계", "/fpa/", "fpa", Some("사업장별 손익 · 자금 · 퍼널과 목표 달성률을 한눈에 봐요.")),
            );
        }
        if u.can_admin {
            shortcuts.push(
                ("ops", "서버 · 워치독", "/tbox/admin/servers", "shield", Some("연결 서버 자원 · 보안 점검 · 외부 워치독")),
            );
        }
        let mut sc_html = String::new();
        for (sid, label, href, icon, title_opt) in shortcuts {
            let ic = render_moa_icon(icon);
            let title_attr = match title_opt {
                Some(t) => format!(r#" title="{}""#, escape_html(t)),
                None => String::new(),
            };
            let msg_attrs = if sid == "messages" && launcher_messenger {
                r#" data-messenger-open aria-haspopup="dialog" aria-controls="messenger-window" aria-expanded="false""#
            } else {
                ""
            };
            let _ = write!(
                sc_html,
                r##"<a data-home-shortcut="{sid}" data-shortcut="{sid}" href="{href}"{title_attr}{msg_attrs}><span class="home-shortcut-icon">{ic}</span><span>{label}</span></a>"##
            );
        }
        let can_write = u.role != "Guest";
        let can_adm = u.can_admin;
        let mut tasks: Vec<(&'static str, &'static str, &'static str, &'static str, &'static str)> = Vec::new();
        if can_write {
            tasks.push(("task-add", "업무 홈", "맡은 일 보기 · 할 일 적기", "/community/?guide=task-add", "work"));
        } else {
            tasks.push(("read-work", "업무 홈", "맡은 일 보기", "/community/", "work"));
        }
        if ctx.can_upload_any {
            tasks.push(("file-share", "자료실", "파일 올려서 동료에게 보여 주기", "/tbox/?guide=file-share", "library"));
        } else {
            tasks.push(("read-library", "자료실", "파일 찾기", "/tbox/", "library"));
        }
        if can_write {
            tasks.push(("minutes-write", "업무 홈 › 문서", "회의록 쓰기", "/community/workspace?guide=minutes-write", "work"));
        }
        if can_write && can_adm {
            tasks.push(("notice-post", "업무 홈 › 게시판", "공지 올리기", "/community/?guide=notice-post", "work"));
        }
        if can_write && !ctx.acting {
            tasks.push(("message-send", "메신저", "동료에게 한마디", "/community/?guide=message-send", ""));
        }
        if can_adm {
            tasks.push(("invite-colleague", "계정 관리", "동료 초대하기", "/community/?guide=invite-colleague", ""));
        }
        if let Some(res_id) = ctx.resume_journey {
            if let Some((_, _, text, href, svc)) = tasks.iter().find(|(id, _, _, _, _)| *id == res_id).copied() {
                tasks.insert(0, ("resume", "하던 일 이어 하기", text, href, svc));
            }
        }
        let mut task_links = String::new();
        for (_, place, text, href, svc) in tasks {
            let svc_attr = if svc.is_empty() {
                String::new()
            } else {
                format!(r#" data-service="{svc}""#)
            };
            let _ = write!(
                task_links,
                r##"<a{svc_attr} href="{href}"><span>{place}</span><strong>{text} <span aria-hidden="true">↗</span></strong></a>"##
            );
        }
        let open_attr = if ctx.home_tasks_open { " open" } else { "" };
        let dash_user = escape_html(&u.username);
        let start_js = asset_url(assets_dir, "start.js");
        let product_js = asset_url(assets_dir, "product-home.js");
        format!(
            r##"<section class="home-hero" aria-labelledby="home-title"><h1 id="home-title" class="sr-only">모아 홈</h1><p class="home-wordmark" aria-hidden="true">{wm_hero}</p><form class="home-search" id="home-search" role="search" aria-label="작업 · 문서 · 파일 검색"><span class="icon" data-icon="search"></span><input id="home-search-input" type="search" maxlength="100" autocomplete="off" spellcheck="false" enterkeyhint="search" placeholder="작업 · 문서 · 파일 검색" aria-label="작업 · 문서 · 파일 검색" aria-keyshortcuts="/"></form><nav class="dashboard-service-nav home-shortcuts" id="dashboard-services" tabindex="-1" aria-label="상단 바로가기"></nav><template id="home-shortcut-template">{sc_html}<button type="button" class="home-shortcut--add" data-home-shortcut-add aria-label="바로가기 추가"><span class="home-shortcut-icon" aria-hidden="true">＋</span><span aria-hidden="true">바로가기</span></button></template><details id="home-tasks" class="home-tasks"{open_attr}><summary><span>무엇을 하고 싶으세요?</span><span data-when="closed">펼치기 <span aria-hidden="true">▾</span></span><span data-when="open">접기 <span aria-hidden="true">▴</span></span></summary><nav class="home-tasks__list" aria-label="하고 싶은 일">{task_links}</nav></details></section><details class="home-dashboard" id="home-dashboard" data-user="{dash_user}"><summary class="btn btn--quiet"><span data-when="closed">내 대시보드 <span aria-hidden="true">▾</span></span><span data-when="open">접기 <span aria-hidden="true">▴</span></span></summary><div class="moa-section-head"><h2>내 대시보드</h2><div class="toolbar" id="home-controls"><button type="button" class="btn btn--quiet" id="home-edit">홈 편집</button></div></div><p class="help" id="home-layout-status" role="status"></p><div class="home-widgets" id="home-widgets" data-owner="{uid}" data-start-script="{start_js}" data-product-script="{product_js}">"##
        )
    };

    let signed_sections = if signed {
        let hid = if launcher_live { " hidden" } else { "" };
        let ic_work = render_moa_icon("work");
        let ic_lib = render_moa_icon("library");
        let ic_erp = render_moa_icon("erp");
        let ic_fpa = render_moa_icon("fpa");
        let fpa_card = if ctx
            .user
            .is_some_and(|(u, _)| matches!(u.role.as_str(), "Admin" | "Manager"))
        {
            format!(
                r##"<a class="moa-service-card" data-service="fpa" href="/fpa/"><span class="moa-shortcut-icon">{ic_fpa}</span><span class="moa-service-label">경영통계</span><h3>경영 숫자를 한눈에 봐요</h3><p>사업장별 손익 · 자금 · 퍼널과<br>목표 달성률을 모아서 확인해요.</p><span class="moa-service-go">경영통계 열기 <b aria-hidden="true">↗</b></span></a>
"##
            )
        } else {
            String::new()
        };
        let ic_asst = render_moa_icon("assistant");
        let ic_story = render_moa_icon("community");
        let ic_review = render_moa_icon("review");
        let ic_sql = render_moa_icon("sql");
        let ic_atlas = render_moa_icon("atlas");
        let ic_ops = render_moa_icon("shield");
        let ops_card = if ctx.user.is_some_and(|(u, _)| u.can_admin) {
            format!(
                r##"<a class="moa-service-card" data-service="ops" href="/tbox/admin/servers"><span class="moa-shortcut-icon">{ic_ops}</span><span class="moa-service-label">서버 · 워치독</span><h3>서버와 경보를 점검해요</h3><p>컨테이너 · 보안 점검 · 외부 워치독<br>장애 복구 상태를 확인해요.</p><span class="moa-service-go">서버 · 워치독 열기 <b aria-hidden="true">↗</b></span></a>
"##
            )
        } else {
            String::new()
        };
        let recent_block = if launcher_live {
            r##"<section data-home-widget="recent" class="q-start moa-recent" id="q-start" data-base="/tbox" data-community-base="/community" aria-labelledby="q-start-title"><div class="q-start-head"><h2 id="q-start-title">최근 작업 · 즐겨찾기</h2><button type="button" class="btn btn--quiet btn--small" id="q-start-retry">새로고침</button></div><div class="toolbar"><button type="button" class="btn btn--quiet btn--small" data-start-view="recent" aria-pressed="true">최근</button><button type="button" class="btn btn--quiet btn--small" data-start-view="favorites" aria-pressed="false">즐겨찾기</button></div><div id="q-start-list" class="q-start-list"></div><p id="q-start-status" class="help" role="status"></p><section id="product-home" data-base="/tbox" hidden><div class="q-start-head"><h3>내 공간의 최근 활동</h3><button type="button" class="btn btn--quiet">활동 새로 불러오기</button></div><div data-product-list class="q-start-list"></div><p class="help" role="status" aria-live="polite"></p></section></section>"##
        } else {
            ""
        };
        let msg_attr = if launcher_messenger {
            r#" data-messenger-open aria-haspopup="dialog" aria-controls="messenger-window" aria-expanded="false""#
        } else {
            ""
        };
        let live_work_tool = if launcher_live {
            r##"<a href="/community/my-tasks"><strong>업무 홈</strong><span>오늘 할 일을 확인하세요. ↗</span></a>"##
        } else {
            ""
        };
        format!(
            r##"<section data-home-widget="services" class="moa-choose" id="services" aria-labelledby="moa-choose-title"><div class="moa-section-head"><div><p class="moa-kicker">하나의 계정, 연결된 도구</p><h2 id="moa-choose-title">지금 하려는 일에 맞게.</h2></div></div>
<nav class="moa-services" aria-label="목적에 맞는 공간 선택">
<a class="moa-service-card" data-service="work" href="{community_href}"><span class="moa-shortcut-icon">{ic_work}</span><span class="moa-service-label">업무 홈</span><h3>할 일과 기록을 정리해요</h3><p>작업과 프로젝트를 관리하고,<br>문서로 진행 상황을 남겨요.</p><span class="moa-service-go">업무 홈 열기 <b aria-hidden="true">↗</b></span></a>
<a class="moa-service-card" data-service="library" href="/tbox/"><span class="moa-shortcut-icon">{ic_lib}</span><span class="moa-service-label">자료실</span><h3>팀 파일을 함께 써요</h3><p>파일을 보관하고 찾아보세요.<br>공유 범위를 정해 전달할 수 있어요.</p><span class="moa-service-go">자료실 열기 <b aria-hidden="true">↗</b></span></a>
<a class="moa-service-card" data-service="erp" href="{erp_href}"><span class="moa-shortcut-icon">{ic_erp}</span><span class="moa-service-label">ERP</span><h3>재고와 구매를 관리해요</h3><p>품목 · 거래처 · 발주 · 단가와<br>전표를 모아 계정으로 바로 열어요.</p><span class="moa-service-go">ERP 열기 <b aria-hidden="true">↗</b></span></a>
{fpa_card}<a class="moa-service-card" data-service="review" href="/review/"><span class="moa-shortcut-icon">{ic_review}</span><span class="moa-service-label">문서 리뷰</span><h3>페이지마다 바로 판서해요</h3><p>HTML · PDF · PPT 슬라이드에<br>Excalidraw 주석·피드백을 남겨요.</p><span class="moa-service-go">문서 리뷰 열기 <b aria-hidden="true">↗</b></span></a>
<a class="moa-service-card" data-service="sql" href="/sql/"><span class="moa-shortcut-icon">{ic_sql}</span><span class="moa-service-label">SQL 워크벤치</span><h3>병원 데이터를 직접 엮어요</h3><p>로컬 DuckDB-Wasm과 BigQuery로<br>일일·월간 실적을 자동 오케스트레이션해요.</p><span class="moa-service-go">SQL 워크벤치 열기 <b aria-hidden="true">↗</b></span></a>
<a class="moa-service-card" data-service="atlas" href="/atlas/"><span class="moa-shortcut-icon">{ic_atlas}</span><span class="moa-service-label">데이터 지도</span><h3>부서 업무와 데이터를 찾아요</h3><p>노션 · Google Sheets/Slides · BigQuery<br>Looker 계보와 연월 공백을 한눈에 봐요.</p><span class="moa-service-go">데이터 지도 열기 <b aria-hidden="true">↗</b></span></a>
{ops_card}<a class="moa-service-card" data-service="assistant"{hid} href="/tbox/welcome?section=pc-assistant"><span class="moa-shortcut-icon">{ic_asst}</span><span class="moa-service-label">PC 비서</span><h3>반복하는 일에 도움을 받아요</h3><p>웹에서 AI에게 질문하거나,<br>PC 비서를 연결해 글을 다듬어요.</p><span class="moa-service-go">PC 비서 연결 <b aria-hidden="true">↗</b></span></a>
<a class="moa-service-card" data-service="story"{hid} href="{story_href}"><span class="moa-shortcut-icon">{ic_story}</span><span class="moa-service-label">이야기</span><h3>함께한 순간을 남겨요</h3><p>사진과 짧은 글로 기록하는<br>우리의 일상과 여행 이야기.</p><span class="moa-service-go">이야기 둘러보기 <b aria-hidden="true">↗</b></span></a>
</nav></section>
{recent_block}
<section data-home-widget="tools" class="moa-home-tools" aria-label="연락과 시작 안내"><a href="/tbox/messages"{msg_attr}><strong>메신저 <span class="badge badge--internal" data-message-unread hidden></span></strong><span>동료와 대화를 이어가세요. ↗</span></a><a href="/tbox/welcome"><strong>계정과 연결 설정</strong><span>보안 설정과 연결 안내를 확인하세요. ↗</span></a>{live_work_tool}</section>"##
        )
    } else {
        String::new()
    };

    let feed_inner = if ctx.consent_pending {
        r##"<p class="notice" id="moa-consent-needed">이용약관 동의와 개인정보 처리방침 확인을 마치면 게시판 새 글을 볼 수 있어요. <a href="/tbox/consent">확인하러 가기 →</a></p>"##.to_string()
    } else if signed {
        r##"<div id="moa-board-tabs" class="moa-tabs" role="group" aria-label="게시판"></div><div id="moa-feed"></div><p id="moa-feed-status" role="status" aria-live="polite">게시판 새 글을 불러오고 있어요.</p>"##.to_string()
    } else {
        r##"<div class="moa-community-preview"><div class="moa-avatar-stack" aria-hidden="true"><span>봄</span><span>온</span><span>결</span></div><div><h3>우리끼리 나누는 글은 여기서.</h3><p>함께 쓰는 글과 파일은 로그인 후에 볼 수 있어요.<br>초대 링크를 받았다면, 지금 모아를 시작해 보세요.</p><a class="btn" href="/tbox/join">모아에 함께하기 →</a></div></div>"##.to_string()
    };

    let close_live = if launcher_live { "</div></details>" } else { "" };
    let footer = render_moa_footer();
    let msg_win = if launcher_messenger {
        let (u, uid) = ctx.user.unwrap();
        render_messenger_window(assets_dir, uid, u.can_admin)
    } else if launcher_live {
        render_messenger_unavailable(assets_dir)
    } else {
        String::new()
    };
    let design_dlg = render_design_dialog(prefs);
    let icons = if launcher_live {
        render_icon_templates()
    } else {
        ""
    };

    format!(
        r##"<!doctype html><html lang="ko"{html_attrs}>
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light dark"><meta name="description" content="우리 회사의 일과 자료를 한곳에 모아. 오늘 할 일 · 팀 파일 · 회의록 · 동료와 한마디를 초대받은 동료끼리 계정 하나로."><title>모아 — 우리 회사의 일과 자료를 한곳에</title>
<link rel="icon" type="image/svg+xml" href="{favicon}">
<link rel="stylesheet" href="{app_css}">
<link rel="manifest" href="/tbox/app.webmanifest">
{design_assets}
<script defer src="{moa_js}"></script>
{live_head}
</head><body class="{body_cls}" data-base="/tbox" data-community-base="/community" data-signed="{signed_attr}">
<a class="skip" href="#moa-main">본문으로 건너뛰기</a>
{header_html}
<main class="moa-container" id="moa-main">
{main_top}
{signed_sections}
<details data-home-widget="stories" class="moa-home-extra" id="home-stories"><summary>읽을거리 · 게시판 새 글 <span>읽을거리와 새 소식 펼치기</span></summary><section id="discover" class="moa-discover"><div class="moa-section-head"><div><p class="moa-kicker">잠깐 쉬어 가기</p><h2>오늘, 이런 여유 어때요?</h2></div><span class="moa-muted">모아 에디터의 작은 제안</span></div><div class="moa-tabs" role="group" aria-label="읽을거리 주제"><button type="button" data-topic="all" aria-pressed="true">전체</button><button type="button" data-topic="nature" aria-pressed="false">풍경과 산책</button><button type="button" data-topic="rest" aria-pressed="false">잠깐의 쉼</button></div>
<div class="moa-story-grid">
<button type="button" class="moa-story" data-story="lake" data-category="nature" aria-haspopup="dialog"><div class="moa-story-photo"><img src="/tbox/assets/moa/lake.jpg" width="600" height="450" loading="lazy" alt="산 아래 호수에 비친 작은 집"><span>풍경 수집</span><b aria-hidden="true">↗</b></div><p class="moa-story-meta">잠깐의 쉼 · 1분 읽기</p><h3>가만히 바라보는 것만으로<br>충분한 순간</h3><p>호수에 비친 풍경처럼, 잠깐 마음을 비워요.</p></button>
<button type="button" class="moa-story" data-story="forest" data-category="nature" aria-haspopup="dialog"><div class="moa-story-photo"><img src="/tbox/assets/moa/forest.jpg" width="600" height="450" loading="lazy" alt="초록 숲 사이로 들어오는 햇살"><span>산책의 기쁨</span><b aria-hidden="true">↗</b></div><p class="moa-story-meta">초록 산책 · 1분 읽기</p><h3>늘 걷던 길에서<br>새로운 초록을 찾는 법</h3><p>멀리 떠나지 않아도 발견은 시작되니까요.</p></button>
<button type="button" class="moa-story" data-story="ocean" data-category="rest" aria-haspopup="dialog"><div class="moa-story-photo"><img src="/tbox/assets/moa/ocean.jpg" width="600" height="450" loading="lazy" alt="잔잔하게 밀려오는 푸른 바다의 파도"><span>쉬어 가기</span><b aria-hidden="true">↗</b></div><p class="moa-story-meta">쉬어 가기 · 1분 읽기</p><h3>바쁜 하루 사이,<br>나를 위한 작은 쉼표</h3><p>화면에서 눈을 떼고, 오늘의 여유를 찾아요.</p></button>
</div></section>
<section class="moa-community-feed" aria-labelledby="moa-feed-title"><div class="moa-section-head"><div><h2 id="moa-feed-title">게시판 새 글</h2></div><a href="/community/cafe">우리 공간 열기 ↗</a></div>
{feed_inner}</section>
</details>
{close_live}
</main>{footer}
<dialog class="moa-story-dialog" id="moa-story-dialog" aria-labelledby="moa-story-title"><button class="moa-dialog-close" type="button" id="moa-story-close" aria-label="읽을거리 닫기">×</button><img id="moa-story-image" alt=""><div><p class="moa-kicker">모아의 작은 발견</p><h2 id="moa-story-title"></h2><div id="moa-story-body"></div><a class="btn" href="{story_href}">이야기 앱에 남기기 ↗</a></div></dialog>
{msg_win}
{design_dlg}
{icons}
</body></html>"##
    )
}

pub fn render_space_page(assets_dir: &Path, prefs: &DesignPrefs, high_contrast: bool) -> String {
    let mut html_attrs = prefs.html_attrs();
    if high_contrast && !prefs.high_contrast {
        html_attrs.push_str(r#" data-contrast="high""#);
    }
    let app_css = asset_url(assets_dir, "app.css");
    let design_assets = render_design_css_js(assets_dir);
    let space_css = asset_url(assets_dir, "space-page.css");
    let canvas_css = asset_url(assets_dir, "dashboard-canvas.css");
    let canvas_js = asset_url(assets_dir, "dashboard-canvas.js");
    let widgets_css = asset_url(assets_dir, "dashboard-widgets.css");
    let widgets_js = asset_url(assets_dir, "dashboard-widgets.js");
    let space_js = asset_url(assets_dir, "space-page.js");
    let design_dlg = render_design_dialog(prefs);

    format!(
        r##"<!doctype html><html lang="ko"{html_attrs}>
<head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>공간 · 모아</title>
<link rel="stylesheet" href="{app_css}">
{design_assets}
<link rel="stylesheet" href="{space_css}">
<link rel="stylesheet" href="{canvas_css}">
<script defer src="{canvas_js}"></script>
<link rel="stylesheet" href="{widgets_css}"><script defer src="{widgets_js}"></script>
<script defer src="{space_js}"></script>
</head><body><main class="space-layout" id="space-app" data-base="/tbox" data-community-base="/community">
<nav class="toolbar space-breadcrumb" aria-label="모아 홈"><a href="/">모아 홈으로</a><a href="/tbox/">자료실 열기</a></nav>
<header><h1 id="space-title">공간</h1></header>
<div class="toolbar space-primary-tools"><label class="field"><span>참여 중인 공간</span><select class="input" id="space-picker" disabled></select></label><div id="space-controls" class="toolbar"><button type="button" class="btn" id="space-register" hidden>등록하기</button><button type="button" class="btn btn--quiet" id="space-menu" disabled>공간 메뉴</button></div></div>
<p id="space-status" class="help" role="status" aria-live="polite">공간을 불러오는 중입니다.</p><div id="space-cards" class="space-cards"></div>
</main>{design_dlg}<dialog id="space-dialog" class="space-dialog" aria-label="공간 편집"></dialog></body></html>"##
    )
}

fn render_member_top(
    assets_dir: &Path,
    prefs: &DesignPrefs,
    title: &str,
    member_page: &str,
    user: Option<&PageUser>,
    acting: bool,
    join_csrf: Option<&str>,
    member_window: bool,
) -> String {
    let member_messenger =
        member_window && member_page != "messages" && user.is_some_and(|u| u.role != "Guest" && !acting);
    let mut html_attrs = prefs.html_attrs();
    if user.is_some_and(|u| u.high_contrast && !prefs.high_contrast) {
        html_attrs.push_str(r#" data-contrast="high""#);
    }
    let favicon = asset_url(assets_dir, "moa-favicon.svg");
    let app_css = asset_url(assets_dir, "app.css");
    let design_assets = render_design_css_js(assets_dir);
    let member_js = asset_url(assets_dir, "member.js");

    let welcome_head = if member_page == "welcome" {
        format!(
            r##"<link rel="manifest" href="/tbox/app.webmanifest"><script defer src="{}"></script><script defer src="{}"></script>"##,
            asset_url(assets_dir, "member-install.js"),
            asset_url(assets_dir, "passkey.js"),
        )
    } else {
        String::new()
    };
    let msg_head = if member_page == "messages" {
        format!(
            r##"<script defer src="{}"></script><script defer src="{}"></script><script defer src="{}"></script><script type="module" src="{}"></script>"##,
            asset_url(assets_dir, "moa-local-bridge.js"),
            asset_url(assets_dir, "member-ai.js"),
            asset_url(assets_dir, "member-assist.js"),
            asset_url(assets_dir, "messenger.js"),
        )
    } else {
        String::new()
    };
    let buddy_head = if member_page == "buddy-guide" {
        format!(
            r##"<script defer src="{}"></script>"##,
            asset_url(assets_dir, "pc-buddy-setup.js")
        )
    } else {
        String::new()
    };
    let csrf_attr = match join_csrf {
        Some(c) => format!(r#" data-join-csrf="{}""#, escape_html(c)),
        None => String::new(),
    };
    let wm = render_moa_wordmark();
    let nav_links = if member_page == "join" {
        r##"<a href="/">모아 홈</a><a href="/community/">업무</a><a href="/tbox/login">로그인</a>"##.to_string()
    } else {
        let msg_link = if member_messenger {
            r##"<a id="messenger-open" href="/tbox/messages" data-messenger-open aria-haspopup="dialog" aria-controls="messenger-window" aria-expanded="false">메신저 <span class="badge badge--internal" data-message-unread hidden></span></a>"##
        } else {
            r##"<a href="/tbox/messages">메신저</a>"##
        };
        format!(
            r##"<a href="/">모아 홈</a><a href="/community/">업무</a>{msg_link}<a href="/tbox/settings">내 계정</a>"##
        )
    };
    let unavail = if user.is_some_and(|u| u.role == "Guest" || acting) {
        render_messenger_unavailable(assets_dir)
    } else {
        String::new()
    };
    let usage_guide = if member_page != "join" && user.is_some() {
        format!(
            r##"<link rel="stylesheet" href="{}">
<div id="usage-guide-root" data-base="/community" data-app-base="/tbox">
  <button class="usage-guide-launch" type="button" data-usage-guide-open aria-label="사용 안내 열기">? <span>사용 안내</span></button>
  <p class="usage-guide-notice" id="usage-guide-notice" role="status" hidden></p>
</div>
<script defer src="{}"></script>"##,
            asset_url(assets_dir, "usage-guide.css"),
            asset_url(assets_dir, "usage-guide.js"),
        )
    } else {
        String::new()
    };

    format!(
        r##"<!doctype html><html lang="ko"{html_attrs}><head>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light dark">
<title>{} · 모아</title>
<link rel="icon" type="image/svg+xml" href="{favicon}">
{welcome_head}
<link rel="stylesheet" href="{app_css}">
{design_assets}
{msg_head}
{buddy_head}
<script defer src="{member_js}"></script>
</head><body class="moa-site" data-service="assistant" data-member-page="{member_page}" data-base="/tbox"{csrf_attr}>
<a class="skip" href="#member-main">본문으로 건너뛰기</a>
<header class="moa-nav"><a class="moa-logo" href="/">{wm}<span class="moa-logo-note">우리 회사의 일과 자료를 한곳에 모아.</span></a><nav aria-label="주 메뉴">{nav_links}</nav><p class="legal-links"><a href="/tbox/privacy"><strong>개인정보 처리방침</strong></a> · <a href="/tbox/terms">이용약관</a></p></header>
{unavail}
<main id="member-main" class="moa-member-main">
{usage_guide}"##,
        escape_html(title)
    )
}

pub fn render_member_join_page(assets_dir: &Path, prefs: &DesignPrefs, join_csrf: &str) -> String {
    let top = render_member_top(assets_dir, prefs, "함께 시작해요", "join", None, false, Some(join_csrf), false);
    let footer = render_moa_footer();
    format!(
        r##"{top}
<div class="moa-onboarding">
<aside class="moa-welcome-art"><img src="/tbox/assets/moa/lake.jpg" alt="산과 숲이 잔잔한 호수에 비치는 풍경"><div><span class="moa-kicker">초대받은 동료만</span><h1>반가워요.<br>이제 함께<br>모아볼까요?</h1><p>소소한 이야기부터 새로운 아이디어까지.<br>당신의 자리를 준비했어요.</p></div></aside>
<section class="moa-join-card">
<ol class="moa-steps" aria-label="시작 순서"><li aria-current="step">01 가입</li><li>02 로그인 방법 (선택)</li><li>03 PC 비서 연결 (선택)</li></ol>
<p class="moa-kicker">모아 가입</p><h2>나만의 계정 만들기</h2><p class="moa-muted">아이디와 비밀번호를 정해 주세요. 가입 후 OTP 또는 지문·얼굴·기기 잠금 로그인을 선택할 수 있어요. 나중에 설정해도 됩니다.</p>
<form id="join-form" class="form">
<label class="field"><span>초대 코드</span><input id="join-invite" autocomplete="off" maxlength="64" pattern="[a-f0-9]{{64}}" required><small>초대 링크로 들어오면 자동으로 채워져요. 링크가 없다면 관리자에게 초대를 요청해 주세요.</small></label>
<label class="field"><span>이름</span><input id="join-name" autocomplete="name" maxlength="40" placeholder="함께 부를 이름" required></label>
<label class="field"><span>아이디</span><input id="join-username" autocomplete="username" autocapitalize="none" spellcheck="false" minlength="3" maxlength="64" pattern="[a-z0-9_.-]{{3,64}}" placeholder="영문 소문자, 숫자, _ . -" required></label>
<label class="field"><span>비밀번호</span><input id="join-password" type="password" autocomplete="new-password" minlength="10" maxlength="1024" placeholder="10자 이상" required></label>
<label class="field"><span>비밀번호 확인</span><input id="join-confirm" type="password" autocomplete="new-password" minlength="10" maxlength="1024" required></label>
<p class="moa-muted" id="join-privacy-summary">모아는 가입과 이용을 위해 이름·아이디·비밀번호(되돌릴 수 없게 변환해 저장)·소속 팀을 받고, 이용하며 만든 글·파일·메시지와 접속 기록을 회원 관리·서비스 제공·보안에 씁니다. 계정 정보는 회원인 동안, 메시지와 AI 대화는 1년, 감사 기록은 3년 보관합니다. AI 기능은 처음 쓸 때 국외 전송 동의를 따로 묻습니다. 자세한 내용은 <a href="/tbox/privacy" target="_blank" rel="noopener"><strong>개인정보 처리방침</strong></a>에서 확인하세요.</p>
<label class="field moa-consent-all"><span class="field__label"><input id="join-agree-all" type="checkbox"> <strong>모두 동의합니다</strong> (이용약관 · 만 14세 이상)</span></label>
<label class="field"><span class="field__label"><input id="join-terms" type="checkbox" required aria-describedby="join-terms-help"> 이용약관에 동의합니다 (필수)</span></label>
<p class="legal-links" id="join-terms-help"><a href="/tbox/terms" target="_blank" rel="noopener">이용약관 전문 보기</a></p>
<label class="field"><span class="field__label"><input id="join-age14" type="checkbox" required> 만 14세 이상입니다 (필수)</span></label>
<button class="btn moa-primary" type="submit">가입하고 다음으로 <span aria-hidden="true">→</span></button><p id="member-status" role="status" aria-live="polite"></p>
</form><p class="moa-muted">이미 계정이 있나요? <a href="/tbox/login?to=community">로그인</a></p>
</section></div>
</main>{footer}</body></html>"##
    )
}

pub fn render_invite_request_page(assets_dir: &Path, prefs: &DesignPrefs, join_csrf: &str) -> String {
    let top = render_member_top(assets_dir, prefs, "초대 요청", "join", None, false, Some(join_csrf), false);
    let footer = render_moa_footer();
    let req_js = asset_url(assets_dir, "invite-request.js");
    format!(
        r##"{top}
<section class="panel invite-request" aria-labelledby="invite-request-title">
<div class="panel__head"><h1 class="panel__title" id="invite-request-title">초대 요청</h1><p class="panel__sub">모아는 초대받은 동료만 가입해요. 아래를 남기면 관리자가 확인해요.</p></div>
<form id="invite-request-form" class="form" autocomplete="off" novalidate>
<label class="field"><span class="field__label">이름 (필수)</span><input id="invite-request-name" type="text" maxlength="40" autocomplete="name" required></label>
<label class="field"><span class="field__label">소속 — 회사 · 팀 (필수)</span><input id="invite-request-org" type="text" maxlength="80" autocomplete="organization" required></label>
<label class="field"><span class="field__label">쓰려는 이유 (필수)</span><textarea id="invite-request-reason" rows="5" maxlength="500" required aria-describedby="invite-request-count"></textarea><span class="help" id="invite-request-count" aria-live="polite">0 / 500자</span></label>
<div class="field" data-trap aria-hidden="true"><label for="invite-request-website">웹사이트</label><input id="invite-request-website" name="website" type="text" tabindex="-1" autocomplete="off"></div>
<label class="field"><span class="field__label"><input id="invite-request-agree" type="checkbox" required aria-describedby="invite-request-privacy"> 개인정보 처리방침(초대 요청 항목)을 확인했어요 (필수)</span></label>
<p class="help" id="invite-request-privacy">이름 · 소속 · 이유 · 접속 IP 를 받아 심사에만 쓰고, 처리 뒤 30일 안에 지워요. 이메일 · 전화번호는 받지 않아요. <a href="/tbox/privacy" target="_blank" rel="noopener"><strong>개인정보 처리방침</strong></a></p>
<button class="btn btn--block" type="submit">요청하기</button>
<p id="invite-request-msg" class="msg" role="alert"></p>
</form>
<div id="invite-request-done" hidden>
<p class="ok-note" role="status">요청했어요</p>
<label class="field"><span class="field__label">요청 확인 주소</span><input id="invite-request-url" type="text" readonly></label>
<button id="invite-request-copy" class="btn btn--quiet" type="button">복사</button>
<p id="invite-request-copied" class="help" role="status" aria-live="polite"></p>
<p class="notice">이 주소를 저장해 두세요 — 다시 보여 드릴 수 없어요. 이 주소에서 결과와 초대 링크를 볼 수 있어요.</p>
</div>
</section>
<script defer src="{req_js}"></script>
</main>{footer}</body></html>"##
    )
}

pub fn render_invite_request_status_page(assets_dir: &Path, prefs: &DesignPrefs, join_csrf: &str) -> String {
    let top = render_member_top(assets_dir, prefs, "초대 요청 확인", "join", None, false, Some(join_csrf), false);
    let footer = render_moa_footer();
    let req_js = asset_url(assets_dir, "invite-request.js");
    format!(
        r##"{top}
<section class="panel invite-request" aria-labelledby="invite-status-title" data-invite-status>
<div class="panel__head"><h1 class="panel__title" id="invite-status-title">초대 요청 확인</h1><p class="panel__sub">관리자가 확인한 결과를 여기서 볼 수 있어요.</p></div>
<p id="invite-status-text" role="status" aria-live="polite">확인하고 있어요…</p>
<button id="invite-status-issue" class="btn btn--block" type="button" hidden>초대 링크 받기</button>
<p id="invite-status-issue-help" class="help" hidden>다시 받으면 앞의 링크는 쓸 수 없어요 (최대 3번)</p>
<label class="field" id="invite-status-link-field" hidden><span class="field__label">초대 링크 (7일 · 한 번)</span><input id="invite-status-link" type="text" readonly></label>
<a id="invite-status-join" class="btn btn--block" href="/tbox/join" hidden>가입하기</a>
<a id="invite-status-login" class="btn btn--quiet btn--block" href="/tbox/login" hidden>로그인</a>
<p class="help"><a href="/tbox/request-invite">초대 요청 화면으로</a></p>
</section>
<script defer src="{req_js}"></script>
</main>{footer}</body></html>"##
    )
}

pub fn render_member_welcome_page(
    assets_dir: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    user_id: i64,
    acting: bool,
    app_url: &str,
    installer: Option<&str>,
    pc_assistant_section: bool,
) -> String {
    if pc_assistant_section {
        let top = render_member_top(assets_dir, prefs, "PC 비서 연결", "buddy-guide", Some(user), acting, None, false);
        return format!(
            r##"{top}
<div class="moa-setup-heading">
  <p class="moa-kicker">PC 비서</p>
  <h1>PC 비서 연결하기</h1>
  <p>설치했다면 아래에서 사용할 기능을 고르세요. 기본 AI부터 연결할 수 있어요.</p>
</div>
<p id="member-status" role="status" aria-live="polite"></p>
<p><strong>같은 Windows PC에서 진행해 주세요.</strong> 휴대폰에서는 이 안내를 읽을 수 있지만, 다른 PC의 비서에 연결할 수는 없어요.</p>
<section class="moa-setup-card" id="pc-setup">
  <h2>설치했어요. 이제 연결할게요</h2>
  <p>처음이라면 <strong>기본 AI 연결</strong>로 시작하세요. 모아에서 연결 토큰을 만들고 PC 비서에 한 번 등록합니다.</p>
  <div class="moa-setup-actions" aria-label="연결할 기능">
    <button class="btn" type="button" id="pc-mode-ai" aria-pressed="true">기본 AI 연결 · Gemini</button>
    <button class="btn btn--quiet" type="button" id="pc-mode-files" aria-pressed="false">파일 연결</button>
    <button class="btn btn--quiet" type="button" id="pc-mode-gpt" aria-pressed="false">개인 GPT 연결</button>
  </div>
  <p id="pc-setup-status" role="status" aria-live="polite">내 계정의 연결 가능 기능을 확인하고 있어요…</p>
  <div id="pc-token-setup" hidden>
    <h3 id="pc-token-heading">1. 기본 AI 연결 토큰 만들기</h3>
    <p id="pc-token-description"></p>
    <p id="pc-token-unavailable" hidden>현재 이 계정에서는 이 기능의 연결 토큰을 발급할 수 없어요. 관리자에게 이용 가능 여부를 확인해 주세요.</p>
    <section id="pc-otp-setup" hidden>
      <h3>먼저 인증 앱을 한 번 등록하세요</h3>
      <p>PC 비서가 내 계정으로 동작하도록 연결하려면 본인 확인이 필요해요. 휴대폰의 Google Authenticator 또는 Microsoft Authenticator 같은 인증 앱을 준비하세요.</p>
      <p class="moa-muted">등록하면 비밀번호로 로그인할 때도 인증 앱의 6자리 코드를 입력합니다. 패스키 로그인은 그대로 사용할 수 있어요.</p>
      <button class="btn" type="button" id="pc-otp-start">인증 앱 등록 시작</button>
      <div id="pc-otp-enrollment" hidden>
        <p>인증 앱에서 <strong>계정 추가 → QR 코드 스캔</strong>으로 등록하세요.</p>
        <canvas id="pc-otp-qr" role="img" aria-label="인증 앱 등록용 QR 코드"></canvas>
        <details><summary>QR 코드를 읽을 수 없어요</summary><p>인증 앱에서 ‘설정 키 직접 입력’을 선택하고 아래 키를 입력하세요. 유형은 시간 기반입니다.</p><code id="pc-otp-secret"></code></details>
        <form id="pc-otp-form" class="form">
          <label class="field"><span>인증 앱의 6자리 코드</span><input id="pc-otp-code" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{{6}}" maxlength="6" required></label>
          <button class="btn" type="submit">등록 확인하고 계속</button>
        </form>
      </div>
    </section>
    <form id="pc-token-form" class="form" hidden>
      <label class="field" id="pc-upload-field" hidden><span><input id="pc-upload" type="checkbox"> 파일 업로드도 사용하기</span></label>
      <details><summary>PC 이름 바꾸기 (선택)</summary><label class="field"><span>나중에 구분할 PC 이름</span><input id="pc-token-name" maxlength="50" value="내 PC 비서" required></label></details>
      <label class="field"><span>모아 로그인 비밀번호</span><input id="pc-token-password" type="password" autocomplete="current-password" maxlength="1024" required></label>
      <label class="field"><span>인증 앱의 새로운 6자리 코드</span><input id="pc-token-otp" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{{6}}" maxlength="6" required></label>
      <p class="moa-muted">방금 로그인이나 등록에 쓴 코드는 다시 쓸 수 없어요. 인증 앱의 숫자가 바뀐 뒤 입력하세요.</p>
      <button class="btn" type="submit" id="pc-token-issue">기본 AI 연결 토큰 만들기</button>
    </form>
    <section id="pc-token-result" hidden>
      <h3>2. 복사해서 PC 비서에 등록하세요</h3>
      <p><strong id="pc-token-result-label"></strong> 발급이 완료됐어요. 이제 아래 순서로 PC에 등록하세요.</p>
      <label class="field"><span>이번에 발급한 연결 토큰</span><input id="pc-token-value" type="password" readonly autocomplete="off" spellcheck="false"></label>
      <button class="btn" type="button" id="pc-token-copy">연결 토큰 복사</button>
      <p id="pc-token-expiry" class="moa-muted"></p>
      <ol>
        <li>Windows 작업 표시줄 오른쪽 <strong>∧ → 비서 아이콘 우클릭</strong>으로 메뉴를 엽니다.</li>
        <li><strong id="pc-token-menu"></strong>을 누르고, 복사한 토큰을 붙여 넣은 뒤 확인합니다.</li>
        <li id="pc-token-use"></li>
      </ol>
      <p>토큰은 이 화면에서만 확인할 수 있어요. 다른 사람에게 전달하지 마세요. 이 페이지는 PC에 등록됐는지 자동으로 확인하지 않습니다.</p>
      <p><a href="/tbox/settings" target="_blank" rel="noopener noreferrer">내 계정에서 기존 토큰 관리 · 새 탭</a></p>
    </section>
  </div>
  <p id="pc-gpt-note" hidden>개인 GPT는 아래 안내에 따라 <strong>PC에서 ChatGPT 로그인</strong>으로 연결하세요. 위의 모아 연결 토큰을 발급할 필요는 없어요.</p>
  <noscript><p>연결 토큰 발급을 사용하려면 브라우저에서 JavaScript를 켜 주세요.</p></noscript>
</section>
<details class="moa-setup-card" id="pc-install-guide"><summary>아직 설치하지 않았거나 업데이트가 필요해요</summary>
<section class="moa-setup-card" id="pc-install">
  <span class="moa-step-number">01</span><h2>PC 비서를 준비하세요</h2>
  <p>배포함에서 <strong>update.4 이상</strong> ZIP을 받으세요. 다운로드 확인란을 체크한 뒤 다운로드 버튼을 누릅니다.</p>
  <p><a class="btn" href="/tbox/programs" target="_blank" rel="noopener noreferrer">PC 비서 받기 · 새 탭</a></p>
  <p><strong>ZIP 파일을 우클릭해 ‘압축 풀기’ 또는 ‘모두 추출’을 먼저 하세요.</strong> 압축 파일 안에서 바로 실행하면 필요한 파일을 찾지 못할 수 있어요.</p>
</section>
</details>
<p><a href="/">모아 홈으로</a> · <a href="/tbox/welcome">계정 시작 안내</a></p>
</main></body></html>"##
        );
    }

    let top = render_member_top(assets_dir, prefs, "시작 안내", "welcome", Some(user), acting, None, true);
    let server_val = escape_html(&format!("{}/tbox", app_url.trim_end_matches('/')));
    let installer_block = match installer {
        Some(url) => format!(
            r##"<div class="moa-install-note"><h3>관리자가 제공한 PC 비서</h3><a class="btn" href="{}" target="_blank" rel="noopener noreferrer">PC 비서 다운로드 ↗</a><p class="moa-muted">모바일용 모아 앱과 별도입니다. 배포 파일의 설치 안내와 지원 운영체제를 확인하고, 모아 업무 기능 연결을 지원하는 경우 아래 토큰을 사용하세요.</p></div>"##,
            escape_html(url)
        ),
        None => String::new(),
    };
    let local_buddy = render_member_local_buddy();
    let msg_win = if user.role != "Guest" && !acting {
        render_messenger_window(assets_dir, user_id, user.can_admin)
    } else {
        String::new()
    };

    format!(
        r##"{top}
<div class="moa-setup-heading"><p class="moa-kicker">시작 안내</p><h1>우리, 여기서 시작해요.</h1><p>계정 보호부터 PC 비서 연결까지 한 걸음씩 안내할게요.</p></div>
<ol class="moa-steps" id="welcome-steps"><li>01 계정 ✓</li><li aria-current="step">02 로그인 방법 (선택)</li><li>03 PC 비서 연결 (선택)</li><li>04 시작</li></ol>
<p id="member-status" role="status" aria-live="polite"></p>
<section class="moa-setup-card" id="welcome-security"><span class="moa-step-number">02</span><h2>로그인 방법을 골라 주세요</h2>
<p id="welcome-security-note">비밀번호로 바로 시작할 수 있어요. OTP 또는 지문·얼굴·기기 잠금(패스키)을 원하는 때 추가하세요.</p>
<div class="moa-setup-actions"><button class="btn" id="welcome-choose-passkey" type="button" hidden>지문·얼굴·기기 잠금 등록</button><button class="btn btn--quiet" id="welcome-choose-otp" type="button">OTP 인증 앱 등록</button><a class="btn btn--quiet" id="welcome-security-later" href="#welcome-buddy">나중에 설정하고 계속 →</a></div>
<p id="welcome-passkey-unavailable" class="moa-muted" hidden>이 브라우저에서 패스키를 사용할 수 없어요. Chrome·Safari·Edge 등 기기의 기본 브라우저에서 열어 주세요. OTP나 비밀번호로도 시작할 수 있습니다.</p>
<section id="welcome-passkey" hidden><h3>이 기기를 등록하기</h3><p>기기의 지문·얼굴 또는 잠금 화면으로 본인을 확인합니다. 생체 정보는 모아에 저장되지 않아요. 다음 로그인에서 패스키 또는 비밀번호를 선택할 수 있습니다.</p><form id="welcome-passkey-form" class="form"><label class="field"><span>기기 이름</span><input id="welcome-passkey-name" maxlength="40" value="내 기기" required></label><label class="field"><span>비밀번호 확인</span><input id="welcome-passkey-password" type="password" autocomplete="current-password" maxlength="1024" required></label><label class="field" id="welcome-passkey-otp-field" hidden><span>현재 OTP 코드</span><input id="welcome-passkey-otp" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{{6}}" maxlength="6"></label><p id="welcome-passkey-otp-note" class="moa-muted" hidden>이미 OTP를 사용 중이면 새 기기 등록을 보호하기 위해 이번에만 코드를 확인합니다. 이후 패스키 로그인에는 OTP가 필요하지 않습니다.</p><button class="btn" type="submit">기기에서 확인하고 등록</button><button class="btn btn--quiet" id="welcome-passkey-cancel" type="button">나중에</button></form></section>
<section id="welcome-mfa" hidden><h3>OTP 인증 앱 등록</h3><p>OTP를 켜면 비밀번호 로그인 때 인증 앱의 6자리 코드를 함께 입력해요. 패스키로 로그인할 때는 입력하지 않습니다.</p>
<details><summary>인증 앱이 없나요? 설치 안내 보기</summary><p>휴대폰에 아래 앱 중 하나를 설치하고 돌아와서 ‘OTP 등록 시작’을 눌러 주세요.</p><ul><li>Google Authenticator: <a href="https://play.google.com/store/apps/details?id=com.google.android.apps.authenticator2" target="_blank" rel="noopener noreferrer">Android 설치</a> · <a href="https://apps.apple.com/app/google-authenticator/id388497605" target="_blank" rel="noopener noreferrer">iPhone 설치</a></li><li>Microsoft Authenticator: <a href="https://play.google.com/store/apps/details?id=com.azure.authenticator" target="_blank" rel="noopener noreferrer">Android 설치</a> · <a href="https://apps.apple.com/app/microsoft-authenticator/id983156458" target="_blank" rel="noopener noreferrer">iPhone 설치</a></li></ul></details>
<button class="btn" id="welcome-enroll" type="button">OTP 등록 시작</button>
<div id="welcome-qr-area" hidden><canvas id="welcome-qr" aria-label="OTP 등록 QR 코드"></canvas><p><a id="welcome-otp-link">이 휴대폰의 인증 앱에 추가</a></p><details><summary>QR 코드를 사용할 수 없나요?</summary><p>인증 앱에서 ‘설정 키 입력’과 ‘시간 기반’을 선택하고 아래 키를 입력해 주세요.</p><code id="welcome-secret"></code></details><form id="welcome-otp-form" class="form"><label class="field"><span>인증 앱의 6자리 코드</span><input id="welcome-otp" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{{6}}" maxlength="6" required></label><button class="btn" type="submit">OTP 확인하고 저장</button></form></div></section>
</section>
<section class="moa-setup-card" id="welcome-buddy" hidden><span class="moa-step-number">03</span><h2>앱 설치와 PC 비서도 원하는 만큼</h2><p>설치와 비서 연결은 선택이에요. 지금 시작하거나 나중에 내 계정의 ‘시작 안내’에서 이어갈 수 있습니다.</p>
<section class="moa-install-note" id="member-install" aria-labelledby="member-install-title">
  <h3 id="member-install-title">휴대폰·컴퓨터에 모아 앱 추가하기 <small>(선택)</small></h3>
  <p>모아를 홈 화면이나 바탕화면에서 바로 열 수 있어요. 사진 기록과 메신저의 Gemini 비서는 웹과 같은 계정을 사용합니다. <strong>별도 연결 토큰을 발급하거나 붙여 넣을 필요가 없어요.</strong></p>
  <div class="moa-setup-actions">
    <button class="btn" id="member-install-start" type="button" aria-controls="member-install-help" aria-expanded="false">앱 설치 방법 보기</button>
    <a class="btn btn--quiet" href="/community/">설치 없이 모아 시작하기</a>
  </div>
  <p id="member-install-status" role="status" aria-live="polite" class="moa-muted">설치는 선택 사항입니다. 브라우저에서도 같은 기능을 사용할 수 있어요.</p>
  <div id="member-install-help" hidden>
    <p id="member-install-browser-note" class="notice" hidden>카카오톡 등 앱 안의 브라우저에서는 설치가 제한될 수 있어요. 브라우저 메뉴의 ‘다른 브라우저로 열기’를 선택해 Chrome·Safari·Edge에서 이 화면을 다시 열어 주세요.</p>
    <label class="field"><span>설치할 기기</span><select id="member-install-device"><option value="android">Android 휴대폰·태블릿</option><option value="ios">iPhone·iPad</option><option value="desktop">Windows·Mac 컴퓨터</option></select></label>
    <div id="member-install-android" data-install-guide="android"><h4>Android에 추가하기</h4><ol><li>Chrome에서 모아를 열고 오른쪽 위 메뉴(⋮)를 누릅니다.</li><li>‘홈 화면에 추가’ 또는 ‘앱 설치’를 선택하고 확인합니다.</li><li>홈 화면의 모아 아이콘을 누르면 내 계정으로 시작합니다.</li></ol></div>
    <div id="member-install-ios" data-install-guide="ios" hidden><h4>iPhone·iPad에 추가하기</h4><ol><li>Safari에서 모아를 열고 공유 버튼을 누릅니다.</li><li>‘홈 화면에 추가’를 선택합니다.</li><li>홈 화면의 모아 아이콘을 엽니다.</li></ol></div>
    <div id="member-install-desktop" data-install-guide="desktop" hidden><h4>컴퓨터에 추가하기</h4><ol><li>Chrome 또는 Edge로 모아를 엽니다.</li><li>주소창 오른쪽 설치 아이콘을 선택합니다.</li><li>추가한 모아를 열고 필요하면 로그인해 주세요.</li></ol></div>
  </div>
</section>
<section id="welcome-local-buddy" aria-label="개인 ChatGPT 로컬 비서">{local_buddy}</section>
<details id="welcome-external-buddy"><summary>외부 PC 비서용 연결 토큰 <small>(선택 · 고급 설정)</small></summary>
{installer_block}
<h3>기존 비서의 모아 업무 기능 연결</h3><p class="moa-muted">이미 모아 업무용 tbox-buddy를 사용하는 경우에만 발급하세요.</p>
<p id="welcome-token-protection" class="moa-muted" hidden>웹앱은 로그인만으로 사용할 수 있어요. PC 비서 연결 토큰이 필요한 경우 <a href="#welcome-security">OTP를 먼저 설정</a>해 주세요.</p>
<form id="welcome-token-form" class="form"><label class="field"><span>연결할 기능</span><select id="welcome-scope"></select></label><label class="field"><span>이 PC 이름</span><input id="welcome-token-name" maxlength="50" value="내 PC 비서" required></label><label class="field"><span>비밀번호 확인</span><input id="welcome-password" type="password" autocomplete="current-password" maxlength="1024" required></label><label class="field"><span>새 OTP 코드</span><input id="welcome-token-otp" inputmode="numeric" autocomplete="one-time-code" pattern="[0-9]{{6}}" maxlength="6" required></label><button type="submit" class="btn">연결 토큰 발급</button></form>
<div id="welcome-token-result" class="moa-token-result" hidden><h3>3. 비서 설정에 붙여넣기</h3><p>tbox-buddy의 해당 기능 토큰 칸에 붙여넣고 저장해 주세요. 이 토큰은 한 번만 표시됩니다.</p><label class="field"><span>연결 주소</span><input id="welcome-server" readonly value="{server_val}"></label><label class="field"><span id="welcome-token-label">토큰</span><input id="welcome-token" type="password" readonly autocomplete="off"></label><button id="welcome-token-copy" type="button" class="btn btn--quiet">토큰 복사</button><p id="welcome-token-expiry" class="moa-muted"></p></div>
</details>
<h3>ChatGPT에서 내 글·사진과 여행 계획 다루기</h3>
<p><a class="btn btn--quiet" href="/tbox/mcp-connect">ChatGPT 연결 안내와 설정 →</a></p>
<div class="moa-setup-actions"><a class="btn moa-primary" href="/">설정 없이 모아 둘러보기 →</a><a href="/community/">업무로 가기</a><a href="/tbox/messages">동료에게 인사하기</a></div><p class="moa-muted">비서 연결은 나중에 해도 됩니다. 내 계정의 ‘시작 안내’에서 이어갈 수 있어요.</p>
</section>
{msg_win}
</main></body></html>"##
    )
}

pub fn render_member_messages_page(
    assets_dir: &Path,
    prefs: &DesignPrefs,
    user: &PageUser,
    user_id: i64,
    acting: bool,
) -> (bool, String) {
    if user.role == "Guest" || acting {
        let top = render_member_top(
            assets_dir,
            prefs,
            "메신저 이용 안내",
            "messages-unavailable",
            Some(user),
            acting,
            None,
            false,
        );
        let html = format!(
            r##"{top}<section class="moa-section-head"><div><h1>메신저 이용 안내</h1><p id="member-status" role="status"></p><p>현재 계정 또는 역할로 보기 상태에서는 메신저를 이용할 수 없습니다.</p><p>손님 계정은 허용된 게시글과 자료를 읽을 수 있습니다. 업무상 대화가 필요하면 관리자에게 계정 권한을 확인해 주세요.</p><a class="btn btn--quiet" href="/">홈으로</a></div></section></main></body></html>"##
        );
        return (false, html);
    }

    let top = render_member_top(assets_dir, prefs, "메신저", "messages", Some(user), acting, None, false);
    let self_name = escape_html(&user.username);
    let settings_link = if user.can_admin {
        r##"<a href="/tbox/users#member-ai-settings">AI 연결 설정 ↗</a>"##
    } else {
        ""
    };
    let ops_alert_link = if user.can_admin {
        r##"<a id="message-ops-alerts" class="moa-person moa-person--ops" href="/tbox/admin/servers#watchdog" hidden><span class="moa-avatar" aria-hidden="true">!</span><span>서버 · 워치독 알림</span><small>장애·복구 경보 확인</small><span id="message-ops-unread" class="moa-unread" hidden></span></a>"##
    } else {
        ""
    };
    let assist_dlg = render_member_assist_dialog(user_id, user.can_admin);
    let html = format!(
        r##"{top}
<div class="moa-section-head"><div><p class="moa-kicker">동료와 1:1 대화 · 모아 AI</p><h1>메신저</h1><p class="moa-muted">동료와 1:1로 대화하거나 모아 AI에게 질문하세요.</p></div><a href="/" class="btn btn--quiet">홈으로</a></div>
<p id="member-status" role="status" aria-live="polite"></p>
<div class="moa-messenger"><aside class="moa-people">
<div class="moa-messenger-self" aria-label="현재 로그인한 내 계정">
  <span class="moa-avatar" aria-hidden="true">나</span>
  <div><span class="moa-self-label">내 계정</span><strong id="message-self-name">{self_name}</strong></div>
  <a href="/tbox/settings" aria-label="내 계정 설정">설정</a>
</div>
<button id="message-ai" class="moa-person moa-person--ai" type="button" aria-pressed="false">
  <span class="moa-avatar moa-ai-spark" aria-hidden="true">✦</span><span>모아 AI <b class="moa-ai-badge">AI</b></span><small>회사 공용 AI · 내 대화는 나만 봐요</small>
</button>
{ops_alert_link}
<a class="moa-assist-settings" href="/tbox/welcome?section=pc-assistant">내 PC의 개인 ChatGPT 사용 안내 ↗</a>
<label class="field"><span>동료 · 1:1 대화</span><input type="search" id="message-search" placeholder="이름 또는 아이디" maxlength="64"></label><div id="message-people"></div>
</aside><section class="moa-conversation" aria-label="대화"><header>
<div class="moa-chat-heading"><div><h2 id="message-peer-name">대화 상대를 선택하세요</h2><p id="message-peer-meta" class="moa-muted">대화 상대를 골라 주세요.</p></div><button id="message-ai-new" type="button" class="btn btn--quiet btn--small" hidden>＋ 새 대화</button></div>
<div id="message-ai-tools" class="moa-ai-tools" hidden><label><span class="sr-only">내 AI 대화 기록</span><select id="message-ai-threads" aria-label="내 AI 대화 기록"><option value="0">새 대화</option></select></label><span id="message-ai-remaining"></span></div>
</header>
<div id="message-ai-notice" class="moa-ai-notice" hidden><span>AI에게 보낸 내용과 최근 AI 대화가 Google로 전송됩니다. 무료 API에는 개인정보·기밀을 입력하지 마세요.</span>{settings_link}</div>
<button class="btn btn--quiet" id="message-older" type="button" hidden>이전 대화 불러오기</button>
<div id="message-list" class="moa-message-list" role="log" aria-label="메시지" aria-live="polite"><div class="moa-empty"><span aria-hidden="true">☏</span><h3>짧은 인사로 시작해요.</h3><p>안부도, 궁금한 것도, 함께 나누고 싶은 소식도.</p></div></div>
<div id="message-assist-toolbar" class="moa-compose-tools" hidden><button id="message-assist" type="button" class="btn btn--quiet btn--small" aria-haspopup="dialog">✦ AI 도구</button><span>문장 다듬기 · 맞춤법 · 번역 · 이미지</span><button id="message-assist-undo" type="button" class="btn btn--quiet btn--small" hidden>적용 전으로</button></div>
<form id="message-form" class="moa-compose"><div id="message-attachment" class="moa-attachment-draft" hidden><img id="message-attachment-image" alt="보낼 AI 이미지"><div><strong>AI 이미지 첨부</strong><small>보내기를 누르면 상대에게 전달됩니다.</small></div><button id="message-attachment-remove" type="button" class="btn btn--quiet btn--small">첨부 취소</button></div><label class="field"><span class="sr-only">메시지</span><textarea id="message-text" rows="2" placeholder="메시지를 입력하세요. Enter로 전송, Shift+Enter로 줄바꿈" required disabled></textarea></label><button id="message-send" class="btn" type="submit" disabled>보내기 ↑</button></form>
</section></div>
{assist_dlg}
</main></body></html>"##
    );
    (true, html)
}
