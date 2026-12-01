# MOA Rust 재구축 Milestone 2 (자료실 · 폴더 트리 · 스트리밍 업로드 · 미리보기 · 공유 링크 + UI/UX 보완)

- 상태: 로컬 WSL2 검증 완료 · 운영 서버 반영 대기
- 작업 브랜치: `cloud/rust-moa`
- 기준 main 커밋: `64cc21c` (직전 M1 기록 커밋: `86b1865`)
- 후보 커밋: `cba1839` (M2 전체 구현 + UI 보완), `8cf3be2` (컴파일 보완), `8df1497` (HTTP/HTTPS 쿠키 분기 및 테마 쿠키 키 일치)
- 담당 환경: 로컬 Windows 호스트 + WSL2 `Ubuntu-24.04` (`/srv/moa`) + Cloudflare Tunnel (`https://moa.qaredi.com`)

## 목적과 범위

기존 Qaredi/MOA 자료실 디자인(`.workspace`, `.foldertree`, `.q-file-table`)과 엄격 CSP(`script-src 'self'; style-src 'self'; img-src 'self' data:`) 및 `tbox_re` DB 스키마를 유지한 채 **Milestone 2 자료실 핵심 기능**과 **공통 UI/UX 보완(테마 전환 버튼, 제출 중 로딩 상태, 성공 `.ok-note` 피드백 구분)**을 Rust로 구현하고 격리 DB 통합 테스트 + `https://moa.qaredi.com` 실접속으로 검증했다. 기존 PHP 런타임 파일(`src/`, `public/`, `VERSION`, `CHANGELOG.*`, `deploy/production-state.json`)은 수정하지 않았다.

### 변경 및 추가 파일

- 워크스페이스·의존성
  - `rust/Cargo.toml` (`axum` `multipart`, `tokio` `fs`/`io-util`, `tokio-util` `io`)
  - `rust/crates/moa-core/Cargo.toml`, `rust/crates/moa-server/Cargo.toml`
- `rust/crates/moa-core`
  - `src/lib.rs`, `src/error.rs` (`AppError::PayloadTooLarge` 413 추가)
  - `src/authz.rs` (`can_read_item`, `can_upload_level`, `can_edit_or_delete_item`, `folder_fits_under`; `private` 등급은 Admin도 타인 열람 불가)
  - `src/upload.rs` (허용 확장자 18종, 이중 확장자 차단 36종, 매직 바이트·PDF 능동 스크립트 검사, 미리보기 갈래 매핑)
  - `src/storage.rs` (UUIDv4 2단계 분산 경로 `<base>/<u[0..2]>/<u[2..4]>/<uuid>.<ext>`, 경로 탈출 차단)
- `rust/crates/moa-db`
  - `src/lib.rs`, `src/models.rs` (`TeamRow`, `FolderRow`, `FileListItem`, `ShareLinkRow`, `ShareDownloadInfo`)
  - `src/files.rs` (팀 목록, 폴더 CRUD·빈 폴더 확인, 파일 목록/검색(`ILIKE` 와일드카드 이스케이프)/정렬, 일일 2GB 쿼터, 휴지통·복구, `SELECT ... FOR UPDATE` 기반 공유 링크 1회성 토큰 해시 소비 트랜잭션)
- `rust/crates/moa-server`
  - `src/main.rs`, `src/middleware.rs` (`preview/raw`용 동일 출처 샌드박스 CSP/`SAMEORIGIN` 예외, HTTPS `__Host-tbox_session` / 로컬 HTTP `tbox_session` 분기)
  - `src/files_handlers.rs` (`get_teams`, `get_folders`/`post_folder`/`patch_folder`/`delete_folder`, `get_files`/`post_upload_file`/`get_file_download`/`get_file_preview`/`get_file_preview_raw`/`patch_file`/`delete_file`/`get_trash`/`post_restore_file`, `post_create_share`/`get_file_shares`/`get_shares`/`post_revoke_share`/`get_share_download`)
  - `src/router.rs` (`DefaultBodyLimit::max(101 MiB)` 적용 및 M2 `/tbox/api/*`, `/api/*`, `/s/{token}` 라우트 연결)
- `rust/crates/moa-web` · 프론트 자산
  - `src/html.rs` (`ASSET_VERSION = "m2-1"`), `src/pages.rs` (`data-moa-theme-toggle` 버튼, `render_files_page` + 네이티브 `<dialog>` 5종)
  - `rust/assets/moa-modern.css`, `rust/assets/moa-modern.js` (제로 `innerHTML` · 드래그 앤 드롭·`XHR` 진행률 업로드·미리보기·휴지통·공유 링크·`qaredi_theme` 쿠키 전환)

### 범위 밖 후속 작업 (M3~M4)

- 관리자 사용자·팀·초대·권한 매트릭스 편집·전체 감사 로그 UI 및 WebAuthn 패스키 (M3)
- 메신저·우리 공간(Spaces)·회의 그림판·`F:` 외장 드라이브 GPG 백업 복원 및 운영 서버 통합 (M4)

