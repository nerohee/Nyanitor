//! `claude` 찾기 · 버전 · 로그인 상태 (D-19, D-44).
//!
//! 읽는 것: 실행 파일 위치, `claude --version`, `claude auth status --json` 의 `loggedIn` · `authMethod` ·
//! `subscriptionType` · `apiKeySource`(키의 출처 **이름**) 네 개, 환경에 `ANTHROPIC_API_KEY` 가 있는지(있음/없음).
//! 읽지 않는 것: 이메일 · 조직 같은 나머지 필드(받은 글에서 버리고 저장 · 로그 모두 하지 않는다), 토큰 파일, 키체인.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};
use tauri_plugin_log::log;

use super::KNOWN_CLI_VERSION;
use super::api_key::{self, ApiKeyUse};
use super::exec::{self, ClaudeCommand};
use super::shell_path;
#[cfg(any(windows, target_os = "macos"))]
use super::workdir;
use crate::error::AppError;

/// 짧은 명령 하나를 기다리는 최대 시간.
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// `auth status` 출력에서 JSON 시작 자리로 시험해 볼 `{` 의 최대 개수.
const MAX_JSON_STARTS: usize = 32;

/// "찾기" 결과 — 화면의 첫 실행 준비 목록이 쓴다 (D-44: Claude Code 있음 · 로그인됨 · API 키 있음).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeStatus {
    pub found: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub known_version: &'static str,
    /// 확인된 CLI 버전과 같은가 (버전을 못 읽었으면 `None`).
    pub version_matches: Option<bool>,
    pub logged_in: Option<bool>,
    pub auth_method: Option<String>,
    pub subscription_type: Option<String>,
    pub api_key_present: bool,
    /// 사용자가 그 키를 빼고 실행하기로 골랐는가 (`api_key`, D-60).
    pub api_key_skipped: bool,
    /// 지금 `claude` 가 어느 키로 도는가 — 설정 파일의 키는 빼기를 골라도 남는다. 화면은 요금이 어디로 나가는지를 이 값으로 말한다.
    /// (키로 돌면 저장된 로그인이 있어도 `auth_method` 는 `api_key` · `api_key_helper` 다 — CLI 2.1.296 · 2.1.358 확인.)
    pub api_key_use: ApiKeyUse,
    /// 구독이 아닌 곳으로 인증 · 과금할 수 있는 다른 환경 변수의 **이름** (`ANTHROPIC_AUTH_TOKEN`, Bedrock · Vertex 등을 켜는 변수).
    /// 값은 읽지 않고 설정은 그대로 CLI 에 넘긴다 — 알리기만 한다 (D-45).
    pub other_billing: Vec<String>,
    /// 확인 중 막힌 곳 (진단용 짧은 이름, 화면 문구 아님): `version_failed` · `auth_failed`
    pub problem: Option<String>,
}

/// `claude auth status --json` 에서 쓰는 네 필드만.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthInfo {
    pub logged_in: bool,
    pub auth_method: Option<String>,
    pub subscription_type: Option<String>,
    /// 키로 돌 때만 있는 키의 출처 이름 (`ANTHROPIC_API_KEY` · `apiKeyHelper` 등). 이름이 아닌 값은 `other` (`api_key::source_name`)
    pub api_key_source: Option<String>,
}

