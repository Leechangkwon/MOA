# Rust 기반 MOA (`moa-rs`) 아키텍처 및 `moa.qaredi.com` 재구축 가이드

- 기준 저장소: `Leechangkwon/MOA` (`main` `64cc21c3c1d1`, 기존 PHP 운영 스냅샷 `v2.80.0`)
- 작업 브랜치: `cloud/rust-moa`
- 대상 도메인: `https://moa.qaredi.com` (Cloudflare Tunnel 경유)
- 목표: 기존 `tbox_re` DB(109개 업무 테이블)·원본 파일 스토리지·보안 계약을 100% 보존하면서, PHP + nginx + Node 중계기 3중 스택을 **단일 Rust 서버(`moa-server`, Axum + Tokio + SQLx)** 로 재구축하고, Google 오픈소스 Modern Web Guidance(`docs/reports/2026-11-19/guidance-252-implementation.csv`)의 적용 대상 규칙을 설계 단계부터 기본 내장한다.

---

## 1. M0 ~ M5 마일스톤 로드맵

| 단계 | 목표 | 핵심 구현 범위 | 완료 기준 |
|---|---|---|---|
| **M0 (현재)** | 기반 · 공통 셸 · `moa.qaredi.com` 연결 골격 | Cargo Workspace(`moa-core`, `moa-db`, `moa-web`, `moa-server`), 엄격 `.env` 로더, 지연 DB 풀, `/`, `/tbox/login`, `/tbox/api/health`, `/tbox/api/time`, Modern Web Guidance CSS/JS, WSL2·Cloudflare 설정 | `cargo test` 통과, `/tbox/api/health` 200/503 계약 확인, `https://moa.qaredi.com` 첫 화면 응답 |
| **M1** | 인증 · 권한 · 감사 로그 | `users`/`sessions`/`permissions`/`audit_logs` 호환, Argon2id 로그인, `__Host-tbox_session` 쿠키, HMAC-SHA256 CSRF, TOTP(2단계), Passkey(`moa.qaredi.com`), 재인증(sudo 15분) | 기존 백업 계정 로그인·권한 거부 403·감사 로그 이중 기록 통과 |
| **M2** | 자료실 (`t-box`) | 권한 폴더 트리(`folders`), 스트리밍 100MB 업로드(MIME·SHA-256·민감정보 패턴), 미리보기·다운로드·공유 링크(`/s/{token}`)·휴지통 | 기존 `storage/` 파일 무결성 대조(`consistency_check`) 및 업로드/다운로드 회귀 통과 |
| **M3** | 업무 · 블록 문서 · 이야기 | `product_spaces`, 프로젝트/할 일, 블록 문서 SSR + 편집 시 ProseMirror 지연 로딩, 사진 이야기(`memories`), 검색 | 초기 읽기 시 편집기 JS 0바이트, 한글 IME·CLS ≤ 0.1 검증 |
| **M4** | 회의 그림판 (Rust 내장 WS) | Axum WebSocket 중계기 내장(`/community/whiteboard-relay`), Excalidraw 연동, 사건 사슬·LWW 저장 | 부하 시험에서 기존 Node 중계기 미달 항목(미리보기 p95 ≤ 300ms) 달성 검증 |
| **M5** | 확장 기능 | 메신저, AI 비서 워커, 원격 OAuth MCP(`/mcp`), 웹 푸시(VAPID `https://moa.qaredi.com`), 관리자·위키 | 전체 통합 회귀 및 보안 자체점검 완료 |

---

## 2. F: 드라이브 + WSL2 (`ext4`) 최적 배치 검토

현재 저장소가 위치한 OneDrive 동기화 폴더(`C:\Users\...\OneDrive - 주식회사 플란랩스\바탕 화면\MOA\MOA`)는 실서비스 개발·운영 환경으로 적합하지 않습니다.

### OneDrive / C: 드라이브에서 벗어나야 하는 이유
1. **빌드 아티팩트 충돌**: Rust `target/` 폴더는 수천~수만 개의 작은 중간 파일을 생성하므로 OneDrive 실시간 동기화가 걸리면 컴파일이 극도로 느려지고 파일 잠금 오류가 발생합니다.
2. **WSL2 I/O 성능 차이**: WSL2에서 Windows NTFS(`/mnt/f/...`) 위에서 `cargo build`를 실행하면 9P 파일시스템 변환 비용 때문에 Linux 네이티브 `ext4` 대비 수 배~수십 배 느립니다.
3. **용량 및 비밀 격리**: 백업 파일(`*.dump.gpg`, `*.tar.gz.gpg`), `backup.key`, `.env`, PostgreSQL 데이터는 클라우드 동기화 폴더 밖에 두어야 합니다.

