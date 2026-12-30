//! Claude Code 연결 (P3) — 찾기 · 세션 관리자 · 카드 이벤트.
//!
//! 앱은 사용자 PC 의 수정하지 않은 `claude` 를 `-p --input-format stream-json --output-format stream-json` 으로 띄워
//! 한 프로세스로 여러 턴 대화한다 (D-18, D-44). 근거 · 모양: `docs/02-development/notes/P3-01-cli-protocol.md`.
//!
//! - `api_key` — 환경의 `ANTHROPIC_API_KEY` 를 넘길지 (기본 넘김, 사용자가 고르면 뺌 — D-60)
//! - `discover` — 위치 · 버전 · 로그인 상태 · API 키 있음 · 로그인 창 띄우기
//! - `session` — 세션 관리자 (프로세스 · 스레드 · 요청 짝짓기 · 끝내기 · 이어 하기)
//! - `protocol` — 비공식 control protocol (이 파일들 밖에는 필드 이름을 두지 않는다)
//! - `events` — 화면으로 가는 이벤트 · 명령 입출력 모양
//! - `launch` — 세션 시작 계획: 프로젝트 번호 → 폴더, 하네스 `planner` 설정 → 모델 · 수준 (D-47)
//! - `exec` · `process_tree` — 환경 정리 · 창 숨기기 · 프로세스 트리 끄기
//! - `shell_path` — macOS · Linux 에서 `claude` · `node` 를 찾을 `PATH` (로그인 셸에게 물어 한 번만 기억, P11-08)
//! - `workdir` — `--version` · `auth status` · `/usage` 같은 짧은 CLI 가 도는 앱 전용 빈 폴더 (`cli-work`)
//! - `store` — 프로젝트별 세션 ID (앱 DB 의 `sessions` 표) · 옛 `claude-sessions.json` 가져오기
//! - `commands` — Tauri 명령 (얇게: 입력 확인 · 전달만)

pub mod api_key;
pub mod commands;
pub mod discover;
pub mod events;
pub mod exec;
pub mod launch;
pub mod process_tree;
pub mod protocol;
pub mod session;
pub mod shell_path;
pub mod store;
pub mod workdir;

/// 이 앱이 시험해 확인한 CLI 버전 (P3-01). 다르면 막지 않고 경고만 한다. CLI 를 올리면 `scripts/cli-probe` 를 다시 돌린다.
pub const KNOWN_CLI_VERSION: &str = "2.1.296";

/// 단위 시험이 쓰는 임시 폴더 — 버려지면 지운다 (OS 임시 폴더에 시험 흔적이 남지 않게).
#[cfg(test)]
pub(crate) mod test_util {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    pub struct TempDir(PathBuf);

    impl std::ops::Deref for TempDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl TempDir {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "nyanitor-unit-{name}-{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create a temp folder");
            Self(dir)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            // 끝난 세션 · 기록 쓰기 스레드가 아직 DB 파일을 쥐고 있을 수 있다 (Windows 는 열린 파일을 지우지 못한다) — 잠깐 기다리며 다시 시도한다.
            // 한 번만 시도하면 시험 폴더가 가끔 남는다.
            for _ in 0..60 {
                if std::fs::remove_dir_all(&self.0).is_ok() || !self.0.exists() {
                    return;
                }
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}
