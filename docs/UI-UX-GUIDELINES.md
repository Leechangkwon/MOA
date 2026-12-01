# MOA Rust (`moa-rs`) 기초 UI/UX 공통 지침

이 문서는 [DESIGN.md](../DESIGN.md)의 시각 규칙(토큰·타이포그래피·고대비·모아 브랜드)과 [Google Modern Web Guidance](reports/2026-11-19/guidance-252-implementation.csv)(접근성·반응형·폼·엄격 CSP)을 결합해, M1~M4 전 화면이 공통으로 지켜야 하는 **기초 UI/UX 규약**을 고정한다.

---

## 0. 원본 대조 · 비임의 생성 원칙 (원본 재구축 완료 시까지 한시 적용)

1. **적용 구간**
   - 이 0장 규칙은 기존 PHP MOA 기능·화면을 Rust(`moa-rs`)로 **원본 수준까지 재구축(원복/패리티 달성)하는 기간 동안만** 적용한다.
   - 원복이 완료되고 **신규 추가 개발** 단계로 넘어가면 0장 제약은 해제되며, 아래 1~5장의 정렬·토큰·접근성·모던 웹 가이던스 규칙만 계속 유지한다.
2. **원본 1:1 대조 및 비임의 생성**
   - 모든 화면 마크업·구조·링크·배치는 개발 직후 반드시 원본 PHP(`src/views/*`, `src/handlers/*`, `public/assets/*`)와 대조한다.
   - 원본에 없던 UI 요소·메뉴·푸터·임의 문구를 임의로 새로 만들지 않는다.
3. **변경이 허용되는 3가지 예외**
   1. **원본의 명백한 버그 수정** (예: `.moa-nav nav a` 데스크톱 세로 정렬 누락) — 원본 파일과 행 근거를 기록한다.
   2. **사용자의 명시적 요청** (예: 2단계 인증 QR 코드, 테마 전환 버튼)
   3. **보안·모던 웹 가이던스 필수 보강** (엄격 CSP, 제로 `innerHTML`, IME 229 방어, `/favicon.ico` 404 방지 등 — 새 시각 요소를 임의 추가하지 않고 동작·보안만 보강)
4. **미이식 항목 처리**
   - 원본에 있는 링크·섹션(예: `/privacy`, `/terms`)이 아직 Rust로 이식되지 않았을 때, 빈자리를 채우기 위해 다른 메뉴나 임의 링크로 대체하지 않고 **이식 전까지 생략**한 뒤 작업 기록의 미이식 목록에만 남긴다.
5. **개발 후 대조 루틴**
   - 각 마일스톤·화면 작업 기록(`docs/work-items/*.md`)에 ① 원본 대응 파일 ② 원본 일치 / 미이식 생략 항목 ③ 원본 버그 수정 근거 ④ 사용자 요청 추가 항목(임의 생성 0건 확인)을 남긴다.

---

## 1. 정렬 · 기준선 규칙 (Alignment & Centerline)

1. **터치 타깃(`min-height: 44px`)의 수직 중앙 정렬 강제**
   - `app.css` 등 공용 스타일에 의해 높이가 `44px` 이상으로 잡히는 `<a>`, `<button>`, `<summary>`는 반드시 `display: inline-flex; align-items: center;`를 갖는다.
   - 일반 블록/인라인 요소에 `min-height: 44px`만 적용되어 글자가 상단에 붙는 현상을 금지한다.
2. **한 줄 헤더 · 툴바 · 액션 바의 중심선 통일**
   - 상단 내비게이션(`.moa-nav nav`) 안의 링크, 계정 칩(`.moa-account`), 버튼(`.btn`)은 공통 세로 기준선을 공유하고 `white-space: nowrap`으로 의도치 않은 줄바꿈을 막는다.
   - `.toolbar` 안의 검색창·`<select>`·버튼은 높이(`40px`, 모바일 터치 타깃은 `44px`)와 `align-items: center`를 맞춘다. `moa.css`의 전역 `select { width: 100%; }`가 `.toolbar`를 깨지 않도록 `.toolbar > select { width: auto; }`를 유지한다.
3. **표 셀 · 배너 정렬**
   - `.files`, `.moa-rust-table`의 `th`, `td`는 `vertical-align: middle`을 기본으로 사용한다.
   - `.moa-workspace-banner`의 `<h1>`은 배너 위계(`clamp(22px, 2.2vw, 27px)`, `font-weight: 600`, `line-height: 1.35`)와 흰색 전경 대비를 유지하고, 우측 CTA 링크는 `inline-flex; align-items: center; min-height: 44px`로 맞춘다.

---

## 2. 토큰 · 타이포그래피 · 테마 일관성

1. **시맨틱 토큰 우선**
   - 색·테두리·배경은 `:root[data-design="moa"]` 토큰(`--bg`, `--surface`, `--surface-2`, `--fg`, `--muted`, `--line`, `--primary`, `--primary-fg`, `--ring`, `--r-card`, `--r-ctl`)만 사용한다.
   - 예외: 모바일 카메라 인식을 위해 QR 코드 컨테이너(`.moa-qr-wrap`)만 다크/고대비에서도 고정 흰 배경(`#ffffff`)과 어두운 모듈(`#111111`)을 유지한다.