### 권장 3단 분리 배치 (`F:` 드라이브 활용)

| 구분 | 권장 위치 | 용도 | 비고 |
|---|---|---|---|
| **WSL2 가상 디스크 (`ext4.vhdx`)** | `F:\WSL\Ubuntu-MOA\` | Ubuntu OS, PostgreSQL 데이터, `/srv/moa/rust` 빌드(`cargo`), `/var/lib/tbox-v2/storage` | WSL2 네이티브 `ext4` 성능 + C: 드라이브 용량 절약 |
| **Windows Git 작업본** | `F:\MOA` | Windows IDE/에디터 및 Git 작업 폴더 | OneDrive 동기화 제외 |
| **암호화 백업 보관소** | `F:\MOA-Backups` | `db-*.dump.gpg`, `files-*.tar.gz.gpg`, `*.sha256`, `backup.key` | WSL2 안에서는 `/mnt/f/MOA-Backups`로 읽기 전용 참조 |

#### F: 드라이브로 WSL2 디스크 및 저장소를 배치하는 절차 (Windows 관리자 PowerShell)
```powershell
# 1. F: 드라이브 폴더 준비
New-Item -ItemType Directory -Force -Path F:\MOA, F:\WSL\Ubuntu-MOA, F:\MOA-Backups

# 2. Windows Git 작업본을 F:\MOA로 이동(또는 새로 clone)
git clone https://github.com/Leechangkwon/MOA.git F:\MOA

# 3. WSL2 Ubuntu 설치 후 F:\WSL\Ubuntu-MOA 로 이동 (이미 설치된 배포판 이동 예시)
# wsl --install -d Ubuntu-24.04
# wsl --shutdown
# wsl --export Ubuntu-24.04 F:\WSL\ubuntu-moa.tar
# wsl --import Ubuntu-MOA F:\WSL\Ubuntu-MOA F:\WSL\ubuntu-moa.tar --version 2
```
> WSL2 Ubuntu 내부에서는 Linux 영역(`/srv/moa`)에 저장소를 clone하거나 `F:\MOA`를 참조하되, **`cargo` 빌드 디렉터리(`CARGO_TARGET_DIR`)와 PostgreSQL 데이터는 반드시 WSL2 `ext4` 내부**에 두는 것이 가장 빠르고 안정적입니다.

---

## 3. Cloudflare Tunnel (`https://moa.qaredi.com`) 연결 구조

```text
브라우저 (https://moa.qaredi.com)
   │  HTTPS (Cloudflare Edge 자동 TLS · HSTS · __Host- 쿠키 조건 충족)
   ▼
Cloudflare Tunnel (WSL2 내부 cloudflared)
   │  HTTP ──▶ 127.0.0.1:8080 (공인 포트 개방/공유기 포트포워딩 0)
   ▼
moa-server (Axum)
   ├─ peer IP ∈ TRUSTED_PROXY_IPS (127.0.0.1, ::1) 일 때만 CF-Connecting-IP 신뢰
   └─ PostgreSQL (127.0.0.1:5432 / tbox_re)
```

- **보안 경계**: `moa-server`는 기본적으로 `127.0.0.1:8080`에만 바인딩되므로 외부 인터넷이나 LAN에서 직접 평문 HTTP로 접근할 수 없습니다.
- **실제 방문자 IP 복원**: `moa-server/src/middleware.rs`의 `extract_client_ip`는 TCP peer가 `TRUSTED_PROXY_IPS`(`127.0.0.1,::1`)일 때만 `CF-Connecting-IP` 헤더를 채택하여 헤더 스푸핑을 차단합니다.
- **Cloudflare 설정 팁**: Cloudflare Dashboard의 SSL/TLS 모드는 `Full` 또는 Tunnel Public Hostname(`http://127.0.0.1:8080`)으로 연결하며, `Always Use HTTPS`를 켜 두어 평문 접속을 차단합니다.