/// 이 PC 에서 `claude` 실행 파일을 찾는다. 순서: 설정에서 준 경로 → PATH → `~/.local/bin`.
/// PATH 의 상대 경로 칸(`.` 등)은 보지 않는다 (작업 폴더의 파일을 잘못 실행하지 않게).
pub fn locate(
    user_path: Option<&Path>,
    path_var: Option<&OsStr>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(path) = user_path
        && path.is_absolute()
        && path.is_file()
    {
        return Some(path.to_path_buf());
    }
    let names: &[&str] = if cfg!(windows) {
        &["claude.exe", "claude.cmd", "claude.bat"]
    } else {
        &["claude"]
    };
    if let Some(path_var) = path_var {
        for dir in std::env::split_paths(path_var) {
            if !dir.is_absolute() {
                continue;
            }
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    let home = home?;
    let local = home.join(".local").join("bin");
    names
        .iter()
        .map(|name| local.join(name))
        .find(|candidate| candidate.is_file())
}

/// 이 프로세스의 환경(PATH · 홈)으로 찾는다. 못 찾으면 기억한 찾기 결과도 버린다 (`StatusCache`).
/// macOS · Linux 는 앱의 `PATH` 가 아니라 로그인 셸이 알려 준 `PATH` 를 합친 값으로 찾는다 (`shell_path`, P11-08) — Windows 는 환경의 `PATH` 그대로.
/// 못 찾으면 셸에게 `PATH` 를 다시 물어 (10초에 한 번까지) 한 번 더 찾는다 — 설치 · 셸 설정을 고친 뒤 "다시 확인" 이 낡은 값으로 실패하지 않게.
pub fn locate_here(user_path: Option<&Path>) -> Option<PathBuf> {
    let home = std::env::home_dir();
    let mut found = locate(
        user_path,
        shell_path::search_path().as_deref(),
        home.as_deref(),
    );
    if found.is_none() && shell_path::refresh_after_miss() {
        found = locate(
            user_path,
            shell_path::search_path().as_deref(),
            home.as_deref(),
        );
    }
    if found.is_none() {
        forget_status();
    }
    found
}

/// `claude --version` 의 첫 줄에서 버전 숫자만 (예: `2.1.296 (Claude Code)` → `2.1.296`).
pub fn parse_version(output: &str) -> Option<String> {
    let token = output.lines().next()?.split_whitespace().next()?;
    let is_version = token.starts_with(|c: char| c.is_ascii_digit())
        && token
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '+');
    is_version.then(|| token.to_string())
}

pub fn read_version(cmd: &ClaudeCommand) -> Result<String, AppError> {
    let out = cmd
        .run_capture(["--version"], PROBE_TIMEOUT)
        .map_err(|e| AppError::Internal(format!("could not run claude --version: {e}")))?;
    if out.timed_out {
        return Err(AppError::Internal("claude --version timed out".into()));
    }
    if out.code != Some(0) {
        return Err(AppError::Internal(format!(
            "claude --version exited with {:?}",
            out.code
        )));
    }
    parse_version(&out.stdout)
        .ok_or_else(|| AppError::Internal("claude --version printed no version number".into()))
}

/// 글이 JSON 하나이거나 앞에 다른 글이 섞여 있어도 첫 `{` 부터 읽는다. 오류 글에 받은 내용은 넣지 않는다 (이메일이 있을 수 있음).
pub fn parse_auth_status(stdout: &str) -> Result<AuthInfo, AppError> {
    #[derive(Deserialize)]
    struct Raw {
        #[serde(rename = "loggedIn")]
        logged_in: bool,
        #[serde(rename = "authMethod")]
        auth_method: Option<String>,
        #[serde(rename = "subscriptionType")]
        subscription_type: Option<String>,
        /// 모양이 달라도 나머지를 읽을 수 있게 아무 값이나 받고 아래에서 거른다
        #[serde(rename = "apiKeySource", default)]
        api_key_source: serde_json::Value,
    }
    // 앞 글에 `{` 가 있을 수 있다 (`config {default} loaded`) — 읽어지는 첫 `{` 를 찾는다. 시도 횟수는 막아 둔다.
    let mut tried = 0;
    let mut raw: Option<Raw> = None;
    for (start, _) in stdout.match_indices('{').take(MAX_JSON_STARTS) {
        tried += 1;
        let parsed = serde_json::Deserializer::from_str(&stdout[start..])
            .into_iter::<Raw>()
            .next();
        if let Some(Ok(found)) = parsed {
            raw = Some(found);
            break;
        }
    }
    let raw = raw.ok_or_else(|| {
        AppError::Internal(if tried == 0 {
            "auth status printed no JSON".into()
        } else {
            "auth status JSON has an unexpected shape".into()
        })
    })?;
    Ok(AuthInfo {
        logged_in: raw.logged_in,
        auth_method: raw.auth_method.map(short),
        subscription_type: raw.subscription_type.map(short),
        api_key_source: api_key::source_name(&raw.api_key_source).map(str::to_string),
    })
}

/// 화면에 그대로 가는 짧은 이름이라 길이를 막아 둔다.
fn short(text: String) -> String {
    text.chars().take(64).collect()
}

/// `claude auth status --json`. 로그인 안 됨은 종료 코드 1 이지만 JSON 은 똑같이 나오므로 코드는 보지 않는다.
pub fn read_auth(cmd: &ClaudeCommand) -> Result<AuthInfo, AppError> {
    let out = cmd
        .run_capture(["auth", "status", "--json"], PROBE_TIMEOUT)
        .map_err(|e| AppError::Internal(format!("could not run claude auth status: {e}")))?;
    if out.timed_out {
        return Err(AppError::Internal("claude auth status timed out".into()));
    }
    parse_auth_status(&out.stdout)
}

/// 찾기 전체. `cmd` 가 `None` 이면 "못 찾음".
pub fn status(cmd: Option<&ClaudeCommand>, api_key_present: bool) -> ClaudeStatus {
    status_with(cmd, api_key_present, Vec::new())
}

/// `status` + 환경에서 찾은 다른 과금 변수 이름.
pub fn status_with(
    cmd: Option<&ClaudeCommand>,
    api_key_present: bool,
    other_billing: Vec<String>,
) -> ClaudeStatus {
    let mut status = ClaudeStatus {
        found: cmd.is_some(),
        path: cmd.map(|c| c.program().display().to_string()),
        version: None,
        known_version: KNOWN_CLI_VERSION,
        version_matches: None,
        logged_in: None,
        auth_method: None,
        subscription_type: None,
        api_key_present,
        api_key_skipped: false,
        api_key_use: ApiKeyUse::None,
        other_billing,
        problem: None,
    };
    let Some(cmd) = cmd else {
        return status;
    };
    let passes_env_key = api_key_present && cmd.keeps_api_key();
    status.api_key_use = ApiKeyUse::when_unknown(passes_env_key);
    match read_version(cmd) {
        Ok(version) => {
            status.version_matches = Some(version == KNOWN_CLI_VERSION);
            status.version = Some(version);
        }
        Err(err) => {
            log::warn!("claude version check failed: {err}");
            status.problem = Some("version_failed".into());
        }
    }
    match read_auth(cmd) {
        Ok(auth) => {
            status.logged_in = Some(auth.logged_in);
            status.api_key_use =
                ApiKeyUse::from_source(auth.api_key_source.as_deref(), passes_env_key);
            status.auth_method = auth.auth_method;
            status.subscription_type = auth.subscription_type;
        }
        Err(err) => {
            log::warn!("claude auth status check failed: {err}");
            status.problem.get_or_insert_with(|| "auth_failed".into());
        }
    }
    status
}

/// 이 PC 에서 찾아 확인한다. 잘 갖춰진 결과(찾음 · 버전 읽음 · 로그인됨)는 5분 기억한다 (`StatusCache`) —
/// 고양이 집을 열 때마다 `claude --version` · `claude auth status` 를 새로 띄우지 않게.
/// `skip_api_key` 는 사용자가 고른 값 — 세션과 같은 환경으로 물어야 "로그인됨" 이 맞다 (키만 있고 로그인이 없어도 키를 넘기면 쓸 수 있다).
pub fn status_here(skip_api_key: bool) -> ClaudeStatus {
    let cmd = locate_here(None).map(|path| ClaudeCommand::new(path).keep_api_key(!skip_api_key));
    let mut status = STATUS_CACHE.status(cmd.as_ref(), || {
        status_with(
            cmd.as_ref(),
            exec::api_key_present(),
            exec::other_billing_vars(),
        )
    });
    status.api_key_skipped = skip_api_key;
    // 못 찾았으면 `status_with` 는 고른 값을 알 길이 없다 — 여기서 판단한다
    if !status.found {
        status.api_key_use = ApiKeyUse::when_unknown(status.api_key_present && !skip_api_key);
    }
    status
}

/// 기억한 찾기 결과를 버린다 — 다음 `status_here` 가 프로세스를 새로 띄운다.
/// 부르는 곳: 로그인 창을 띄울 때(`open_login_window`), `claude` 를 못 찾았을 때(`locate_here`), 세션 시작이 CLI 를 못 띄웠을 때(`session.rs`),
/// 턴이 인증 오류로 끝났을 때(`forget_status_after_auth_error`). 기억은 5분이 지나거나 실행 파일이 바뀌어도 저절로 버려진다.
pub fn forget_status() {
    STATUS_CACHE.forget();
}

/// 턴이 끝날 때 받은 API 오류 번호가 인증 오류(401 · 403)이면 기억한 찾기 결과를 버린다 (로그인이 풀렸는데 "로그인됨" 이 남지 않게).
pub fn forget_status_after_auth_error(api_error_status: Option<i64>) {
    if matches!(api_error_status, Some(401 | 403)) {
        forget_status();
    }
}

/// 기억하는 시간 (사용량 기억과 같게 — `usage::CacheConfig::ok_ttl`)
pub const STATUS_TTL: Duration = Duration::from_secs(5 * 60);

/// 기억한 결과가 어느 실행 파일의 것인가 — 경로 · 수정 시각 · 크기. 달라지면(지워졌거나 업데이트됐다) 다시 확인한다.
/// API 키를 넘기는지도 본다 — 넘기고 안 넘기고에 따라 로그인 상태가 다를 수 있다 (D-60).
#[derive(Debug, Clone, PartialEq, Eq)]
struct Fingerprint {
    program: PathBuf,
    modified: Option<SystemTime>,
    len: u64,
    keep_api_key: bool,
}

impl Fingerprint {
    /// 실행 파일이 없으면 `None`
    fn of(cmd: &ClaudeCommand) -> Option<Self> {
        let program = cmd.program();
        let meta = std::fs::metadata(program).ok()?;
        Some(Self {
            program: program.to_path_buf(),
            modified: meta.modified().ok(),
            len: meta.len(),
            keep_api_key: cmd.keeps_api_key(),
        })
    }
}

struct Entry {
    print: Fingerprint,
    status: ClaudeStatus,
    at: Instant,
}

/// 찾기 결과 기억 (P10-08, D-55). 기억하는 것은 **잘 갖춰진 결과**(찾음 · 버전 읽음 · 로그인됨 · 문제 없음)뿐이다 —
/// 못 찾았거나 로그인이 안 됐거나 읽다 막힌 결과는 기억하지 않는다. 그래서 사용자가 로그인하거나 설치한 뒤 화면의 "다시 확인" 이
/// 같은 명령을 다시 불러도 낡은 답이 나오지 않는다 (명령에 "다시 확인" 인자가 없다).
///
/// 같은 때 여러 번 불러도 (집 · 채팅이 함께 열린다) 프로세스는 한 번만 띄운다 — 뒤에 온 호출은 앞의 확인이 끝나기를 기다렸다 그 결과를 받는다.
/// 확인하는 동안 `forget` 이 불렸으면 그 결과는 기억하지 않는다 (그 확인은 로그인 전 상태를 본 것일 수 있다).
pub struct StatusCache {
    entry: Mutex<Option<Entry>>,
    /// `forget` 이 불릴 때마다 오른다 — 확인하는 사이에 불렸는지 알아본다
    generation: AtomicU64,
    /// 확인(프로세스 띄우기)은 한 번에 하나
    probing: Mutex<()>,
    ttl: Duration,
}

/// 한 번 읽은 결과를 기억해도 되는가
fn cacheable(status: &ClaudeStatus) -> bool {
    status.found
        && status.version.is_some()
        && status.logged_in == Some(true)
        && status.problem.is_none()
}

impl StatusCache {
    pub const fn new(ttl: Duration) -> Self {
        Self {
            entry: Mutex::new(None),
            generation: AtomicU64::new(0),
            probing: Mutex::new(()),
            ttl,
        }
    }

    fn entry(&self) -> MutexGuard<'_, Option<Entry>> {
        self.entry.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// 기억을 버린다
    pub fn forget(&self) {
        let mut entry = self.entry();
        self.generation.fetch_add(1, Ordering::SeqCst);
        *entry = None;
    }

    fn lookup(&self, print: &Fingerprint) -> Option<ClaudeStatus> {
        let mut entry = self.entry();
        let hit = entry
            .as_ref()
            .is_some_and(|e| &e.print == print && e.at.elapsed() < self.ttl);
        if hit {
            return entry.as_ref().map(|e| e.status.clone());
        }
        // 낡았거나 다른 실행 파일의 것이다
        *entry = None;
        None
    }

    /// `cmd` 의 찾기 결과 — 기억한 것이 있고 아직 맞으면 그것, 아니면 `probe` 를 돌려 (한 번에 하나) 결과를 기억할 만하면 기억한다.
    /// `cmd` 가 `None` (못 찾음) 이거나 실행 파일이 사라졌으면 기억을 버리고 `probe` 의 결과를 그대로 준다.
    pub fn status(
        &self,
        cmd: Option<&ClaudeCommand>,
        probe: impl FnOnce() -> ClaudeStatus,
    ) -> ClaudeStatus {
        let Some(print) = cmd.and_then(Fingerprint::of) else {
            self.forget();
            return probe();
        };
        if let Some(hit) = self.lookup(&print) {
            return hit;
        }
        let _turn = self.probing.lock().unwrap_or_else(PoisonError::into_inner);
        // 기다리는 동안 앞 호출이 채웠을 수 있다
        if let Some(hit) = self.lookup(&print) {
            return hit;
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let status = probe();
        if cacheable(&status) {
            let mut entry = self.entry();
            if self.generation.load(Ordering::SeqCst) == generation {
                *entry = Some(Entry {
                    print,
                    status: status.clone(),
                    at: Instant::now(),
                });
            }
        }
        status
    }
}

/// 앱 전체가 쓰는 기억 (`status_here`)
static STATUS_CACHE: StatusCache = StatusCache::new(STATUS_TTL);

/// `cmd.exe /C start ...` 에 넘길 글. 새 콘솔 창에서 `claude auth login` 이 돈다.
/// 경로에 따옴표나 `%` 가 있으면 cmd 가 다르게 읽을 수 있어 거절한다.
#[cfg_attr(not(windows), allow(dead_code))]
fn login_command_line(program: &Path) -> Result<OsString, AppError> {
    let text = program.to_string_lossy();
    if text.contains(['"', '%']) || text.chars().any(char::is_control) {
        return Err(AppError::InvalidInput(
            "claude path has characters that cannot be passed to the login window".into(),
        ));
    }
    let mut line = OsString::from("/C start \"Nyanitor login\" \"");
    line.push(program.as_os_str());
    line.push("\" auth login");
    Ok(line)
}

/// 로그인 창을 띄울 `cmd.exe` 의 절대 경로: `<SystemRoot>\System32\cmd.exe` (`SystemRoot` 가 없거나 비었으면 `C:\Windows`).
#[cfg_attr(not(windows), allow(dead_code))]
fn system_cmd_exe(system_root: Option<&OsStr>) -> PathBuf {
    let root = system_root
        .filter(|root| !root.is_empty())
        .map_or_else(|| PathBuf::from("C:\\Windows"), PathBuf::from);
    root.join("System32").join("cmd.exe")
}

/// 로그인 창을 띄운 결과 (D-59) — 화면이 이 값으로 다음 안내를 정한다.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LoginLaunch {
    /// 새 창(Windows 콘솔 · macOS 터미널 앱)에서 `claude auth login` 이 돌고 있다
    Opened,
    /// 창을 띄우지 않았다 (Linux — 터미널 앱이 제각각이다). 사용자가 터미널에 붙여 넣을 명령 한 줄
    Copy { command: String },
}

/// sh 작은따옴표 글 — 안의 `'` 는 `'\''` (따옴표를 닫고, 이스케이프한 따옴표 하나, 다시 연다).
/// 작은따옴표 안에서는 `$` · 역따옴표 · `\` · `;` 모두 글자 그대로라 다른 명령으로 읽히지 않는다.
#[cfg_attr(not(unix), allow(dead_code))]
fn sh_single_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// sh 로 `claude auth login` 을 돌리는 명령 한 줄 — `'<claude 경로>' auth login`.
/// 경로에 제어 문자(줄바꿈 포함)가 있거나 UTF-8 이 아니면 거절한다 (명령 글에 그대로 못 담고, 다른 줄 · 다른 글자가 될 수 있다).
/// `PATH` 의 `claude` 와 같아도 짧게 줄이지 않고 찾은 절대 경로를 쓴다 — 사용자 터미널의 `PATH` 는 앱의 것과 다를 수 있어서,
/// 줄이면 앱이 확인한 것과 다른 `claude` 가 돌 수 있다.
#[cfg_attr(not(unix), allow(dead_code))]
fn login_shell_command(program: &Path) -> Result<String, AppError> {
    let text = program
        .to_str()
        .filter(|text| !text.is_empty() && !text.chars().any(char::is_control))
        .ok_or_else(|| {
            AppError::InvalidInput(
                "claude path has characters that cannot be passed to the login window".into(),
            )
        })?;
    Ok(format!("{} auth login", sh_single_quote(text)))
}

/// macOS 터미널 앱이 여는 `.command` 파일 내용 — `exec` 로 `claude` 가 셸을 대신해서 끝나면 창의 프로세스도 끝난다.
/// 경로는 `login_shell_command` 가 작은따옴표로 감싼다 (AppleScript `do script` 글에 경로를 끼우지 않는 이유).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn login_script(program: &Path) -> Result<String, AppError> {
    Ok(format!(
        "#!/bin/sh\nexec {}\n",
        login_shell_command(program)?
    ))
}

