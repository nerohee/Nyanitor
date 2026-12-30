//! 지금 어느 키로 도는가 (P11-12) — 가짜 CLI 로 상태 · 세션 알림 · 사용량 · 이어 하기를 본다. 실제 `claude` 는 쓰지 않고 키는 모두 가짜다.
//!
//! 가짜의 `auth status` 는 진짜처럼 `ANTHROPIC_API_KEY` 를 받았으면 그 출처를 답하고, `settings-key` · `key-helper` 는 설정 파일의 키를 흉내 낸다.
//! `NYANITOR_FAKE_KEY_SOURCE` 는 재생하는 `system/init` 의 `apiKeySource` 를 바꾼다.

mod common;

use std::ffi::OsString;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use common::*;
use nyanitor_lib::claude::api_key::{self, ApiKeyUse};
use nyanitor_lib::claude::discover::{self, read_auth};
use nyanitor_lib::claude::events::{SessionEvent, StartRequest};
use nyanitor_lib::claude::exec::ClaudeCommand;
use nyanitor_lib::claude::launch::{self, PlannerChoice};
use nyanitor_lib::projects::Env;
use nyanitor_lib::projects::folder::ForbiddenSet;
use nyanitor_lib::usage::fetch::{FetchConfig, read_with};
use nyanitor_lib::usage::{UnavailableReason, UsageResult};
use tauri_plugin_log::log;

/// 키 값이 있어서는 안 되는 곳에 있는지 찾는 표시
const SECRET: &str = "sk-ant-api03-P1112SECRETVALUE";

/// 이 프로세스의 환경에서 키를 뺀 것 — `with_key` 면 가짜 키를 더한다
fn base_env(with_key: bool) -> Vec<(OsString, OsString)> {
    let mut base: Vec<_> = std::env::vars_os()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("ANTHROPIC_API_KEY"))
        .collect();
    if with_key {
        base.push(("ANTHROPIC_API_KEY".into(), SECRET.into()));
    }
    base
}

fn auth_fake(mode: &str, env_key: bool) -> ClaudeCommand {
    ClaudeCommand::new(fake_exe())
        .with_base_env(base_env(env_key))
        .with_extra_env("NYANITOR_FAKE_AUTH", mode)
}

/// `claude_discover` 가 하는 판단 — 고른 값(`skip`)대로 키를 넘기는 명령으로 묻는다
fn discovered(mode: &str, env_key: bool, skip: bool) -> discover::ClaudeStatus {
    let cmd = auth_fake(mode, env_key).keep_api_key(!skip);
    discover::status_with(Some(&cmd), env_key, Vec::new())
}

// ───────────────────────── 상태 ─────────────────────────

#[test]
fn the_status_says_which_key_is_used_for_every_way_of_having_one() {
    use ApiKeyUse::{Env, Helper, None, Settings};
    // (가짜, 환경에 키, 빼기) → 지금 쓰는 키
    for (mode, env_key, skip, expected) in [
        ("in", false, false, None),
        ("in", false, true, None),
        ("in", true, false, Env),
        ("in", true, true, None),
        // 설정 파일의 키는 앱이 안 넘겨도, 빼기를 골라도 남는다
        ("settings-key", false, false, Settings),
        ("settings-key", false, true, Settings),
        ("settings-key", true, false, Env),
        ("settings-key", true, true, Settings),
        ("key-helper", false, false, Helper),
        ("key-helper", false, true, Helper),
        ("key-helper", true, true, Helper),
    ] {
        let status = discovered(mode, env_key, skip);
        assert_eq!(status.api_key_use, expected, "{mode} {env_key} {skip}");
        // 화면의 단추가 쓰는 칸은 그대로다
        assert_eq!(status.api_key_present, env_key);
        let json = serde_json::to_string(&status).unwrap();
        assert!(!json.contains("P1112SECRET"), "{json}");
    }
}

#[test]
fn an_unreadable_status_is_judged_by_the_environment_key_alone() {
    use ApiKeyUse::{Env, None};
    for (env_key, skip, expected) in [(true, false, Env), (true, true, None), (false, false, None)]
    {
        let status = discovered("garbage", env_key, skip);
        assert_eq!(status.problem.as_deref(), Some("auth_failed"));
        assert_eq!(status.api_key_use, expected, "{env_key} {skip}");
    }
}