---

## 4. 기존 `tbox_re` DB · Argon2id · 스토리지 100% 호환 전략

1. **비밀번호 해시 호환**: 기존 PHP `password_hash(..., PASSWORD_ARGON2ID)`가 생성한 `$argon2id$...` PHC 문자열을 `moa-core::security::verify_argon2id_password`(`argon2` 0.5 crate)로 그대로 검증합니다. 기존 사용자 비밀번호 재설정이 필요 없습니다.
2. **세션 & CSRF 계약 호환**:
   - 쿠키 이름: `__Host-tbox_session` (원문 토큰은 쿠키에만, DB `sessions.id`에는 `sha256_hex` 64자 저장)
   - CSRF 토큰: `HMAC-SHA256(key = APP_SECRET, msg = "csrf:" + session_hash)` — `src/Http.php`와 바이트 단위 동일
3. **스토리지 및 DB 복원 원칙**:
   - `files.stored_name` (`UUID.ext`)과 `/var/lib/tbox-v2/storage` 경로 구조를 유지합니다.
   - 백업 복원은 **리허설 DB(`tbox_re_restore`)에서 체크섬·복호화·테이블 수를 먼저 검증한 뒤** `tbox_re`에 반영하며, 복원 직후 기존 정합성 검사 절차(`consistency_check`)와 파일 SHA-256 대조를 수행합니다.

---

## 5. Google Modern Web Guidance 반영 매핑 (113개 적용 대상 기준)

`docs/reports/2026-11-19/guidance-252-implementation.csv`의 분류 기준을 바탕으로, Rust SSR + 최소 ES 모듈 구조에 반영된 항목과 후속 마일스톤 항목을 구분합니다. (252개 전체 준수 완료를 주장하지 않으며, 초안 8개·비대상 14개는 제외합니다.)

| 가이드 영역 | M0에서 바로 구현된 항목 | M1~M4에서 이어서 구현할 항목 |
|---|---|---|
| **HTML · Accessibility** | `<html lang="ko">`, 시맨틱 랜드마크(`<header>`, `<nav>`, `<main>`, `<footer>`), `.skip-link`, `:focus-visible`, `<label for>`, `aria-describedby`, `aria-live="polite"` 오류 안내 (`moa-web/src/html.rs`, `pages.rs`) | 다이얼로그 포커스 트랩(`<dialog>`), 테이블/트리 키보드 내비게이션, 실물 OS 글자 확대·스크린리더 검증 |
| **Forms · IME** | `autocomplete="username"`/`current-password"`, 네이티브 제약 검증 + 첫 오류 자동 포커스, `reset` 범위 한정 정리, 한글 IME 조합 중 Enter 보호(`isComposing || keyCode === 229`) (`rust/assets/moa-modern.js`) | 업로드 폼 진행률·서버 검사 상태 구분, TOTP/Passkey 폼 자동완성(`webauthn`) |
| **CSS Architecture** | `@layer reset, tokens, layout, components, utilities`, `rem` 기반 간격/글꼴(`respect-os-text-scale`), `prefers-color-scheme: dark`, `[data-contrast="high"]`, `:has(:user-invalid)`, `prefers-reduced-motion: reduce` (`rust/assets/moa-modern.css`) | 자료실·커뮤니티 카드 그리드, Container Queries(`size-aware-styling`) 적용 |
| **Performance** | SSR HTML 즉시 렌더(초기 번들 0 프레임워크), `CompressionLayer`, `content-visibility: auto` 유틸리티, CSS/JS `?v=` 캐시 키 준비 | M3: 읽기 화면에서 ProseMirror/Excalidraw 완전 지연 로딩, 첫 이미지 `fetchpriority="high"`, M4: Rust WS로 그림판 p95 ≤ 300ms |
| **Security · CSP** | strict CSP(`script-src 'self'; style-src 'self'`), 인라인 `<script>`·`style=`·`on*` 0개, `innerHTML` 0, `X-Content-Type-Options: nosniff`, `X-Frame-Options: DENY`, `Cross-Origin-Opener-Policy: same-origin` | M1: `__Host-` 쿠키 + CSRF + 재인증 + 감사 로그, M2: 다운로드 `attachment`·미리보기 sandbox CSP |