/// 터미널 앱에 열어 줄 `.command` 파일 이름 (앱 전용 작업 폴더 안, 매번 같은 이름으로 덮어쓴다)
#[cfg(unix)]
const LOGIN_SCRIPT_NAME: &str = "nyanitor-login.command";

/// 유닉스에서 절대 경로만 받는다 (이름만 · 상대 경로는 `exec` 가 `PATH` · 현재 폴더에서 찾는다). `locate` 는 언제나 절대 경로를 준다.
#[cfg(unix)]
fn require_absolute(program: &Path) -> Result<(), AppError> {
    if program.is_absolute() {
        Ok(())
    } else {
        Err(AppError::InvalidInput(
            "claude path is not an absolute path".into(),
        ))
    }
}

/// `.command` 파일을 `dir` 에 쓴다 (실행 권한 0700 — 만든 사용자만). 쓴 파일 경로를 돌려준다.
/// - 폴더를 다른 사용자도 쓸 수 있으면(`/tmp` 처럼) 거절한다 — 남이 파일을 바꿔치기해 이 사용자 이름으로 돌릴 수 있다.
/// - 임시 이름으로 새로 만들어(`create_new` — 이미 있는 파일 · 링크를 따라가지 않는다) 쓴 뒤 이름을 바꿔 덮는다.
///   그래서 두 번 눌러도 터미널이 읽는 순간에 파일이 없거나 반쯤 쓰인 때가 없다. 링크가 있던 자리는 링크만 바뀐다.
/// - 경로가 거절되면(`login_script`) 디스크에는 아무것도 쓰지 않는다.
#[cfg(unix)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn write_login_script(dir: &Path, program: &Path) -> Result<PathBuf, AppError> {
    use std::fs;
    use std::io::{ErrorKind, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    static WRITING: Mutex<()> = Mutex::new(());

    let write_failed =
        |e: std::io::Error| AppError::Internal(format!("could not write the login script: {e}"));
    require_absolute(program)?;
    let text = login_script(program)?;
    let meta = fs::metadata(dir).map_err(write_failed)?;
    if !meta.is_dir() || meta.permissions().mode() & 0o022 != 0 {
        return Err(AppError::Internal(
            "the login script folder is writable by other users".into(),
        ));
    }
    let _turn = WRITING.lock().unwrap_or_else(PoisonError::into_inner);
    let target = dir.join(LOGIN_SCRIPT_NAME);
    let staging = dir.join(format!("{LOGIN_SCRIPT_NAME}.tmp"));
    match fs::remove_file(&staging) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(write_failed(e)),
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o700)
        .open(&staging)
        .map_err(write_failed)?;
    let written = file
        .set_permissions(fs::Permissions::from_mode(0o700)) // umask 가 깎았어도 0700
        .and_then(|()| file.write_all(text.as_bytes()))
        .and_then(|()| file.flush());
    drop(file);
    if let Err(e) = written.and_then(|()| fs::rename(&staging, &target)) {
        let _ = fs::remove_file(&staging);
        return Err(write_failed(e));
    }
    Ok(target)
}

/// `open` 이 끝나기를 기다리는 최대 시간 (`open -a` 는 터미널 앱을 띄우고 바로 돌아온다)
#[cfg(target_os = "macos")]
const OPEN_WAIT: Duration = Duration::from_secs(10);

/// macOS: `.command` 파일을 앱 전용 작업 폴더에 쓰고 `/usr/bin/open -a Terminal <파일>` 로 연다.
#[cfg(target_os = "macos")]
fn open_in_terminal(program: &Path) -> Result<(), AppError> {
    use std::process::{Command, Stdio};
    require_absolute(program)?;
    let work_dir = workdir::for_spawn(None)
        .map_err(|e| AppError::Internal(format!("could not prepare the CLI work folder: {e}")))?;
    let script = write_login_script(&work_dir, program)?;
    // `open` 은 PATH 에서 찾지 않고 시스템의 것을 쓴다. 환경은 Windows 쪽과 같이 정리해서 넘긴다
    // (터미널 앱 안의 `claude` 는 `open` 의 환경이 아니라 터미널 앱의 로그인 셸 환경으로 돈다).
    let mut command = Command::new("/usr/bin/open");
    command
        .arg("-a")
        .arg("Terminal")
        .arg(&script)
        .env_clear()
        .envs(exec::clean_env(std::env::vars_os(), false))
        .current_dir(&work_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let mut child = command
        .spawn()
        .map_err(|e| AppError::Internal(format!("could not open the login window: {e}")))?;
    let (done, finished) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(child.wait());
    });
    match finished.recv_timeout(OPEN_WAIT) {
        Ok(Ok(status)) if !status.success() => Err(AppError::Internal(format!(
            "the terminal app could not be opened (open exited with {:?})",
            status.code()
        ))),
        Ok(Err(e)) => Err(AppError::Internal(format!(
            "could not open the login window: {e}"
        ))),
        // 끝났거나, 시간 안에 안 끝났다 (스레드가 거두어 간다) — 띄워진 것으로 본다
        _ => Ok(()),
    }
}

