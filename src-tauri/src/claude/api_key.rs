//! 환경의 `ANTHROPIC_API_KEY` 를 `claude` 에 넘길지 — **기본은 그대로 넘긴다** (D-60, D-19 의 "기본은 뺀다" 를 대체) — 와,
//! `claude` 가 지금 어느 키로 도는지의 판단 (`ApiKeyUse`).
//!
//! Claude Code 의 인증 방법을 앱이 막지 않는다: 키가 있으면 그대로 넘긴다. 앱은 `claude -p` 로 띄운다 — 터미널의 대화형 `claude` 는 키를 쓸지 한 번 묻고
//! 기억하지만, `-p` 는 묻지 않고 언제나 그 키를 쓴다. 그래서 키로 요금이 나간다는 것을 화면이 먼저 알리고,
//! 사용자가 고르면 (`claude_api_key_skip`) 이 앱이 띄우는 `claude` 에서만 뺀다. 고른 값은 앱 DB (`app_settings`) 에 남는다.
//! 키의 값은 읽지도 남기지도 않는다 — 있는지만 본다 (`exec::api_key_present`).
//!
//! Claude Code **설정 파일**의 키(`settings.json` 의 `env` · `apiKeyHelper`)는 앱이 파일을 읽지 않고, "빼기" 도 닿지 않는다 —
//! CLI 가 알려 주는 `apiKeySource` (`auth status` · `system/init`) 로만 안다. 그 값은 이름만 받는다 (`source_name`).
//!
//! `claude` 가 아닌 자식(git · 하네스 설치 스크립트 · 로그인 셸)에는 고른 값과 관계없이 넘기지 않는다 (`ClaudeCommand` 의 기본).

use rusqlite::OptionalExtension;
use serde::Serialize;
use serde_json::Value;
use tauri_plugin_log::log;

use crate::db::AppDb;
use crate::error::AppError;

/// `app_settings` 의 이름. 줄이 있고 값이 `1` 이면 뺀다
const SKIP_KEY: &str = "skip_api_key";

/// CLI 가 키의 출처를 알려 주는 칸 (`auth status --json` · `system/init`)
const SOURCE_FIELD: &str = "apiKeySource";
/// 이름이 아닌 `apiKeySource` 값 대신 쓰는 글
const UNKNOWN_SOURCE: &str = "other";

/// `claude` 가 지금 어느 키로 도는가 — 화면은 이 값으로 어디로 요금이 나가는지 말한다 (`ClaudeStatus::api_key_use`, `api_key_in_use` 알림의 `detail`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiKeyUse {
    /// 키를 쓰지 않는다
    None,
    /// 앱이 넘긴 환경의 `ANTHROPIC_API_KEY`
    Env,
    /// 앱은 넘기지 않았는데(환경에 없거나 뺐는데) `ANTHROPIC_API_KEY` 로 돈다 — Claude Code 설정 파일의 `env`
    Settings,
    /// Claude Code 설정의 `apiKeyHelper`
    Helper,
    /// 그 밖의 출처 (예: Console 로그인이 저장한 키 — CLI 는 `/login managed key` 라고 답한다)
    Other,
}

impl ApiKeyUse {
    /// CLI 가 알려 준 `apiKeySource` 로 판단한다. `None` = 칸이 없다 (`system/init` 은 구독이면 `none`).
    /// `passes_env_key` 는 앱이 그 `claude` 에 환경의 키를 넘기는가 (`ClaudeCommand::passes_api_key`).
    pub fn from_source(source: Option<&str>, passes_env_key: bool) -> Self {
        match source {
            None | Some("none") => Self::None,
            Some("ANTHROPIC_API_KEY") if passes_env_key => Self::Env,
            Some("ANTHROPIC_API_KEY") => Self::Settings,
            Some("apiKeyHelper") => Self::Helper,
            Some(_) => Self::Other,
        }
    }

    /// CLI 의 상태를 못 읽었을 때 — 환경의 키를 넘기는지로만 판단한다.
    pub fn when_unknown(passes_env_key: bool) -> Self {
        if passes_env_key {
            Self::Env
        } else {
            Self::None
        }
    }

    /// 어느 키인지 알고 있고 그 키로 돈다 — 구독 한도를 쓰지 않는다 (`usage::fetch`). `Other` 는 무엇인지 몰라 넣지 않는다.
    pub fn is_api_key(self) -> bool {
        matches!(self, Self::Env | Self::Settings | Self::Helper)
    }

    /// 알림 `detail` 에 싣는 이름 — serde 이름과 같다
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Env => "env",
            Self::Settings => "settings",
            Self::Helper => "helper",
            Self::Other => "other",
        }
    }
}