#[test]
fn a_source_that_is_not_a_name_becomes_other_and_the_value_goes_nowhere() {
    let cmd = auth_fake("in", false).with_extra_env(
        "NYANITOR_FAKE_AUTH_OUT",
        format!(r#"{{"loggedIn":true,"authMethod":"api_key","apiKeySource":"{SECRET}"}}"#),
    );
    let status = discover::status_with(Some(&cmd), false, Vec::new());
    assert_eq!(status.api_key_use, ApiKeyUse::Other);
    let auth = read_auth(&cmd).unwrap();
    assert_eq!(auth.api_key_source.as_deref(), Some("other"));
    let shown = format!(
        "{status:?} {auth:?} {}",
        serde_json::to_string(&status).unwrap()
    );
    assert!(!shown.contains("P1112SECRET"), "{shown}");
}

// ───────────────────────── 사용량 ─────────────────────────

#[test]
fn usage_is_not_read_while_a_settings_key_or_helper_is_in_use() {
    for mode in ["settings-key", "key-helper"] {
        let root = unique_dir("usage-settings-key");
        let log = root.join("fake.log");
        let cmd = auth_fake(mode, false).with_extra_env("NYANITOR_FAKE_LOG", log.as_os_str());
        let result = read_with(Some(&cmd), false, &FetchConfig::default());
        assert_eq!(
            result,
            UsageResult::unavailable(UnavailableReason::ApiKey),
            "{mode}"
        );
        // 로그인 확인만 했고 `/usage` 세션은 띄우지 않았다
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(calls.contains(r#""auth""#), "{calls}");
        assert!(!calls.contains(r#""-p""#), "{calls}");
    }
}

// ───────────────────────── 세션 알림 ─────────────────────────

/// 지금까지 받은 `api_key_in_use` 의 `detail` 들
fn notices(h: &mut Harness) -> Vec<String> {
    h.seen()
        .iter()
        .filter_map(|e| match e {
            SessionEvent::Warning { code, detail } if code == "api_key_in_use" => {
                Some(detail.clone().unwrap_or_default())
            }
            _ => None,
        })
        .collect()
}

/// 두 턴을 돌린 뒤 세션을 끝낸다 (`system/init` 이 두 번 온다)
fn two_turns(h: &mut Harness) {
    for text in ["하나", "둘"] {
        h.manager.send_message(text).unwrap();
        h.wait_for("turn end", |e| {
            matches!(e, SessionEvent::TurnEnded(_)).then_some(())
        });
    }
    h.manager.stop().unwrap();
    h.wait_ended();
}

/// 환경 키 없이(`env_key` 면 넘기면서) 시작하고, CLI 는 `system/init` 에서 `source` 를 알린다. 시작 직후와 두 턴 뒤의 알림.
fn notices_for(env_key: bool, pass: bool, source: &str) -> (Vec<String>, Vec<String>) {
    let mut h = Harness::new("key-notice");
    let cmd = h
        .fake("two-turns", &[])
        .env("NYANITOR_FAKE_KEY_SOURCE", source);
    let mut plan = h.plan();
    plan.use_api_key = pass;
    h.manager
        .start(plan, cmd.command.clone().with_base_env(base_env(env_key)))
        .unwrap();
    let at_start = notices(&mut h);
    two_turns(&mut h);
    (at_start, notices(&mut h))
}

#[test]
fn the_environment_key_is_announced_at_the_start_and_only_then() {
    let (at_start, all) = notices_for(true, true, "ANTHROPIC_API_KEY");
    assert_eq!(at_start, ["env"]);
    assert_eq!(all, ["env"]);
}

#[test]
fn a_key_only_the_cli_knows_about_is_announced_once_when_the_first_turn_reports_it() {
    for (env_key, source, detail) in [
        (false, "ANTHROPIC_API_KEY", "settings"),
        // 환경 키를 뺐는데 설정 파일의 키로 돈다
        (true, "ANTHROPIC_API_KEY", "settings"),
        (false, "apiKeyHelper", "helper"),
        (false, "/login managed key", "other"),
    ] {
        let (at_start, all) = notices_for(env_key, false, source);
        assert!(at_start.is_empty(), "{source}: {at_start:?}");
        assert_eq!(all, [detail], "{source}");
    }
}

#[test]
fn a_subscription_session_has_no_key_notice() {
    let (at_start, all) = notices_for(true, false, "none");
    assert!(
        at_start.is_empty() && all.is_empty(),
        "{at_start:?} {all:?}"
    );
}

// ───────────────────────── 새지 않는가 ─────────────────────────

/// 앱이 로그에 남긴 글을 모은다 (이 시험 파일의 모든 시험이 함께 쓴다)
struct Captured(Mutex<Vec<String>>);

impl log::Log for Captured {
    fn enabled(&self, _: &log::Metadata<'_>) -> bool {
        true
    }
    fn log(&self, record: &log::Record<'_>) {
        self.0.lock().unwrap().push(record.args().to_string());
    }
    fn flush(&self) {}
}

fn captured_log() -> &'static Captured {
    static LOG: OnceLock<&'static Captured> = OnceLock::new();
    LOG.get_or_init(|| {
        let logger: &'static Captured = Box::leak(Box::new(Captured(Mutex::new(Vec::new()))));
        log::set_logger(logger).expect("no other logger in this test binary");
        log::set_max_level(log::LevelFilter::Trace);
        logger
    })
}

#[test]
fn a_key_value_in_the_source_field_reaches_no_event_record_log_or_error() {
    let logger = captured_log();
    let mut h = Harness::new("key-leak");
    let cmd = h
        .fake("two-turns", &[])
        .env("NYANITOR_FAKE_KEY_SOURCE", SECRET);
    h.start(&cmd).unwrap();
    two_turns(&mut h);
    assert_eq!(notices(&mut h), ["other"]);
    assert!(h.seen().iter().any(|e| matches!(
        e,
        SessionEvent::TurnStarted { api_key_source: Some(source), .. } if source == "other"
    )));
    // 화면으로 간 모든 것 (원본 로그 포함)
    let events = serde_json::to_string(h.seen()).unwrap();
    assert!(!events.contains("P1112SECRET"), "{events}");
    let raw = serde_json::to_string(&h.manager.raw_log()).unwrap();
    assert!(!raw.contains("P1112SECRET"), "{raw}");
    // 앱 DB 에 남은 츄르 기록
    assert!(h.manager.flush_history(WAIT));
    let stored: Vec<Option<String>> =
        h.db.read(|conn| {
            let mut statement = conn.prepare("SELECT api_key_source FROM usage_turns")?;
            let rows = statement.query_map([], |row| row.get(0))?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
        .unwrap();
    assert_eq!(stored, [Some("other".into()), Some("other".into())]);

    // 상태 확인이 실패하는 길의 오류 · 로그에도 받은 글은 없다
    let broken = auth_fake("in", true).keep_api_key(true).with_extra_env(
        "NYANITOR_FAKE_AUTH_OUT",
        format!(r#"{{"loggedIn":"{SECRET}","apiKeySource":"{SECRET}"}}"#),
    );
    let err = read_auth(&broken).unwrap_err();
    assert!(!format!("{err} {err:?}").contains("P1112SECRET"));
    discover::status_with(Some(&broken), true, Vec::new());
    let lines = logger.0.lock().unwrap().join("\n");
    assert!(lines.contains("auth status check failed"), "{lines}");
    assert!(!lines.contains("P1112SECRET"), "{lines}");
}

// ───────────────────────── 이어 하기 ─────────────────────────

#[test]
fn resuming_follows_the_saved_choice_too() {
    for skip in [true, false] {
        let mut h =
            Harness::with_saved_session("key-resume", "00000000-0000-4000-8000-000000000001");
        api_key::set_skipped(&h.db, skip).unwrap();
        let dump = h.root.join("env.txt");
        let cmd = h
            .fake("start", &[])
            .env("NYANITOR_FAKE_ENV_DUMP", dump.clone());
        let env = Env {
            forbidden: ForbiddenSet::new(),
            docs_dir: "docs".into(),
            inspect_deadline: Duration::from_secs(5),
        };
        let info = launch::start_session(
            &h.manager,
            &h.db,
            &env,
            PlannerChoice::default(),
            &StartRequest {
                project_id: 1,
                resume: true,
            },
            cmd.command.clone().with_base_env(base_env(true)),
        )
        .unwrap();
        assert!(info.resumed);
        let names = wait_for_file(&dump, WAIT);
        assert_eq!(
            names.lines().any(|n| n == "ANTHROPIC_API_KEY"),
            !skip,
            "skip {skip}: {names:?}"
        );
        let expected: &[&str] = if skip { &[] } else { &["env"] };
        assert_eq!(notices(&mut h), expected, "skip {skip}");
        h.manager.stop().unwrap();
    }
}
