//! 환경의 `ANTHROPIC_API_KEY` 를 `claude` 에 넘길지 — **기본은 그대로 넘긴다** (D-60, D-19 의 "기본은 뺀다" 를 대체).
//!
//! Claude Code 의 인증 방법을 앱이 막지 않는다: 키가 있으면 터미널에서 `claude` 를 쓸 때처럼 그 키로 돈다. 대신 키로 요금이 나간다는 것을 화면이 먼저 알리고,
//! 사용자가 고르면 (`claude_api_key_skip`) 이 앱이 띄우는 `claude` 에서만 뺀다. 고른 값은 앱 DB (`app_settings`) 에 남는다.
//! 키의 값은 읽지도 남기지도 않는다 — 있는지만 본다 (`exec::api_key_present`).
//!
//! `claude` 가 아닌 자식(git · 하네스 설치 스크립트 · 로그인 셸)에는 고른 값과 관계없이 넘기지 않는다 (`ClaudeCommand` 의 기본).

use rusqlite::OptionalExtension;
use tauri_plugin_log::log;

use crate::db::AppDb;
use crate::error::AppError;

/// `app_settings` 의 이름. 줄이 있고 값이 `1` 이면 뺀다
const SKIP_KEY: &str = "skip_api_key";

/// 사용자가 키를 빼기로 골랐는가 (고른 적이 없으면 `false` = 그대로 넘긴다).
pub fn skipped(db: &AppDb) -> Result<bool, AppError> {
    db.read(|conn| {
        let value: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                [SKIP_KEY],
                |row| row.get(0),
            )
            .optional()?;
        Ok(value.as_deref() == Some("1"))
    })
}

/// 고른 값을 저장한다. 다음에 띄우는 `claude` 부터 따른다 (돌고 있는 세션은 그대로).
pub fn set_skipped(db: &AppDb, skip: bool) -> Result<(), AppError> {
    db.write(|conn| {
        conn.execute(
            "INSERT INTO app_settings (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            [SKIP_KEY, if skip { "1" } else { "0" }],
        )?;
        Ok(())
    })
}

/// 보여 주기용 `skipped` — DB 를 못 읽으면 기본(그대로 넘김)으로 본다. 세션 시작은 이것을 쓰지 않는다 (`launch::plan_start` 는 오류로 멈춘다).
pub fn skipped_or_default(db: &AppDb) -> bool {
    skipped(db).unwrap_or_else(|err| {
        log::warn!("could not read the API key choice: {err}");
        false
    })
}

/// `claude` 가 환경의 키로 도는가. `present` 는 `exec::api_key_present()`.
pub fn in_use(db: &AppDb, present: bool) -> bool {
    present && !skipped_or_default(db)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::test_util::TempDir;
    use crate::db::DB_FILE;

    #[test]
    fn the_key_is_passed_on_until_the_user_chooses_otherwise() {
        let dir = TempDir::new("apikey-default");
        let db = AppDb::open(&dir.join(DB_FILE));
        assert!(!skipped(&db).unwrap());
        assert!(in_use(&db, true));
        assert!(!in_use(&db, false), "no key, nothing to use");
    }

    #[test]
    fn the_choice_survives_a_restart_and_can_be_undone() {
        let dir = TempDir::new("apikey-choice");
        let path = dir.join(DB_FILE);
        let db = AppDb::open(&path);
        set_skipped(&db, true).unwrap();
        set_skipped(&db, true).unwrap(); // 두 번 골라도 줄은 하나
        drop(db);

        let db = AppDb::open(&path);
        assert!(skipped(&db).unwrap());
        assert!(!in_use(&db, true));
        set_skipped(&db, false).unwrap();
        assert!(!skipped(&db).unwrap());
        assert!(in_use(&db, true));
    }

    #[test]
    fn a_database_that_cannot_be_used_is_an_error_for_a_start_and_the_default_for_display() {
        let dir = TempDir::new("apikey-nodb");
        // 폴더 자리를 DB 파일로 열 수는 없다
        let db = AppDb::open(dir.path());
        assert!(skipped(&db).is_err());
        assert!(set_skipped(&db, true).is_err());
        assert!(!skipped_or_default(&db));
    }
}
