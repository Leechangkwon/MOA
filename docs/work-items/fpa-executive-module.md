# 경영통계(FP&A) 모듈 1차 탑재 (`/fpa/`)

- 상태: 클라우드 검증 완료·서버 검증 대기 (이 PC의 WSL 로컬 서버에서는 실제 HTTPS 검증까지 마침. `deploy/production-state.json`은 갱신하지 않음)
- 작업 브랜치: `cloud/erp-module`
- 기준 main 커밋: 기준 작업 커밋 `3038ae7` (`cloud/erp-module` 선두)
- 후보 커밋: (인계 시 기록)
- 담당 환경: 클라우드(코드·합성 데이터 검증) + 이 PC WSL(`/srv/moa`, 실제 사업장 자료 연결 검증)

## 목적과 범위

`Total.zip`(서버 관리 · 워치독 · FPA · Approval Hub 백업) 중 **Approval Hub 를 뺀 나머지**를 모아에 싣기로 한 로드맵(`docs/MOA-ROADMAP-2026.md` 2-1절)의 **Phase 1.5**: `3_FPA` 를 모아 **경영통계 `/fpa/`** 로 가져온다. 경영진 통계 목적이므로 **관리자·팀장만** 열 수 있다.

범위 안
- 사업장별 수집 배포본(`배포본.json`)을 읽어 병원·MSO 손익, 자금수지, 퍼널(매출·목표·마케팅·광고·DB·내원), 부서별 인원 합계, 자료 수집 현황을 6개 보기로 제공: 전사 경영 요약 · 손익 · 자금 · 퍼널 · 6개월 추정 시뮬레이션 · 자료 수집 현황.
- 고정 임계치 알림(이익률 3%p↓, 목표 90% 미만, 광고비 35% 초과, 현금 20%↓, 수집 누락). AI 가 숫자를 만들지 않는다.
- 모아 SSO(기존 세션) · 공통 셸 · 앱 전환기 · 테마·다크모드·고대비 그대로 사용.
- 자료 폴더(`FPA_DATA_DIR`)가 없으면 합성 데이터로 동작하고 화면에 `합성 데모` 배지를 띄운다.

범위 밖(후속)
- Phase 2.5: PostgreSQL `fpa_*` 4개 층(월별 이력·시나리오 저장·보고월 확정 스냅샷·자료실/ERP 실적 대조).
- Phase 3.5: 서버 관리 프로그램 · 워치독을 관리자 페이지로.
- 구글 드라이브 → 서버 자동 수집기(`fpa-drive-collector`)는 이번에 옮기지 않았다. 지금은 수집기가 만든 `배포본.json`만 읽는다.
- 기존 FPA 포털의 6개월 추정손익 HTML(시안 4 / v16.1) 이식. 이번 시뮬레이터는 단순 가늠 계산이다.

변경 파일
- 서버: `rust/crates/moa-server/src/fpa.rs`(신규, 파서·집계·합성 데이터), `fpa_handlers.rs`(신규), `main.rs`, `router.rs`(`/fpa`, `/fpa/`, `/fpa/api/summary`, `/fpa/api/refresh`, 로그인 `?to=fpa`, `/fpa/api/` JSON 404), `product_spaces_handlers.rs`(바로가기 id `fpa`)
- 공통: `moa-core/src/config.rs`(`FPA_DATA_DIR`), `authz.rs`(`can_view_fpa`), `moa-web/src/assets.rs`(`min_role`), `shell.rs`(`ShellModule::Fpa`, 아이콘, 도움말, 앱 목록 역할 필터), `p3_pages.rs`(홈 바로가기·서비스 카드는 관리자·팀장에게만)
- 화면: `public/assets/fpa.js`, `fpa.css`(신규), `app.js`(로그인 복귀 키), `dashboard-canvas.js`·`home-dashboard.js`(바로가기 id)
- 설정·문서: `config/apps.json`, `rust/.env.example`, `docs/MOA-ROADMAP-2026.md`, 이 문서