/// `apiKeySource` 로 받아도 되는 이름 글자인가 — ASCII 영문 · 숫자 · `_`, 64자 안쪽, `sk-` 로 시작하지 않는 것.
fn is_source_name(raw: &str) -> bool {
    !raw.is_empty()
        && raw.len() <= 64
        && !raw.starts_with("sk-")
        && raw.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// `apiKeySource` 값을 이름으로 — 이름이 아니면 버리고 `other` (키 값이 잘못 들어와도 화면 · 로그로 가지 않게). `null` 은 없는 것.
pub fn source_name(value: &Value) -> Option<&str> {
    match value {
        Value::Null => None,
        Value::String(raw) if is_source_name(raw) => Some(raw),
        _ => Some(UNKNOWN_SOURCE),
    }
}

/// 받은 메시지의 `apiKeySource` 가 이름이 아니면 `other` 로 바꾼다. 바꿨으면 `true` (원본 로그에도 바꾼 글을 남겨야 한다).
pub fn clean_source(message: &mut Value) -> bool {
    let Some(value) = message.get_mut(SOURCE_FIELD) else {
        return false;
    };
    let unusable = match value {
        Value::Null => false,
        Value::String(raw) => !is_source_name(raw),
        _ => true,
    };
    if unusable {
        *value = Value::from(UNKNOWN_SOURCE);
    }
    unusable
}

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
    use crate::db::migrations::VACUUM_STEP;
    use crate::db::{DB_FILE, DbStatus};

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
    fn the_key_in_use_follows_what_the_cli_says_and_what_the_app_passed_on() {
        use ApiKeyUse::{Env, Helper, Other, Settings};
        let no_key = ApiKeyUse::None;
        for (source, passes, expected) in [
            (Option::None, false, no_key),
            (Option::None, true, no_key),
            (Some("none"), false, no_key),
            (Some("ANTHROPIC_API_KEY"), true, Env),
            (Some("ANTHROPIC_API_KEY"), false, Settings),
            (Some("apiKeyHelper"), false, Helper),
            (Some("apiKeyHelper"), true, Helper),
            (Some("other"), false, Other),
            (Some("somethingNew"), true, Other),
        ] {
            assert_eq!(
                ApiKeyUse::from_source(source, passes),
                expected,
                "{source:?} {passes}"
            );
        }
        assert_eq!(ApiKeyUse::when_unknown(true), Env);
        assert_eq!(ApiKeyUse::when_unknown(false), no_key);
    }

    #[test]
    fn the_name_sent_in_a_notice_is_the_name_the_screen_gets_in_the_status() {
        use ApiKeyUse::{Env, Helper, Other, Settings};
        let no_key = ApiKeyUse::None;
        for (used, is_key) in [
            (no_key, false),
            (Env, true),
            (Settings, true),
            (Helper, true),
            (Other, false),
        ] {
            assert_eq!(
                serde_json::to_value(used).unwrap(),
                Value::from(used.as_str())
            );
            assert_eq!(used.is_api_key(), is_key, "{used:?}");
        }
    }

    #[test]
    fn only_a_source_that_is_not_a_name_is_rewritten() {
        use serde_json::json;
        for kept in [
            json!({ "apiKeySource": "none" }),
            json!({ "apiKeySource": "ANTHROPIC_API_KEY" }),
            json!({ "apiKeySource": null }),
            json!({ "type": "system" }),
            json!("apiKeySource"),
        ] {
            let mut message = kept.clone();
            assert!(!clean_source(&mut message), "{kept}");
            assert_eq!(message, kept);
        }
        for odd in [
            json!("sk-ant-api03-SECRET"),
            json!("SECRET value"),
            json!(["SECRET"]),
            json!({ "key": "SECRET" }),
        ] {
            let mut message = json!({ "apiKeySource": odd, "model": "m" });
            assert!(clean_source(&mut message), "{odd}");
            assert_eq!(message, json!({ "apiKeySource": "other", "model": "m" }));
        }
    }

    #[test]
    fn the_choice_survives_the_retry_after_a_vacuum_that_failed() {
        // `VACUUM` 이 실패하면 번호가 `VACUUM_STEP - 1` 로 남고 (`db::upgrade`), 그 상태로도 앱은 돌아 선택을 저장할 수 있다.
        // 다음 실행이 그 번호부터 다시 올려도 선택은 남아야 한다
        let dir = TempDir::new("apikey-vacuum");
        let path = dir.join(DB_FILE);
        let db = AppDb::open(&path);
        set_skipped(&db, true).unwrap();
        drop(db);
        rusqlite::Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", VACUUM_STEP - 1)
            .unwrap();

        let db = AppDb::open(&path);
        assert_eq!(db.status(), DbStatus::Ready);
        assert!(skipped(&db).unwrap());
    }

    #[test]
    fn a_newer_read_only_database_still_tells_the_choice_and_refuses_to_change_it() {
        let dir = TempDir::new("apikey-readonly");
        let path = dir.join(DB_FILE);
        let db = AppDb::open(&path);
        set_skipped(&db, true).unwrap();
        drop(db);
        rusqlite::Connection::open(&path)
            .unwrap()
            .pragma_update(None, "user_version", 9999)
            .unwrap();

        let db = AppDb::open(&path);
        assert!(skipped(&db).unwrap());
        assert_eq!(set_skipped(&db, false).unwrap_err().kind(), "db_read_only");
        assert!(skipped(&db).unwrap());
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