## 검사

### 1. Rust 단위 테스트 (WSL2 `Ubuntu-24.04`)

- 명령: `wsl -d Ubuntu-24.04 -u root -- /root/.cargo/bin/cargo test --manifest-path /srv/moa/rust/Cargo.toml`
- 결과: **종료 코드 0**, 경고 0건 (`26 passed, 0 failed`: `moa-core` 19개, `moa-web` 7개)

### 2. 격리 DB(`tbox_re_test`) M2 통합 E2E 검증

- 방법: 기존 운영 시험 DB(`tbox_re`) 및 `admin01` 실제 OTP 설정을 건드리지 않기 위해 임시 DB `tbox_re_test` (`db/schema.sql` + `db/seed.sql` + `db/grants.sql` + `e2e_admin`)와 임시 저장소에서 `127.0.0.1:8089`로 검증 후 자동 삭제(`DROP DATABASE tbox_re_test`, 임시 폴더 제거).
- 결과 (**13/13 PASS**, 종료 코드 0):
  1. `e2e_admin` 로그인 + CSRF 발급 (`200`)
  2. `GET /tbox/` 자료실 HTML + `<dialog>` + `v=m2-1` + 인라인 스크립트/스타일 `0`건 (`200`)
  3. `POST /tbox/api/folders` + `GET /tbox/api/folders` (`201`, `200`)
  4. `evil.php.txt` 이중 확장자 거부(`400`), 가짜 PNG(`<?php`) 매직 불일치 거부(`400`), 정상 `.txt`/`.png` 업로드 (`201`)
  5. `GET /tbox/api/files?folder=...` 목록 및 `?q=` 검색 (`200`)
  6. `preview` 텍스트/이미지 + `preview/raw` 바이트 일치 확인 (`200`)
  7. `download` 바이트 SHA-256 일치 확인 (`200`)
  8. `PATCH /tbox/api/files/{id}` 이름/설명 변경 (`200`)
  9-10. 공유 링크 생성(`201`) + 횟수 상한 `max_downloads=2` 적용(`200`, `200`, 3번째 `404`)
  11. `POST /tbox/api/shares/{id}/revoke` 회수 (`200`)
  12. `DELETE /tbox/api/files/{id}` -> 휴지통 목록 -> `restore` 복구 (`200`)
  13. 비어있지 않은 폴더 삭제 차단(`400`) + 빈 폴더 삭제 허용(`200`)
  - 감사 로그 기록 확인: `auth.login`, `folder.create`, `file.upload`, `file.download`, `file.update`, `share.create`, `share.download`, `share.revoke`, `file.delete`, `file.restore`, `folder.delete`

### 3. 실제 HTTPS 확인 (`https://moa.qaredi.com`) 및 저장소 정합성

- `https://moa.qaredi.com` 실접속 확인: `/tbox/api/health`, `/`, `/tbox/login`, `/tbox/assets/rust/moa-modern.{css,js}?v=m2-1` -> HTTP `200`; 미인증 `/tbox/api/files`, `/tbox/api/folders` -> HTTP `401`; `/s/invalidtoken` -> HTTP `404`.
- `tbox_re`의 `admin01` 계정 `mfa_enabled = t` 무변경 확인.
- `python scripts/work_status.py` -> `운영 앱 파일 차이: 0`.

### 미검증 항목

- 실제 데스크톱/모바일 브라우저에서 자료실 업로드·미리보기(PDF/오디오/CSV)·공유·테마 전환 클릭 검수 (사용자의 `admin01` 실제 세션에서 확인 가능)
- 정확히 100MB(104,857,600B) 경계 파일 및 2GB 일일 쿼터 초과 파일 부하 시험
- `F:` 외장 드라이브 GPG 백업 복원 및 기존 운영 파일과의 대조

## 서버 적용

- DB 변경: `tbox_re` 스키마 변경 없음 (기존 `db/schema.sql`의 `teams`, `folders`, `files`, `share_links`, `permissions`, `audit_logs` 테이블 그대로 사용).
- 패키지/설정/서비스:
  - `/usr/local/bin/moa-server`, `/usr/local/bin/moa_admin` M2 릴리스 바이너리 설치
  - `/var/lib/tbox-v2/storage` (`0750 tbox-php:tbox-php`), `/var/lib/tbox-v2/tmp` (`0700 tbox-php:tbox-php`) 생성
  - `moa-rust.service`, `cloudflared.service` 모두 `active`
- 실패 시 대응: `git checkout 86b1865`로 M1 바이너리 재빌드/재시작 즉시 복귀 가능 (DB 변경 없음).

## 배포 결과 (서버에서만 작성)

- 로컬 WSL2 개발 서버(`moa.qaredi.com`) 검증 완료. 실제 운영 서버 통합 시 `deploy/production-state.json`을 갱신한다.