## 보안·개인정보

- 권한: 서버가 `can_view_fpa`(Admin·Manager)로 화면과 API 를 각각 거른다. 화면 숨김에 의존하지 않는다. `역할로 보기` 중에는 보는 역할의 권한이 적용된다.
- `POST /fpa/api/refresh` 는 CSRF 머리글 필수. 실제 자료를 읽은 응답(`fpa.view`, `fpa.refresh`)과 권한 거부(`authz.route`)는 감사 로그에 남긴다. 합성 데이터 열람은 남기지 않는다.
- **급여대장**: 실제 급여대장에는 성명·사번·**주민등록번호**·계약연봉이 있다. 파서는 번호가 매겨진 직원 행의 개수와 `실/부문/부서/소속/팀` 열의 부서명 개수만 세고 나머지 칸은 읽는 즉시 버린다. 응답 구조체에는 개인·금액 필드 자체가 없다.
- 자료 폴더 밖으로 향하는 경로(심볼릭 링크 등)와 16 MiB 초과 파일은 읽지 않는다.
- 실제 자료(`배포본.json`)는 Git·로그·화면 캡처에 남기지 않는다. 합성 데이터로만 테스트를 작성했다.
- CSP 준수: `fpa.js` 는 DOM API(`createElement`·`textContent`·SVG)만 쓰며 문자열 HTML 해석 API · inline style · inline script 가 없다.

## 검사

단위·린트 (WSL `/srv/moa/rust`, cargo 1.100.1)

| 검사 | 결과 |
|---|---|
| `cargo test -p moa-core` | 44 통과 / 0 실패 (`FPA_DATA_DIR` 설정 파싱, `can_view_fpa` 4개 역할 포함) |
| `cargo test -p moa-web` | 16 통과 / 0 실패 (`ShellModule::Fpa` 공통 셸 계약, 앱 목록은 Admin·Manager에게만 경영통계) |
| `cargo test -p moa-server` | 22 통과 / 0 실패 / 1 무시(화면 점검용 합성 덤프) — `fpa` 11개(`parse_ym`, 리팅·다이트 형식, 부산형 자료 부족, 급여 개인정보 비노출, 폴더 탐색 두 형태, 심볼릭 링크 차단, 합성 데이터 모든 위젯), `fpa_handlers` 2개, `erp_proxy` 5개 포함 |
| `scripts/security_lint.sh` | 통과(금지 패턴 0건) |
| `node --check public/assets/fpa.js` | 통과 |
| `fpa.js` 금지어(문자열 HTML 해석 API · eval · style 직접 조작) | 0건 |
| jsdom: 합성 집계로 `fpa.js` 실행 | 34/34 통과 — 6개 보기 전환·사이드바 활성·차트·표·브랜드 필터·시뮬레이터 슬라이더·CSV·새로고침 POST+CSRF·inline style 0·런타임 오류 0 |

실제 HTTPS (`https://moa.qaredi.com`, 이 PC WSL 서버, 합성 계정 Employee·Manager·Admin 사용 후 삭제 — `synth_users=0`) — 실패 0

- 비로그인: `GET /fpa/` 302(`/tbox/login?to=fpa`), `GET /fpa/api/summary` 401, `POST /fpa/api/refresh` 401, 없는 `/fpa/api/x` 404
- 직원: 화면 403(`id="fpa-app"`·`fpa.js` 없음), API 403, 홈·자료실 앱 목록에 경영통계 없음(ERP 는 그대로)
- 팀장: 화면 200, API 200, 홈 앱 목록에 경영통계 있음
- 관리자: 화면 200(`data-service="fpa"`, `fpa.css`, `fpa.js`, 6개 보기 링크, CSRF 토큰), inline style/script 없음, API 200 + `no-store`, 새로고침 POST 200(CSRF 있음) / 403(없음·틀림)
- 정적 자산 `fpa.js`·`fpa.css` 200, 배포 바이트가 체크아웃과 동일
- **실제 사업장 자료 4곳 파싱**: 대구·다이트강남·다이트창원은 병원/MSO 손익 12개월, 자금 10~12개월, 퍼널 12개월, 인원 합계(45·27·20명). 부산은 5/11칸만 수집된 자료라 손익 없음·자금/퍼널만 파싱, `자료 수집 미완료` 알림 표시
- **개인정보 비노출**: 실제 급여대장의 직원 행 232개에서 성명·사번·주민등록번호 292개를 뽑아 응답에 대조 — 문자열 값 일치 0건, 이름 부분 일치 0건, 주민번호 형식 0건
- 실제 응답을 `fpa.js` 에 넣은 jsdom 34/34 통과

