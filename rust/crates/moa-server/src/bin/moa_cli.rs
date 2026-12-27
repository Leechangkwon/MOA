#[path = "../cli/mod.rs"]
mod cli;

fn print_usage() {
    eprintln!(
        "사용법: moa_cli <subcommand> [args...]

서브커맨드:
  consistency-check       DB·저장소·격리 디렉터리 정합성 검사
  audit-cli               셸/배치용 감사 이중 기록
  audit-chain             회전된 감사 로그 해시 체인 봉인/검증
  whiteboard-chain        화이트보드 사건 해시 체인 검증
  wiki-check              위키 71편 구조·단계 정합성 검사
  asset-version           커뮤니티/메신저 JS 모듈 버전 해시 검사/갱신
  changelog-md            CHANGELOG.json → CHANGELOG.md 변환
  release-changelog       CHANGELOG.json 항목 생성/삽입 + CHANGELOG.md 갱신
  purge-trash             30일 경과 휴지통 파일 바이트 영구 삭제
  community-purge         커뮤니티 휴지통 30일 영구 삭제
  memories-cleanup        7일 경과 미연결 사진 기록 업로드 정리
  privacy-purge           보관 기간 만료 데이터·탈퇴 계정 정리
  scan-pending            대기 업로드 악성코드 검사(clamscan)
  community-automations   커뮤니티 반복 자동화·웹훅·AI 색인 실행
  assistant-worker        PC 비서 읽기 도구 큐 실행
  diagnostics-rollup      PC 비서 요약 진단 일간/주간 집계
  alerts                  감사·인증 로그 경보 규칙(AL-1..AL-25) 판정
  alert-push              tbox-push 격리 계정의 WebPush 경보 발송
  vapid-keygen            WebPush P-256 VAPID 키 생성/확인
  totp-code               Base32 TOTP 6자리 코드 생성
  brand-icons             모아 192/512 PNG 브랜드 아이콘 생성
  seed-users              로컬 초기·검토 계정 시드
  review-account-setup    검토 계정 초기 비밀번호·TOTP 설정
  backfill-search         검색 색인 백필(qf2)
  backfill-files          파일 검색 색인 백필(qf2b)
  migrate-moa-mini        moa-mini NDJSON 내보내기 데이터를 PostgreSQL atlas_*로 이관"
    );
}

#[tokio::main]
async fn main() {
    let raw_args: Vec<String> = std::env::args().skip(1).collect();
    let Some((subcmd, rest)) = raw_args.split_first() else {
        print_usage();
        std::process::exit(cli::EXIT_BAD_USAGE);
    };

    let code = match subcmd.as_str() {
        "-h" | "--help" | "help" => {
            print_usage();
            cli::EXIT_OK
        }
        "consistency-check" | "consistency_check" => {
            cli::audit_consistency::cmd_consistency_check(rest).await
        }
        "audit-cli" | "audit_cli" => cli::audit_consistency::cmd_audit_cli(rest).await,
        "audit-chain" | "audit_chain" => cli::audit_consistency::cmd_audit_chain(rest).await,
        "whiteboard-chain" | "whiteboard_chain" => {
            cli::audit_consistency::cmd_whiteboard_chain(rest).await
        }
        "wiki-check" | "wiki_check" => cli::audit_consistency::cmd_wiki_check(rest).await,
        "asset-version" | "community-asset-version" | "community_asset_version" => {
            cli::audit_consistency::cmd_asset_version(rest).await
        }
        "changelog-md" | "changelog_md" => cli::audit_consistency::cmd_changelog_md(rest).await,
        "release-changelog" | "release_changelog" => {
            cli::audit_consistency::cmd_release_changelog(rest).await
        }
        "purge-trash" | "purge_trash" => cli::purge_workers::cmd_purge_trash(rest).await,
        "community-purge" | "community_purge" => {
            cli::purge_workers::cmd_community_purge(rest).await
        }
        "memories-cleanup" | "memories_cleanup" => {
            cli::purge_workers::cmd_memories_cleanup(rest).await
        }
        "privacy-purge" | "privacy_purge" => cli::purge_workers::cmd_privacy_purge(rest).await,
        "scan-pending" | "scan_pending" => cli::purge_workers::cmd_scan_pending(rest).await,
        "community-automations" | "community_automations" => {
            cli::purge_workers::cmd_community_automations(rest).await
        }
        "assistant-worker" | "assistant_worker" => {
            cli::purge_workers::cmd_assistant_worker(rest).await
        }
        "diagnostics-rollup" | "client-diagnostics-rollup" | "client_diagnostics_rollup" => {
            cli::purge_workers::cmd_diagnostics_rollup(rest).await
        }
        "alerts" => cli::alerts_ops::cmd_alerts(rest).await,
        "alert-push" | "alert_push" => cli::alerts_ops::cmd_alert_push(rest).await,
        "vapid-keygen" | "vapid_keygen" => cli::alerts_ops::cmd_vapid_keygen(rest).await,
        "totp-code" | "totp_code" => cli::alerts_ops::cmd_totp_code(rest).await,
        "brand-icons" | "brand_icons" => cli::alerts_ops::cmd_brand_icons(rest).await,
        "seed-users" | "seed_users" => cli::alerts_ops::cmd_seed_users(rest).await,
        "review-account-setup" | "review_account_setup" => {
            cli::alerts_ops::cmd_review_account_setup(rest).await
        }
        "backfill-search" | "qf2-backfill-search" | "qf2_backfill_search" => {
            cli::alerts_ops::cmd_backfill_search(rest).await
        }
        "backfill-files" | "qf2b-backfill-files" | "qf2b_backfill_files" => {
            cli::alerts_ops::cmd_backfill_files(rest).await
        }
        "migrate-moa-mini" | "migrate_moa_mini" => {
            cli::migrate_moa_mini::cmd_migrate_moa_mini(rest).await
        }
        other => {
            eprintln!("[사용법 오류] 알 수 없는 서브커맨드: {other}");
            print_usage();
            cli::EXIT_BAD_USAGE
        }
    };

    std::process::exit(code);
}
