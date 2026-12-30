//! 사용량의 Tauri 명령 — 얇게: 블로킹 풀에서 기억 · 한 번에 하나 규칙(`UsageState`)을 거쳐 `fetch::read_here` 를 부를 뿐이다.
//!
//! 화면이 넘기는 값은 없다 (실행 파일 · 인자 · 경로를 받는 길이 없다). 못 받아도 오류가 아니라 `unavailable` 과 이유를 돌려준다.

use tauri::State;

use super::{UnavailableReason, UsageResult, UsageState, fetch};
use crate::claude::commands::blocking;
use crate::claude::{api_key, exec};
use crate::db::AppDb;
use crate::error::AppError;

#[tauri::command]
pub async fn usage_read(
    state: State<'_, UsageState>,
    db: State<'_, AppDb>,
) -> Result<UsageResult, AppError> {
    let (state, db) = (state.inner().clone(), db.inner().clone());
    blocking(move || {
        // 키로 도는 동안은 구독 한도를 쓰지 않는다 — 세션을 띄우지 않고, 기억도 건드리지 않는다 (빼기로 바꾸면 바로 읽을 수 있게).
        // 여기는 앱이 넘기는 환경 키만 본다. 설정 파일 · helper 의 키는 `fetch` 가 로그인 확인의 답으로 거른다
        if api_key::in_use(&db, exec::api_key_present()) {
            return Ok(UsageResult::unavailable(UnavailableReason::ApiKey));
        }
        Ok(state.read(fetch::read_here))
    })
    .await
}