## 서버 적용

- DB 변경: 없음 (마이그레이션·테이블 추가 없음)
- 패키지/설정/cron/서비스: 새 패키지 없음. `rust/.env` 에 선택 키 `FPA_DATA_DIR=<절대경로>` 한 줄 추가(기존 키 변경 없음, 없으면 합성 데이터). `moa-rust.service` 재시작 1회, 바이너리 교체. 이 PC에서는 이전 바이너리를 `/usr/local/bin/moa-server.bak-pre-fpa` 로 남김.
- 실제 자료 위치: 서버의 `FPA_DATA_DIR` (이 PC: `/var/lib/tbox-v2/fpa-data`, 소유 `tbox-php`, 디렉터리 0750 / 파일 0640). 필요한 것은 `state/out/사업장/<이름>/최신/배포본.json`(또는 `sites/index.json` + `sites/<이름>.json`)뿐이며 Git 에는 넣지 않는다. `Total.zip` 에서 사업장 최신 배포본 4개만 꺼냈고 사용자 목록(`auth-state`)·원본 엑셀 캐시·이전 기록은 꺼내지 않았다.
- 기존 데이터 보존과 충돌 판정: DB·사용자 데이터 변경 없음. `config/apps.json` 앱 순서만 조정(경영통계 4번, 우리 공간 5번, 이야기 6번).
- 모의 적용과 실제 HTTPS 확인: 위 표. 이 PC WSL 서버에서만 적용했고 운영 서버 반영은 하지 않았다.
- 실패 시 대응: 바이너리를 `moa-server.bak-pre-fpa` 로 되돌리고 `moa-rust.service` 재시작. `.env` 의 `FPA_DATA_DIR` 줄은 그대로 두어도 무해(이전 바이너리는 모르는 키를 무시). DB 삭제/복원 없음.
- 서버 반영 시 순서: 후보 커밋 고정 → 서버 `rust/.env` 에 `FPA_DATA_DIR` 설정과 자료 폴더 준비(권한 `tbox-php` 전용) → 빌드·교체·재시작 → 합성 계정으로 권한 4종·API·개인정보 비노출 확인 → 기록 갱신.

## 미검증 · 후속

- 실제 휴대폰·Safari·스크린리더, 6개 테마별 눈으로 본 확인은 하지 않았다(CSS 변수만 사용, jsdom 은 레이아웃을 보지 못함).
- 구글 드라이브 실시간 수집은 연결하지 않았다. 화면의 숫자는 마지막으로 만들어진 `배포본.json` 기준이며 최신 자금 월은 진행 중인 달일 수 있어 `현금 급감` 알림이 일시적으로 뜰 수 있다.
- PL·자금·퍼널의 단위를 원으로 가정했다. 세 사업장 수치의 규모(월 매출 수억 원)는 상식에 맞지만 재무실 확정 숫자와의 대조는 아직 하지 않았다.
- 시뮬레이터는 단순 가늠 계산(최근 3개월 평균 출발)이며 기존 시안 4 / v16.1 계산식이 아니다.
- 병원과 MSO 단순합산은 내부거래 제거 전 참고값임을 화면에 표시했다. 연결 기준 합산은 재무실 기준 확정 후 추가해야 한다.

## 배포 결과 (서버에서만 작성)

(운영 서버 검증 후 기록)