/// 로그인 안 됨 → `claude auth login` 을 돌린다. 로그인 흐름은 Anthropic 것이고 앱은 만들지 않는다 (D-19, D-59).
/// Windows: 새 콘솔 창 · macOS: 터미널 앱 (`LoginLaunch::Opened`), Linux: 띄우지 않고 붙여 넣을 명령을 돌려준다 (`LoginLaunch::Copy`).
/// 끝난 뒤 화면이 `status` 를 다시 불러 확인한다.
pub fn open_login_window(program: &Path) -> Result<LoginLaunch, AppError> {
    // 로그인하면 상태가 바뀐다 — 기억한 "로그인됨/안 됨" 을 버린다 (창을 못 띄워도 버린다: 사용자는 다른 길로 로그인할 수 있다)
    forget_status();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let line = login_command_line(program)?;
        // `cmd.exe` 자체는 창 없이 돌고, `start` 가 claude 를 새 콘솔 창으로 띄운다.
        // PATH 에서 찾지 않고 System32 의 것을 쓴다 (환경을 비운 자식 · 쓰기 가능한 폴더의 가짜 `cmd.exe` 를 막는다).
        // 앱 전용 빈 폴더에서 (공용 임시 폴더가 아니다 — `claude::workdir`)
        let work_dir = workdir::for_spawn(None).map_err(|e| {
            AppError::Internal(format!("could not prepare the CLI work folder: {e}"))
        })?;
        let mut command = Command::new(system_cmd_exe(std::env::var_os("SystemRoot").as_deref()));
        command
            .raw_arg(line)
            .env_clear()
            .envs(exec::clean_env(std::env::vars_os(), false))
            .current_dir(work_dir)
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        // `claude.cmd` 가 새 창에서 `node` 를 찾을 때도 현재 폴더를 보지 않게 (D-45).
        exec::guard_script_search(&mut command, program);
        let mut child = command
            .spawn()
            .map_err(|e| AppError::Internal(format!("could not open the login window: {e}")))?;
        // `start` 는 바로 돌아온다. 핸들만 정리한다.
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(LoginLaunch::Opened)
    }
    #[cfg(target_os = "macos")]
    {
        open_in_terminal(program)?;
        Ok(LoginLaunch::Opened)
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        require_absolute(program)?;
        Ok(LoginLaunch::Copy {
            command: login_shell_command(program)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_util::TempDir;
    use super::*;
    use std::fs;

    fn temp(name: &str) -> TempDir {
        TempDir::new(name)
    }

    fn exe_name() -> &'static str {
        if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        }
    }

    #[test]
    fn locate_prefers_the_user_path() {
        let dir = temp("user");
        let mine = dir.join("my-claude");
        fs::write(&mine, b"x").unwrap();
        let found = locate(Some(&mine), Some(OsStr::new("")), None);
        assert_eq!(found, Some(mine));
    }

    #[test]
    fn locate_ignores_a_user_path_that_is_missing_or_relative() {
        assert_eq!(
            locate(Some(Path::new("nope")), Some(OsStr::new("")), None),
            None
        );
        let dir = temp("user-missing");
        assert_eq!(
            locate(Some(&dir.join("missing")), Some(OsStr::new("")), None),
            None
        );
    }

    #[test]
    fn locate_walks_path_in_order_and_skips_relative_entries() {
        let first = temp("path-a");
        let second = temp("path-b");
        fs::write(second.join(exe_name()), b"x").unwrap();
        let path_var = std::env::join_paths([
            PathBuf::from("."),
            first.to_path_buf(),
            second.to_path_buf(),
        ])
        .unwrap();
        assert_eq!(
            locate(None, Some(&path_var), None),
            Some(second.join(exe_name()))
        );
        // 앞 칸에도 있으면 앞 칸이 이긴다.
        fs::write(first.join(exe_name()), b"x").unwrap();
        assert_eq!(
            locate(None, Some(&path_var), None),
            Some(first.join(exe_name()))
        );
    }

    #[test]
    fn locate_falls_back_to_home_local_bin() {
        let home = temp("home");
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join(exe_name()), b"x").unwrap();
        assert_eq!(
            locate(None, Some(OsStr::new("")), Some(home.path())),
            Some(bin.join(exe_name()))
        );
    }

    #[test]
    fn locate_returns_none_when_nothing_is_there() {
        let home = temp("empty-home");
        let empty = temp("empty-path");
        let path_var = std::env::join_paths([empty.path()]).unwrap();
        assert_eq!(locate(None, Some(&path_var), Some(home.path())), None);
        assert_eq!(locate(None, None, None), None);
    }

    #[cfg(windows)]
    #[test]
    fn locate_finds_an_npm_style_cmd_shim() {
        let dir = temp("npm");
        fs::write(dir.join("claude.cmd"), b"x").unwrap();
        // 확장자 없는 sh 스크립트는 Windows 에서 실행할 수 없으니 고르지 않는다.
        fs::write(dir.join("claude"), b"x").unwrap();
        let path_var = std::env::join_paths([dir.path()]).unwrap();
        assert_eq!(
            locate(None, Some(&path_var), None),
            Some(dir.join("claude.cmd"))
        );
    }

    #[test]
    fn parses_the_version_line() {
        assert_eq!(
            parse_version("2.1.296 (Claude Code)\n"),
            Some("2.1.296".into())
        );
        assert_eq!(parse_version("2.2.0\r\n"), Some("2.2.0".into()));
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("error: nope"), None);
    }

    #[test]
    fn parses_logged_in_status_and_drops_the_rest() {
        let json = r#"{"loggedIn":true,"authMethod":"claude.ai","apiProvider":"firstParty","email":"someone@example.com","orgName":"Example Org","subscriptionType":"pro"}"#;
        let info = parse_auth_status(json).unwrap();
        assert_eq!(
            info,
            AuthInfo {
                logged_in: true,
                auth_method: Some("claude.ai".into()),
                subscription_type: Some("pro".into()),
                api_key_source: None,
            }
        );
        let debug = format!("{info:?}");
        assert!(!debug.contains("example.com") && !debug.contains("Example Org"));
    }

    #[test]
    fn reads_the_name_of_the_key_source_and_nothing_that_looks_like_a_value() {
        let source = |raw: &str| {
            parse_auth_status(&format!(r#"{{"loggedIn":true,"apiKeySource":{raw}}}"#))
                .unwrap()
                .api_key_source
        };
        for name in ["ANTHROPIC_API_KEY", "apiKeyHelper", "none", "A_1"] {
            assert_eq!(source(&format!("\"{name}\"")).as_deref(), Some(name));
        }
        assert_eq!(source("null"), None);
        assert_eq!(
            parse_auth_status(r#"{"loggedIn":true}"#)
                .unwrap()
                .api_key_source,
            None
        );
        let long = format!("\"{}\"", "a".repeat(65));
        for odd in [
            r#""sk-ant-api03-SECRET""#,
            r#""sk-SECRET""#,
            r#""SECRET key""#,
            r#""/login managed key""#,
            r#""비밀""#,
            r#""""#,
            long.as_str(),
            "5",
            r#"["SECRET"]"#,
            r#"{"key":"SECRET"}"#,
        ] {
            assert_eq!(source(odd).as_deref(), Some("other"), "{odd}");
        }
        let longest = source(&format!("\"{}\"", "a".repeat(64))).unwrap();
        assert_eq!(longest.len(), 64);
    }

    #[test]
    fn parses_logged_out_status() {
        let info = parse_auth_status(r#"{"loggedIn":false,"authMethod":"none"}"#).unwrap();
        assert!(!info.logged_in);
        assert_eq!(info.auth_method.as_deref(), Some("none"));
        assert_eq!(info.subscription_type, None);
    }

    #[test]
    fn auth_status_garbage_is_an_error_without_echoing_the_text() {
        for bad in [
            "",
            "no json here",
            r#"{"loggedIn":"yes"}"#,
            r#"{"email":"a@b.c"}"#,
        ] {
            let err = parse_auth_status(bad).unwrap_err();
            assert_eq!(err.kind(), "internal");
            assert!(!err.to_string().contains("a@b.c"));
        }
    }

    #[test]
    fn auth_status_tolerates_text_before_the_json() {
        let info = parse_auth_status("warning: something\n{\"loggedIn\":true}\n").unwrap();
        assert!(info.logged_in);
    }

    #[test]
    fn status_without_claude_is_not_found() {
        let status = status(None, true);
        assert!(!status.found);
        assert_eq!(status.path, None);
        assert!(status.api_key_present);
        assert_eq!(status.known_version, KNOWN_CLI_VERSION);
    }

    #[test]
    fn login_command_line_quotes_the_program() {
        let line = login_command_line(Path::new("C:\\Program Files\\claude\\claude.exe")).unwrap();
        assert_eq!(
            line.to_string_lossy(),
            "/C start \"Nyanitor login\" \"C:\\Program Files\\claude\\claude.exe\" auth login"
        );
    }

    #[test]
    fn login_command_line_rejects_characters_cmd_would_reread() {
        for bad in [
            "C:\\a\"b\\claude.exe",
            "C:\\%PATH%\\claude.exe",
            "C:\\a\nb\\claude.exe",
        ] {
            let err = login_command_line(Path::new(bad)).unwrap_err();
            assert_eq!(err.kind(), "invalid_input");
        }
    }
}

/// P3-03 — 찾기 경계 시험 (PATH 의 같은 이름 여러 개 · 디렉터리인 claude · 확장자 순서 · 출력 읽기 · 계정 정보가 안 남는지).
#[cfg(test)]
mod edge_tests {
    use super::super::test_util::TempDir;
    use super::*;
    use std::fs;

    fn path_of(dirs: &[&Path]) -> OsString {
        std::env::join_paths(dirs.iter().copied()).unwrap()
    }

    // ───────── 찾기 ─────────

    #[cfg(windows)]
    #[test]
    fn a_folder_named_claude_exe_is_not_an_executable_and_the_search_goes_on() {
        let fake_dir = TempDir::new("dir-named-exe");
        fs::create_dir(fake_dir.join("claude.exe")).unwrap();
        let real_dir = TempDir::new("real-after-dir");
        fs::write(real_dir.join("claude.exe"), b"x").unwrap();
        let path_var = path_of(&[fake_dir.path(), real_dir.path()]);
        assert_eq!(
            locate(None, Some(&path_var), None),
            Some(real_dir.join("claude.exe"))
        );
        // 폴더뿐이면 못 찾음
        let only_dir = path_of(&[fake_dir.path()]);
        assert_eq!(locate(None, Some(&only_dir), None), None);
    }

    #[cfg(windows)]
    #[test]
    fn in_one_folder_exe_wins_over_cmd_and_cmd_over_bat() {
        let dir = TempDir::new("ext-order");
        for name in ["claude.bat", "claude.cmd", "claude.exe"] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let path_var = path_of(&[dir.path()]);
        assert_eq!(
            locate(None, Some(&path_var), None),
            Some(dir.join("claude.exe"))
        );
        fs::remove_file(dir.join("claude.exe")).unwrap();
        assert_eq!(
            locate(None, Some(&path_var), None),
            Some(dir.join("claude.cmd"))
        );
        fs::remove_file(dir.join("claude.cmd")).unwrap();
        assert_eq!(
            locate(None, Some(&path_var), None),
            Some(dir.join("claude.bat"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn an_earlier_path_folder_wins_even_when_it_only_has_the_less_preferred_extension() {
        // PATH 순서가 확장자 순서보다 앞선다 (where.exe · 셸과 같은 규칙)
        let first = TempDir::new("order-first");
        let second = TempDir::new("order-second");
        fs::write(first.join("claude.cmd"), b"x").unwrap();
        fs::write(second.join("claude.exe"), b"x").unwrap();
        let path_var = path_of(&[first.path(), second.path()]);
        assert_eq!(
            locate(None, Some(&path_var), None),
            Some(first.join("claude.cmd"))
        );
    }

    #[cfg(windows)]
    #[test]
    fn extensionless_and_lookalike_names_are_not_picked_on_windows() {
        let dir = TempDir::new("lookalike");
        for name in [
            "claude",
            "claude.exe.txt",
            "claude.ps1",
            "claude-code.exe",
            "Claude.EXE.bak",
        ] {
            fs::write(dir.join(name), b"x").unwrap();
        }
        let path_var = path_of(&[dir.path()]);
        assert_eq!(locate(None, Some(&path_var), None), None);
    }

    #[test]
    fn empty_missing_and_non_folder_path_entries_are_skipped_without_trouble() {
        let real = TempDir::new("real");
        let exe = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        fs::write(real.join(exe), b"x").unwrap();
        let not_a_folder = real.join(exe); // 파일을 PATH 칸으로
        let missing = real.join("no-such-folder");
        let path_var = std::env::join_paths([
            PathBuf::from(""),
            PathBuf::from("."),
            PathBuf::from(".."),
            PathBuf::from("relative\\bin"),
            not_a_folder,
            missing,
            real.to_path_buf(),
        ])
        .unwrap();
        assert_eq!(locate(None, Some(&path_var), None), Some(real.join(exe)));
        assert_eq!(locate(None, Some(OsStr::new("")), None), None);
    }

    #[test]
    fn a_user_path_that_is_a_folder_or_names_something_else_is_still_used_if_it_is_a_file() {
        let dir = TempDir::new("user-kinds");
        let folder = dir.join("claude.exe");
        fs::create_dir(&folder).unwrap();
        assert_eq!(locate(Some(&folder), Some(OsStr::new("")), None), None);
        // 이름은 아무래도 상관없다 — 설정에서 직접 고른 파일이므로
        let odd = dir.join("my tool.bin");
        fs::write(&odd, b"x").unwrap();
        assert_eq!(locate(Some(&odd), Some(OsStr::new("")), None), Some(odd));
    }

    #[test]
    fn a_user_path_wins_over_path_and_a_broken_one_falls_back_to_path() {
        let user = TempDir::new("user-wins");
        let on_path = TempDir::new("on-path");
        let exe = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        fs::write(on_path.join(exe), b"x").unwrap();
        let mine = user.join("mine");
        fs::write(&mine, b"x").unwrap();
        let path_var = path_of(&[on_path.path()]);
        assert_eq!(locate(Some(&mine), Some(&path_var), None), Some(mine));
        assert_eq!(
            locate(Some(&user.join("gone")), Some(&path_var), None),
            Some(on_path.join(exe))
        );
    }

    #[test]
    fn home_local_bin_is_only_a_fallback_and_a_folder_there_does_not_count() {
        let home = TempDir::new("home-fallback");
        let bin = home.join(".local").join("bin");
        fs::create_dir_all(&bin).unwrap();
        let exe = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        fs::create_dir(bin.join(exe)).unwrap();
        assert_eq!(locate(None, Some(OsStr::new("")), Some(home.path())), None);
        // PATH 에 있으면 PATH 가 이긴다
        let on_path = TempDir::new("home-vs-path");
        fs::write(on_path.join(exe), b"x").unwrap();
        fs::remove_dir(bin.join(exe)).unwrap();
        fs::write(bin.join(exe), b"x").unwrap();
        let path_var = path_of(&[on_path.path()]);
        assert_eq!(
            locate(None, Some(&path_var), Some(home.path())),
            Some(on_path.join(exe))
        );
    }

    #[test]
    fn paths_with_korean_and_spaces_are_found_and_returned_unchanged() {
        let base = TempDir::new("korean");
        let dir = base.join("내 도구 (x86)");
        fs::create_dir(&dir).unwrap();
        let exe = if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        };
        fs::write(dir.join(exe), b"x").unwrap();
        let path_var = path_of(&[dir.as_path()]);
        assert_eq!(locate(None, Some(&path_var), None), Some(dir.join(exe)));
    }

    // ───────── 버전 줄 ─────────

    #[test]
    fn version_lines_in_odd_shapes() {
        assert_eq!(
            parse_version("  2.1.296  (Claude Code)  "),
            Some("2.1.296".into())
        );
        assert_eq!(parse_version("2.1.296\r\n"), Some("2.1.296".into()));
        assert_eq!(
            parse_version("2.1.296\nsecond line\n"),
            Some("2.1.296".into())
        );
        assert_eq!(
            parse_version("3.0.0-beta.1+build.5 (Claude Code)"),
            Some("3.0.0-beta.1+build.5".into())
        );
        for bad in [
            "",
            "\n2.1.296",
            "   \n",
            "v2.1.296",
            "claude 2.1.296",
            "error: unknown option",
            "2.1.296;rm",
            "2.1.296\u{0}",
            "٢.١",
            "2.1.296$(calc)",
        ] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_huge_version_token_is_taken_whole_without_trouble() {
        let token = format!("1.{}", "9".repeat(10_000));
        assert_eq!(parse_version(&token), Some(token.clone()));
    }

    // ───────── 로그인 상태 읽기 ─────────

    #[test]
    fn auth_json_after_several_lines_of_other_text_and_with_crlf_is_read() {
        let text =
            "Checking...\r\nsome warning\r\n{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}\r\n";
        assert_eq!(
            parse_auth_status(text).unwrap().auth_method.as_deref(),
            Some("claude.ai")
        );
        // 앞에 BOM · 공백 · 색 코드
        assert!(
            !parse_auth_status("\u{feff}{\"loggedIn\":false}")
                .unwrap()
                .logged_in
        );
        assert!(
            parse_auth_status("\u{1b}[32m ok \u{1b}[0m {\"loggedIn\":true}")
                .unwrap()
                .logged_in
        );
        // 뒤에 다른 글이 붙어도 첫 JSON 만 읽는다
        assert!(
            parse_auth_status("{\"loggedIn\":true}\ntrailing log line {not json}")
                .unwrap()
                .logged_in
        );
    }

    #[test]
    fn a_brace_inside_the_text_before_the_json_does_not_hide_the_json() {
        let text =
            "note: using {default} settings\n{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}\n";
        assert!(parse_auth_status(text).unwrap().logged_in);
    }

    #[test]
    fn auth_fields_of_the_wrong_type_or_missing_are_refused_but_nulls_are_fine() {
        for bad in [
            r#"{"loggedIn":null}"#,
            r#"{"loggedIn":1}"#,
            r#"{"loggedIn":"true"}"#,
            r#"{"authMethod":"claude.ai"}"#,
            r#"{"loggedIn":true,"authMethod":5}"#,
            r#"{"loggedIn":true,"subscriptionType":["pro"]}"#,
            "{",
            "{}",
        ] {
            assert!(parse_auth_status(bad).is_err(), "{bad}");
        }
        let ok =
            parse_auth_status(r#"{"loggedIn":true,"authMethod":null,"subscriptionType":null}"#)
                .unwrap();
        assert_eq!((ok.auth_method, ok.subscription_type), (None, None));
    }

    #[test]
    fn auth_names_shown_on_screen_are_cut_to_64_characters() {
        let long = "가".repeat(500);
        let json =
            format!(r#"{{"loggedIn":true,"authMethod":"{long}","subscriptionType":"{long}"}}"#);
        let info = parse_auth_status(&json).unwrap();
        assert_eq!(info.auth_method.unwrap().chars().count(), 64);
        assert_eq!(info.subscription_type.unwrap().chars().count(), 64);
    }

    #[test]
    fn account_details_never_appear_in_errors_even_when_the_json_is_unusable() {
        let secrets = ["someone@example.com", "Example Org", "sk-ant-secret"];
        for text in [
            r#"{"email":"someone@example.com","orgName":"Example Org"}"#,
            r#"{"loggedIn":"sk-ant-secret","email":"someone@example.com"}"#,
            r#"user someone@example.com in Example Org is logged out"#,
            r#"{"loggedIn":true,"email":"someone@example.com""#,
        ] {
            if let Err(err) = parse_auth_status(text) {
                let shown = format!("{err} / {err:?}");
                for secret in secrets {
                    assert!(!shown.contains(secret), "{text}: {shown}");
                }
            }
        }
        // 읽은 결과에도 없다 (Debug · Clone · 비교용 구조체 어디에도 계정 칸이 없다)
        let info = parse_auth_status(
            r#"{"loggedIn":true,"email":"someone@example.com","orgName":"Example Org","orgId":"o-1","accountUuid":"u-1","token":"sk-ant-secret"}"#,
        )
        .unwrap();
        let shown = format!("{info:?}");
        for secret in secrets.iter().chain(["o-1", "u-1"].iter()) {
            assert!(!shown.contains(secret), "{shown}");
        }
    }

    #[test]
    fn the_status_json_has_exactly_the_documented_keys() {
        let status = status(None, false);
        let value = serde_json::to_value(&status).unwrap();
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "apiKeyPresent",
                "apiKeySkipped",
                "apiKeyUse",
                "authMethod",
                "found",
                "knownVersion",
                "loggedIn",
                "otherBilling",
                "path",
                "problem",
                "subscriptionType",
                "version",
                "versionMatches"
            ]
        );
    }

    #[test]
    fn login_window_command_lines_refuse_control_characters_and_percent_and_quotes_but_keep_unicode()
     {
        for bad in [
            "C:\\a\rb\\c.exe",
            "C:\\a\u{7}b\\c.exe",
            "C:\\100%\\c.exe",
            "C:\\\"x\\c.exe",
        ] {
            assert!(login_command_line(Path::new(bad)).is_err(), "{bad:?}");
        }
        let line = login_command_line(Path::new("C:\\내 도구\\claude.exe")).unwrap();
        assert!(line.to_string_lossy().contains("내 도구"));
        // `&` · `^` · `(` 는 따옴표 안이라 cmd 가 명령으로 읽지 않는다 — 그대로 둔다 (현재 동작 기록)
        assert!(login_command_line(Path::new("C:\\a&b\\c.exe")).is_ok());
    }
}

/// P3-05 — 로그인 창 cmd.exe 절대 경로 · 앞 글의 중괄호 · 다른 과금 알림.
#[cfg(test)]
mod fix_tests {
    use super::*;

    // Windows 에서만 쓰는 경로다 (`open_login_window` 의 Windows 쪽). macOS · Linux 에서는 `\` 가 구분자가 아니라 같은 글이 안 나온다.
    #[cfg(windows)]
    #[test]
    fn the_login_window_uses_the_system32_cmd_exe_by_absolute_path() {
        assert_eq!(
            system_cmd_exe(Some(OsStr::new("C:\\Windows"))),
            Path::new("C:\\Windows").join("System32").join("cmd.exe")
        );
        assert_eq!(
            system_cmd_exe(Some(OsStr::new("D:\\WinNT"))),
            Path::new("D:\\WinNT").join("System32").join("cmd.exe")
        );
        // 없거나 빈 값이면 기본 위치 — 이름만(`cmd.exe`) 돌려주지는 않는다
        for missing in [None, Some(OsStr::new(""))] {
            let path = system_cmd_exe(missing);
            assert!(path.is_absolute() || path.starts_with("C:"), "{path:?}");
            assert!(path.ends_with(Path::new("System32").join("cmd.exe")));
        }
    }

    #[test]
    fn the_real_system_cmd_exe_exists_on_windows() {
        if cfg!(windows) {
            let path = system_cmd_exe(std::env::var_os("SystemRoot").as_deref());
            assert!(path.is_file(), "{path:?}");
        }
    }

    #[test]
    fn braces_in_the_text_before_the_json_do_not_hide_it_and_the_account_stays_out() {
        for text in [
            "note: using {default} settings\n{\"loggedIn\":true,\"authMethod\":\"claude.ai\"}\n",
            "{ {{ } {\"loggedIn\":true}",
            "{\"a\":\n{\"loggedIn\":true}",
            "warn {x\n{\"loggedIn\":true,\"email\":\"someone@example.com\"}",
        ] {
            let info = parse_auth_status(text).unwrap_or_else(|e| panic!("{text:?}: {e}"));
            assert!(info.logged_in, "{text:?}");
            assert!(!format!("{info:?}").contains("someone@example.com"));
        }
        // 읽을 수 있는 JSON 이 하나도 없으면 그대로 오류 — 받은 글은 오류에 안 들어간다
        for bad in ["{ {{ } }", "{\"loggedIn\":\"yes\"} {\"email\":\"a@b.c\"}"] {
            let err = parse_auth_status(bad).unwrap_err();
            assert!(!err.to_string().contains("a@b.c"));
        }
        assert!(
            parse_auth_status("no braces here")
                .unwrap_err()
                .to_string()
                .contains("no JSON")
        );
    }

    #[test]
    fn a_thousand_open_braces_are_given_up_on_quickly() {
        let text = "{".repeat(5000);
        let started = std::time::Instant::now();
        assert!(parse_auth_status(&text).is_err());
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn status_carries_the_other_billing_names_and_nothing_else_about_them() {
        let names = vec!["ANTHROPIC_AUTH_TOKEN".to_string()];
        let status = status_with(None, false, names.clone());
        assert_eq!(status.other_billing, names);
        let value = serde_json::to_value(&status).unwrap();
        assert_eq!(value["otherBilling"], serde_json::json!(names));
        // `status` 만 부르면 비어 있다
        assert!(status_for_nothing().other_billing.is_empty());
    }

    fn status_for_nothing() -> ClaudeStatus {
        status(None, false)
    }
}

/// P10-08 — 찾기 결과 기억 (`StatusCache`)
#[cfg(test)]
mod cache_tests {
    use super::super::test_util::TempDir;
    use super::*;
    use std::fs;

    fn temp(name: &str) -> TempDir {
        TempDir::new(name)
    }

    fn exe_name() -> &'static str {
        if cfg!(windows) {
            "claude.exe"
        } else {
            "claude"
        }
    }

    use std::sync::atomic::AtomicUsize;

    /// 잘 갖춰진 결과 (찾음 · 버전 · 로그인됨)
    fn good(path: &Path) -> ClaudeStatus {
        ClaudeStatus {
            found: true,
            path: Some(path.display().to_string()),
            version: Some("2.1.296".into()),
            known_version: KNOWN_CLI_VERSION,
            version_matches: Some(true),
            logged_in: Some(true),
            auth_method: Some("claude.ai".into()),
            subscription_type: Some("pro".into()),
            api_key_present: false,
            api_key_skipped: false,
            api_key_use: ApiKeyUse::None,
            other_billing: Vec::new(),
            problem: None,
        }
    }

    /// 실행 파일 자리에 둘 파일과, 그것을 가리키는 명령
    fn exe_in(dir: &Path) -> (PathBuf, ClaudeCommand) {
        let path = dir.join(exe_name());
        fs::write(&path, b"v1").unwrap();
        let cmd = ClaudeCommand::new(&path);
        (path, cmd)
    }

    /// 부를 때마다 세고 `status` 를 돌려주는 확인 (프로세스를 띄우는 대신)
    fn counted<'a>(
        count: &'a AtomicUsize,
        status: &'a ClaudeStatus,
    ) -> impl FnOnce() -> ClaudeStatus + 'a {
        move || {
            count.fetch_add(1, Ordering::SeqCst);
            status.clone()
        }
    }

    #[test]
    fn passing_the_api_key_or_not_is_asked_separately() {
        // 키만 있고 로그인이 없으면 넘길 때는 "로그인됨", 뺄 때는 "안 됨" 이다 — 한쪽의 답을 다른 쪽에 쓰면 안 된다 (D-60)
        let dir = temp("cache-api-key");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(STATUS_TTL);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        let keeping = cmd.clone().keep_api_key(true);
        cache.status(Some(&keeping), counted(&count, &status));
        cache.status(Some(&keeping), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_good_status_is_asked_for_once_when_asked_twice() {
        let dir = temp("cache-twice");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(STATUS_TTL);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        let first = cache.status(Some(&cmd), counted(&count, &status));
        let second = cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        assert_eq!(first, second);
    }

    #[test]
    fn forgetting_makes_the_next_ask_probe_again() {
        let dir = temp("cache-forget");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(STATUS_TTL);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        cache.status(Some(&cmd), counted(&count, &status));
        cache.forget();
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 2);
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_memory_expires_after_its_time() {
        let dir = temp("cache-ttl");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(Duration::from_millis(60));
        let count = AtomicUsize::new(0);
        let status = good(&path);
        cache.status(Some(&cmd), counted(&count, &status));
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        std::thread::sleep(Duration::from_millis(120));
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn the_default_memory_time_matches_the_usage_memory() {
        assert_eq!(STATUS_TTL, crate::usage::CacheConfig::default().ok_ttl);
    }

    #[test]
    fn a_changed_executable_is_asked_again() {
        let dir = temp("cache-changed");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(STATUS_TTL);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        cache.status(Some(&cmd), counted(&count, &status));
        // 업데이트되어 크기가 달라졌다
        fs::write(&path, b"version two is longer").unwrap();
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 2);
        // 크기는 같고 수정 시각만 달라졌다
        fs::write(&path, b"version 3 is longer!!").unwrap();
        let file = fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();
        drop(file);
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 3);
        // 그 뒤로는 다시 기억한다
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn another_executable_path_is_asked_again() {
        let dir = temp("cache-path");
        let (path, cmd) = exe_in(&dir);
        let other_dir = dir.join("other");
        fs::create_dir_all(&other_dir).unwrap();
        let (_, other) = exe_in(&other_dir);
        let cache = StatusCache::new(STATUS_TTL);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        cache.status(Some(&cmd), counted(&count, &status));
        cache.status(Some(&other), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_vanished_executable_is_asked_again_and_not_remembered() {
        let dir = temp("cache-gone");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(STATUS_TTL);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        cache.status(Some(&cmd), counted(&count, &status));
        fs::remove_file(&path).unwrap();
        cache.status(Some(&cmd), counted(&count, &status));
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 3);
        // 못 찾은 것(`None`)도 기억하지 않는다
        cache.status(None, counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 4);
    }

    #[test]
    fn only_a_complete_good_status_is_remembered() {
        let dir = temp("cache-bad");
        let (path, cmd) = exe_in(&dir);
        let cases: Vec<(&str, ClaudeStatus)> = vec![
            (
                "logged out",
                ClaudeStatus {
                    logged_in: Some(false),
                    ..good(&path)
                },
            ),
            (
                "login unknown",
                ClaudeStatus {
                    logged_in: None,
                    problem: Some("auth_failed".into()),
                    ..good(&path)
                },
            ),
            (
                "no version",
                ClaudeStatus {
                    version: None,
                    problem: Some("version_failed".into()),
                    ..good(&path)
                },
            ),
            (
                "not found",
                ClaudeStatus {
                    found: false,
                    ..good(&path)
                },
            ),
        ];
        for (name, status) in cases {
            let cache = StatusCache::new(STATUS_TTL);
            let count = AtomicUsize::new(0);
            cache.status(Some(&cmd), counted(&count, &status));
            cache.status(Some(&cmd), counted(&count, &status));
            assert_eq!(count.load(Ordering::SeqCst), 2, "{name}");
        }
    }

    #[test]
    fn logging_in_after_a_logged_out_answer_is_seen_on_the_next_ask() {
        let dir = temp("cache-login");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(STATUS_TTL);
        let out = ClaudeStatus {
            logged_in: Some(false),
            ..good(&path)
        };
        assert_eq!(
            cache.status(Some(&cmd), || out.clone()).logged_in,
            Some(false)
        );
        // 사용자가 터미널에서 로그인했다 — 명령에 "다시 확인" 인자가 없어도 낡은 답이 남지 않는다
        assert_eq!(
            cache.status(Some(&cmd), || good(&path)).logged_in,
            Some(true)
        );
    }

    #[test]
    fn a_forget_during_a_probe_keeps_that_probes_answer_out_of_the_memory() {
        let dir = temp("cache-race");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(STATUS_TTL);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        // 확인하는 사이에 로그인 창이 열렸다
        cache.status(Some(&cmd), || {
            cache.forget();
            status.clone()
        });
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(
            count.load(Ordering::SeqCst),
            1,
            "앞의 결과는 기억되지 않았다"
        );
        cache.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn calls_at_the_same_time_start_the_process_only_once() {
        let dir = temp("cache-parallel");
        let (path, cmd) = exe_in(&dir);
        let cache = StatusCache::new(STATUS_TTL);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        std::thread::scope(|scope| {
            for _ in 0..6 {
                scope.spawn(|| {
                    cache.status(Some(&cmd), || {
                        count.fetch_add(1, Ordering::SeqCst);
                        std::thread::sleep(Duration::from_millis(150));
                        status.clone()
                    });
                });
            }
        });
        assert_eq!(count.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_auth_error_and_a_login_window_forget_but_other_errors_do_not() {
        // 앱 전체 기억(`STATUS_CACHE`)을 건드리므로 이 시험만 쓴다 (다른 시험은 자기 `StatusCache` 를 만든다)
        let dir = temp("cache-auth");
        let (path, cmd) = exe_in(&dir);
        let count = AtomicUsize::new(0);
        let status = good(&path);
        STATUS_CACHE.status(Some(&cmd), counted(&count, &status));
        for other in [None, Some(429), Some(500), Some(404)] {
            forget_status_after_auth_error(other);
        }
        STATUS_CACHE.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 1);
        forget_status_after_auth_error(Some(401));
        STATUS_CACHE.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 2);
        forget_status_after_auth_error(Some(403));
        STATUS_CACHE.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 3);
        // 로그인 창을 띄우려는 것도 버린다. 창은 실제로 띄우지 않는다 — 제어 문자가 든 경로는 세 OS 모두 창을 띄우기 전에 거절된다 (macOS 는 파일도 쓰기 전).
        assert!(open_login_window(Path::new("/a\nb/claude")).is_err());
        STATUS_CACHE.status(Some(&cmd), counted(&count, &status));
        assert_eq!(count.load(Ordering::SeqCst), 4);
        // Linux 는 창을 띄우지 않고 명령 글만 돌려주므로 실제로 불러도 부작용이 없다 (같은 기억을 쓰므로 이 시험 안에서)
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            assert_eq!(
                open_login_window(Path::new("/opt/my tools/claude")).unwrap(),
                LoginLaunch::Copy {
                    command: "'/opt/my tools/claude' auth login".into()
                }
            );
            STATUS_CACHE.status(Some(&cmd), counted(&count, &status));
            assert_eq!(count.load(Ordering::SeqCst), 5);
        }
        STATUS_CACHE.forget();
    }
}

/// P11-05 — macOS · Linux 로그인 (D-59). 글 만들기 · 거절은 OS 와 상관없는 순수 함수라 Windows 에서도 돈다.
/// 파일 쓰기 · 실제 sh 로 읽어 보는 시험은 유닉스(macOS · Linux CI)에서만 돈다.
/// 주의: `open_login_window` 는 부르지 않는다 — 앱 전체 찾기 기억(`STATUS_CACHE`)을 버려 다른 시험을 흔든다 (`cache_tests` 한 곳만 부른다).
#[cfg(test)]
mod login_tests {
    use super::*;

    #[test]
    fn single_quotes_wrap_plain_text_spaces_and_korean() {
        assert_eq!(sh_single_quote("claude"), "'claude'");
        assert_eq!(
            sh_single_quote("/opt/my tools/claude"),
            "'/opt/my tools/claude'"
        );
        assert_eq!(
            sh_single_quote("/홈/내 도구/claude"),
            "'/홈/내 도구/claude'"
        );
        assert_eq!(sh_single_quote(""), "''");
    }

    #[test]
    fn a_single_quote_inside_is_closed_escaped_and_reopened() {
        assert_eq!(sh_single_quote("it's"), r"'it'\''s'");
        assert_eq!(sh_single_quote("'"), r"''\'''");
        assert_eq!(sh_single_quote("''"), r"''\'''\'''");
        assert_eq!(
            sh_single_quote("/a/'; rm -rf ~; echo '/claude"),
            r"'/a/'\''; rm -rf ~; echo '\''/claude'"
        );
    }

    #[test]
    fn shell_characters_stay_inside_the_quotes_unchanged() {
        for text in [
            "a$b", "a`b`", "a$(b)", "a\\b", "a\"b", "a;b", "a&b|c", "a*?[x]", "a#b", "a!b", "a%b",
        ] {
            assert_eq!(sh_single_quote(text), format!("'{text}'"), "{text}");
        }
    }

    #[test]
    fn the_login_command_is_the_quoted_path_then_auth_login() {
        assert_eq!(
            login_shell_command(Path::new("/usr/local/bin/claude")).unwrap(),
            "'/usr/local/bin/claude' auth login"
        );
        assert_eq!(
            login_shell_command(Path::new("/Users/내 이름/.local/bin/claude")).unwrap(),
            "'/Users/내 이름/.local/bin/claude' auth login"
        );
        assert_eq!(
            login_shell_command(Path::new("/Users/o'neil/claude")).unwrap(),
            r"'/Users/o'\''neil/claude' auth login"
        );
        // PATH 의 claude 와 같아도 줄이지 않는다 — 받은 경로를 그대로 감싼다
        assert_eq!(
            login_shell_command(Path::new("claude")).unwrap(),
            "'claude' auth login"
        );
    }

    #[test]
    fn paths_with_control_characters_or_nothing_are_refused() {
        for bad in [
            "/a\nb/claude",
            "/a\rb/claude",
            "/a\tb/claude",
            "/a\0b/claude",
            "/a\u{1b}[31mb/claude",
            "/a\u{7f}b/claude",
            "/a\u{85}b/claude",
            "/claude\n",
            "/claude\r\n",
            "",
        ] {
            let err = login_shell_command(Path::new(bad)).unwrap_err();
            assert_eq!(err.kind(), "invalid_input", "{bad:?}");
            assert!(login_script(Path::new(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_refusal_does_not_echo_the_path() {
        let err = login_shell_command(Path::new("/secret-user/\n/claude")).unwrap_err();
        assert!(!err.to_string().contains("secret-user"));
    }

    #[cfg(unix)]
    #[test]
    fn a_path_that_is_not_utf8_is_refused_not_changed() {
        use std::os::unix::ffi::OsStrExt;
        let odd = Path::new(OsStr::from_bytes(b"/opt/\xff\xfe/claude"));
        assert_eq!(
            login_shell_command(odd).unwrap_err().kind(),
            "invalid_input"
        );
    }

    #[test]
    fn the_script_is_a_shebang_and_one_exec_line() {
        let script = login_script(Path::new("/Applications/Claude Code/claude")).unwrap();
        assert_eq!(
            script,
            "#!/bin/sh\nexec '/Applications/Claude Code/claude' auth login\n"
        );
        let hostile = login_script(Path::new("/a/'; touch /tmp/pwned; echo '/claude")).unwrap();
        assert_eq!(hostile.lines().count(), 2);
        assert!(hostile.starts_with("#!/bin/sh\nexec '"));
        assert!(hostile.ends_with(" auth login\n"));
    }

    #[test]
    fn the_launch_result_has_the_documented_json_shape() {
        assert_eq!(
            serde_json::to_value(LoginLaunch::Opened).unwrap(),
            serde_json::json!({ "kind": "opened" })
        );
        assert_eq!(
            serde_json::to_value(LoginLaunch::Copy {
                command: "'/x/claude' auth login".into()
            })
            .unwrap(),
            serde_json::json!({ "kind": "copy", "command": "'/x/claude' auth login" })
        );
    }

    /// 진짜 sh 가 그 글을 한 낱말로 읽는가 (따옴표 · 역슬래시 · 달러 · 명령 끼워 넣기)
    #[cfg(unix)]
    #[test]
    fn a_real_sh_reads_the_quoted_text_back_as_one_unchanged_word() {
        use std::process::Command;
        for text in [
            "plain",
            "with space",
            "it's",
            "'",
            "a'b'c",
            "$HOME",
            "`id`",
            "$(id)",
            "a;echo hacked",
            "a\\b\\",
            "\"quoted\"",
            "*",
            "한글 경로 ('x')",
        ] {
            let out = Command::new("/bin/sh")
                .arg("-c")
                .arg(format!("printf %s {}", sh_single_quote(text)))
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), text, "{text}");
        }
    }

    #[cfg(unix)]
    mod unix_files {
        use super::super::super::test_util::TempDir;
        use super::*;
        use std::fs;
        use std::os::unix::fs::PermissionsExt;

        /// 이 사용자만 쓰는 폴더 (umask 와 상관없이 0700)
        fn private_dir(name: &str) -> TempDir {
            let dir = TempDir::new(name);
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
            dir
        }

        fn names(dir: &Path) -> Vec<String> {
            let mut names: Vec<String> = fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            names.sort();
            names
        }

        #[test]
        fn the_script_is_written_executable_for_the_owner_only() {
            let dir = private_dir("login-script");
            let path = write_login_script(&dir, Path::new("/opt/claude")).unwrap();
            assert_eq!(path, dir.join(LOGIN_SCRIPT_NAME));
            assert_eq!(
                fs::read_to_string(&path).unwrap(),
                "#!/bin/sh\nexec '/opt/claude' auth login\n"
            );
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o700
            );
            // 임시 파일이 남지 않는다
            assert_eq!(names(&dir), [LOGIN_SCRIPT_NAME]);
        }

        #[test]
        fn writing_again_replaces_the_file_and_leaves_nothing_behind() {
            let dir = private_dir("login-script-again");
            write_login_script(&dir, Path::new("/opt/one/claude")).unwrap();
            // 낡은 임시 파일이 남아 있어도 (앞 쓰기가 끊겼다) 새로 쓴다
            fs::write(dir.join(format!("{LOGIN_SCRIPT_NAME}.tmp")), "stale").unwrap();
            let path = write_login_script(&dir, Path::new("/opt/two/claude")).unwrap();
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.contains("'/opt/two/claude'"), "{text}");
            assert_eq!(names(&dir), [LOGIN_SCRIPT_NAME]);
        }

        #[test]
        fn a_link_in_the_place_of_the_script_is_replaced_not_followed() {
            let dir = private_dir("login-script-link");
            let elsewhere = TempDir::new("login-script-elsewhere");
            let victim = elsewhere.join("victim.txt");
            fs::write(&victim, "do not touch").unwrap();
            std::os::unix::fs::symlink(&victim, dir.join(LOGIN_SCRIPT_NAME)).unwrap();
            // 임시 이름 자리의 링크도 따라가지 않는다
            let staging = dir.join(format!("{LOGIN_SCRIPT_NAME}.tmp"));
            std::os::unix::fs::symlink(&victim, staging).unwrap();
            write_login_script(&dir, Path::new("/opt/claude")).unwrap();
            assert_eq!(fs::read_to_string(&victim).unwrap(), "do not touch");
            let target = dir.join(LOGIN_SCRIPT_NAME);
            let meta = fs::symlink_metadata(&target).unwrap();
            assert!(!meta.file_type().is_symlink());
            assert!(fs::read_to_string(&target).unwrap().contains("auth login"));
        }

        #[test]
        fn a_folder_other_users_can_write_is_refused_and_nothing_is_written() {
            let dir = TempDir::new("login-script-shared");
            for mode in [0o777, 0o770, 0o707] {
                fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode)).unwrap();
                let err = write_login_script(&dir, Path::new("/opt/claude")).unwrap_err();
                assert_eq!(err.kind(), "internal", "{mode:o}");
                assert!(fs::read_dir(dir.path()).unwrap().next().is_none());
            }
            // 읽기만 열려 있는 것은 괜찮다
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
            assert!(write_login_script(&dir, Path::new("/opt/claude")).is_ok());
        }

        #[test]
        fn a_refused_path_writes_nothing() {
            let dir = private_dir("login-script-refused");
            for bad in ["/a\nb/claude", "relative/claude", "claude"] {
                assert!(write_login_script(&dir, Path::new(bad)).is_err(), "{bad:?}");
            }
            assert!(names(&dir).is_empty());
        }

        #[test]
        fn a_missing_folder_is_an_error() {
            let root = private_dir("login-script-missing");
            let err = write_login_script(&root.join("nope"), Path::new("/opt/claude")).unwrap_err();
            assert_eq!(err.kind(), "internal");
        }

        /// 가짜 `claude` 를 이름이 고약한 폴더에 두고, 쓴 `.command` 를 그대로 실행해 받은 인자를 본다 (터미널 앱이 하는 것과 같다)
        #[test]
        fn the_written_script_runs_the_program_at_a_hostile_path_with_auth_login() {
            use std::process::Command;
            let root = private_dir("login-script-run");
            let hostile = root.join("a b'c$d;e\"f 한글");
            fs::create_dir(&hostile).unwrap();
            let fake = hostile.join("claude");
            fs::write(&fake, "#!/bin/sh\nprintf 'ARGS:%s|%s' \"$1\" \"$2\"\n").unwrap();
            fs::set_permissions(&fake, fs::Permissions::from_mode(0o755)).unwrap();
            let script = write_login_script(&root, &fake).unwrap();
            // 다른 시험이 같은 때 프로세스를 띄우면 방금 쓴 파일이 잠깐 "사용 중"(ETXTBSY) 일 수 있다 — 그때만 다시 해 본다
            let mut tries = 0;
            let out = loop {
                match Command::new(&script).output() {
                    Err(e) if e.raw_os_error() == Some(26) && tries < 20 => {
                        tries += 1;
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    other => break other.unwrap(),
                }
            };
            assert!(out.status.success(), "{out:?}");
            assert_eq!(String::from_utf8_lossy(&out.stdout), "ARGS:auth|login");
        }
    }
}