2. **글자 위계 · 한글 줄바꿈**
   - `DESIGN.md`의 5단 크기(`12 · 13 · 14 · 16 · 24px`, 배너/히어로 예외 명시)와 굵기(`400 · 500 · 600`) 사다리를 따른다.
   - 본문 및 UI 레이블에는 `word-break: keep-all`을 적용해 한글 어절이 중간에서 잘리지 않게 한다.
3. **밝은 화면 / 어두운 화면 / 고대비 독립성**
   - 헤더 테마 전환 버튼(`[data-moa-theme-toggle]`)은 `qaredi_theme=light|dark` 쿠키(`Path=/; SameSite=Lax`, HTTPS 시 `Secure`)를 기록해 새로고침 시 깜빡임 없이 서버 렌더링부터 테마가 유지되도록 한다.
   - `:root[data-contrast="high"]` 전환 시에도 장식보다 경계선·명도 대비·초점 링(`outline`)이 우선한다.

---

## 3. 인증 상태별 공통 셸(헤더 · 푸터) 일관성

1. **비중복 푸터 원칙 (`content-first-noise-reduction`)**
   - 상단 헤더(`.moa-nav`)에 이미 고정되어 있는 홈 이동 로고(`모아.`), 태그라인, 주 메뉴(`모아 홈 · 자료실 · 내 계정 · 내 활동`) 및 `로그인` 버튼을 하단 푸터에 반복 배치하지 않는다.
   - **로그인 상태**: 얇은 구분선 아래 한 줄짜리 조용한 메타 바(`.moa-footer--quiet`, `12px`, `--muted`)만 두고, 좌측 `모아 사내 워크스페이스`(비클릭 텍스트), 우측 `서비스 상태` 링크만 배치한다.
   - **비로그인 상태**: 좌측에 `모아 · 우리 회사의 일과 자료를 한곳에 모아.` 한 덩어리를 두고(가운데 붕 뜨는 3분할 배치 금지), 우측에는 `서비스 상태`만 둔다.
   - **컨테이너 선 일치**: 푸터의 최대 폭(`1400px`)과 좌우 여백(`48px` / 반응형 `28px` / `18px`)을 `.moa-nav`·`.moa-container`와 동일하게 맞춰 좌우 기준선이 일치하도록 한다.
2. **현재 위치 표시**
   - 상단 내비게이션과 폴더/뷰 탭에서 현재 활성 항목에는 `aria-current="page"` 또는 `aria-pressed="true"`를 부여한다.

---

## 4. 모던 웹 가이던스(Modern Web Guidance) 기본 규칙

1. **엄격한 CSP 및 DOM 안전성**
   - 모든 HTML 문서는 `default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:`를 기본으로 한다(파일 미리보기 `/preview/raw`만 `SAMEORIGIN` + 스크립트 비허용 샌드박스).
   - 인라인 `<script>`, `style="..."`, `on*` 핸들러, `innerHTML` 사용을 금지하고 동적 DOM은 `document.createElement` + `textContent`로만 구성한다.
2. **폼 · 모달 · 피드백**
   - 모든 `<form>`은 한글 조합 중 Enter 오제출을 막는 IME 가드(`isComposing || keyCode === 229`)를 붙인다.
   - 모달은 네이티브 `<dialog>`(`Esc` 및 배경 클릭 닫기)로 구현한다.
   - 요청 진행 중에는 제출 버튼을 비활성화(`aria-busy="true"`)하고, 오류(`.msg`)와 성공(`.ok-note` 또는 `[data-kind="ok"]`) 영역을 명확히 구분한다.
   - `/favicon.ico` 요청은 영구 리다이렉트로 `/tbox/assets/moa-favicon.svg`에 연결해 불필요한 404 콘솔 오류를 없앤다.

---

## 5. 배포 전 UI 점검 체크리스트

- [ ] `1440px`(데스크톱), `900px`(태블릿), `390px`(모바일)에서 헤더·툴바·카드·표가 한쪽으로 치우치거나 잘리지 않는가
- [ ] 라이트 / 다크 / 고대비 모드에서 텍스트 대비와 QR 스캔 카드 가독성이 유지되는가
- [ ] 로그인 전/후 푸터 링크와 상단 내비 `aria-current`가 상태와 일치하는가
- [ ] 앱 자체 정적 자산(`/favicon.ico` 포함)에 404/콘솔 오류가 0건인가
- [ ] `cargo test`의 `moa-web` HTML 검사(인라인 스크립트/스타일 0건, 필수 마크업 확인)가 모두 통과하는가
- [ ] (원복 단계) 원본 PHP 파일과 대조해 임의 생성 요소 0건 및 원본 버그 수정 근거가 기록되었는가
