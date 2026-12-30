// 브라우저(`npm run dev`)에서 시험 화면이 돌도록 하는 가짜 Claude 세션. Tauri 밖에서만 `ipc.ts` 가 쓴다.
// 진짜 세션 관리자(`src-tauri/src/claude/`)와 같은 명령 · 이벤트 모양을 흉내 내고 몇 가지 정해진 대본만 돈다:
//  · "질문4" 는 질문 넷짜리 카드(차례로 보이는지) · "권한3" 은 권한 요청 셋이 동시에(맨 앞 하나만 보이는지)
//  · 보낸 말에 "쓰기" 가 있으면 파일 쓰기 권한 요청 · "질문" 이 있으면 질문 카드 · "승인" 이 있으면 단계 승인 질문(하네스 약속 §7-2 의 글 모양) · 그 밖에는 명령 권한 요청
//  · 허용 / 항상 허용 / 거부 / 다르게 말하기 / 질문 답 / 중단 / 끝내기 / 이어 하기
//  · 주소 쿼리 `?workers=one|two|background|permission` (P7-02) — 메시지를 보내면 작업자(서브에이전트) 시작 · 하는 일 · 끝 이벤트가 흐른다 (`fakeWorkers.ts`).
//    중단 · 끝내기는 일하는 작업자를 `stopped` 로 끝낸다 (진짜 세션 관리자와 같다)
//  · 주소 쿼리 `?login=copy` (P11-05, D-59) — 「로그인 창 열기」 가 Linux 처럼 창을 띄우지 않고 붙여 넣을 명령을 돌려준다 (기본은 `opened` — Windows · macOS)
// 문구는 `ko.ts` 의 `lab.fake.*` (D-08).
import { t } from "../i18n/ko";
import { fakeCustom } from "./fakeCustom";
import { fakeHarness } from "./fakeHarness";
import { FAKE_TURN_COST, FAKE_TURN_USAGE, fakeHistory } from "./fakeHistory";
import { fakeHouse } from "./fakeHouse";
import { fakeProgress } from "./fakeProgress";
import { fakeProjects } from "./fakeProjects";
import { fakeSkills } from "./fakeSkills";
import { fakeUpdate } from "./fakeUpdate";
import { FAKE_WORKERS, type FakeWorkerSpec, type FakeWorkersMode, parseFakeWorkersQuery, workerRefOf } from "./fakeWorkers";
import {
  AppError,
  type ApiKeyUse,
  type AppInfo,
  type ClaudeEvent,
  type ClaudeResponse,
  type ClaudeSessionState,
  type ClaudeStatus,
  type LoginLaunch,
  type PermissionRequestInfo,
  type QuestionRequestInfo,
  type RawLogEntry,
  type StartInfo,
  type StartRequest,
  type StopInfo,
  type TurnSummary,
  type WindowShownEvent,
  type WindowShownReason,
  type WindowVisibilityEvent,
  type WorkerOutcome,
  type WorkerRef,
} from "./ipc-types";

type Handler = (args: Record<string, unknown>) => unknown;

interface PendingFake {
  info: PermissionRequestInfo | QuestionRequestInfo;
}

type WorkerStartedEvent = Extract<ClaudeEvent, { type: "worker_started" }>;

/** 가짜 작업자 시나리오의 한 걸음 길이 (밀리초) — 브라우저에서 고양이가 일하는 것이 보이게 느리다. 시험은 `reset({ pace })` 로 줄인다 */
const DEFAULT_WORKER_PACE_MS = 1200;
/** 작업자를 부르는 도구의 이름 (이 CLI 는 `Agent`) */
const AGENT_TOOL = "Agent";

/**
 * 같은 폴더의 다른 표기(대소문자 · `/` · 끝 `\` · 겹친 구분자 · `\\?\`)를 한 키로 모은다 — Rust `store::project_key`(Windows)와 같은 규칙.
 * 가짜 세션의 이어 하기 기록이 실제와 어긋나지 않게 한다.
 */
export function fakeProjectKey(dir: string): string {
  let text = dir.trim().replace(/\//g, "\\");
  if (text.startsWith("\\\\?\\")) text = text.slice(4);
  if (/^unc\\/i.test(text)) text = `\\\\${text.slice(4)}`;
  const unc = text.startsWith("\\\\");
  const joined = text
    .slice(unc ? 2 : 0)
    .split("\\")
    .filter((part) => part !== "" && part !== ".")
    .join("\\");
  const key = !unc && /^[A-Za-z]:$/.test(joined) ? `${joined}\\` : `${unc ? "\\\\" : ""}${joined}`;
  return key.toLowerCase();
}

/**
 * 가짜 planner 설정 (하네스 `planner` 를 읽은 결과 흉내). 주소 쿼리 `?planner=`:
 *  ok (기본, opus · high) · missing (설정 없음 → 모델 · 수준 없이 시작 + 알림) · odd (모델 값이 이상함 → 모델만 빼고 시작 + 알림)
 */
export type FakePlannerMode = "ok" | "missing" | "odd";
const PLANNER_MODES: readonly FakePlannerMode[] = ["ok", "missing", "odd"];

export function parseFakePlannerQuery(search: string): FakePlannerMode {
  const value = new URLSearchParams(search).get("planner");
  return PLANNER_MODES.find((mode) => mode === value) ?? "ok";
}

function plannerChoice(mode: FakePlannerMode): { model: string | null; effort: string | null; warnings: { code: string; detail: string | null }[] } {
  if (mode === "missing") return { model: null, effort: null, warnings: [{ code: "planner_config_missing", detail: "none" }] };
  if (mode === "odd") return { model: null, effort: "high", warnings: [{ code: "planner_model_unusable", detail: "bad_shape" }] };
  return { model: "opus", effort: "high", warnings: [] };
}

/**
 * 가짜 로그인 창 (`claude_open_login`) 결과. 주소 쿼리 `?login=`:
 *  opened (기본, Windows · macOS 처럼 창이 열림) · copy (Linux 처럼 붙여 넣을 명령을 돌려줌)
 */
export type FakeLoginMode = "opened" | "copy";
const LOGIN_MODES: readonly FakeLoginMode[] = ["opened", "copy"];

export function parseFakeLoginQuery(search: string): FakeLoginMode {
  const value = new URLSearchParams(search).get("login");
  return LOGIN_MODES.find((mode) => mode === value) ?? "opened";
}

/**
 * API 키로 도는 PC 흉내 (D-60, P11-12). 주소 쿼리 `?apikey=on` 환경 변수의 키 · `settings` 설정 파일의 키 · `helper` `apiKeyHelper` · `other` 그 밖의 키.
 * 빼기는 환경 변수의 키에만 닿는다 (`settings` · `helper` · `other` 는 그대로 남는다). 빼기를 고른 값은 새로고침하면 사라진다
 */
export type FakeApiKeyMode = "off" | "env" | "settings" | "helper" | "other";
const API_KEY_MODES: ReadonlyMap<string, FakeApiKeyMode> = new Map([
  ["on", "env"],
  ["settings", "settings"],
  ["helper", "helper"],
  ["other", "other"],
]);

export function parseFakeApiKeyQuery(search: string): FakeApiKeyMode {
  return API_KEY_MODES.get(new URLSearchParams(search).get("apikey") ?? "") ?? "off";
}

/** 주소 쿼리 `?billing=on` — 키보다 먼저 쓰이는 과금 설정의 환경 변수가 있는 PC (P11-13) */
export function parseFakeBillingQuery(search: string): boolean {
  return new URLSearchParams(search).get("billing") === "on";
}
const FAKE_OTHER_BILLING = ["CLAUDE_CODE_USE_BEDROCK", "ANTHROPIC_AUTH_TOKEN"];

/** 진짜 Linux 가 돌려주는 모양의 글 (sh 작은따옴표로 감싼 절대 경로 + `auth login`) */
const FAKE_LOGIN_COMMAND = "'/home/fake/.local/bin/claude' auth login";

/** 턴 하나의 토큰 · 비용 — 츄르 요약(`fakeHistory.ts`)이 같은 값으로 "지금 세션" 을 센다 */
const EMPTY_USAGE = { ...FAKE_TURN_USAGE };

function turnSummary(outcome: TurnSummary["outcome"], total: number): TurnSummary {
  return {
    outcome,
    subtype: outcome === "success" ? "success" : "error_during_execution",
    isError: outcome !== "success",
    terminalReason: outcome === "success" ? "completed" : "aborted_tools",
    result: outcome === "success" ? t("lab.fake.done") : null,
    errors: [],
    apiErrorStatus: null,
    durationMs: 1200,
    numTurns: 2,
    usage: EMPTY_USAGE,
    costUsd: FAKE_TURN_COST,
    totalCostUsd: total,
  };
}

export function createFakeClaude() {
  const listeners = new Set<(event: ClaudeEvent) => void>();
  const windowShownListeners = new Set<(event: WindowShownEvent) => void>();
  const windowVisibilityListeners = new Set<(event: WindowVisibilityEvent) => void>();
  const lastSessions = new Map<string, string>();
  const rawLog: RawLogEntry[] = [];
  let session: { projectId: number; projectDir: string; sessionId: string; busy: boolean; turns: number; finishedTurns: number } | null = null;
  /** 시험이 정한 planner 값. 없으면 부를 때마다 주소 쿼리를 읽는다 */
  let plannerOverride: FakePlannerMode | null = null;
  /** 시험이 정한 작업자 시나리오 · 걸음 길이. 없으면 주소 쿼리 · 기본값 */
  let workersOverride: FakeWorkersMode | null = null;
  let workerPace = DEFAULT_WORKER_PACE_MS;
  const workersMode = (): FakeWorkersMode => workersOverride ?? parseFakeWorkersQuery(typeof window === "undefined" ? "" : window.location.search);
  /** 지금 일하는 가짜 작업자들 (부른 도구 호출 ID → 시작 이벤트) */
  const workers = new Map<string, WorkerStartedEvent>();
  /** 작업자 도구 호출 ID 를 만드는 번호 — `reset` 해도 되돌리지 않는다 (앞 시나리오의 남은 타이머가 새 작업자를 건드리지 않게) */
  let workerSeq = 0;
  /** 시험이 정한 로그인 창 결과. 없으면 부를 때마다 주소 쿼리를 읽는다 */
  let loginOverride: FakeLoginMode | null = null;
  const loginMode = (): FakeLoginMode => loginOverride ?? parseFakeLoginQuery(typeof window === "undefined" ? "" : window.location.search);
  /** 시험이 정한 API 키 흉내. 없으면 부를 때마다 주소 쿼리를 읽는다 */
  let apiKeyOverride: FakeApiKeyMode | null = null;
  let apiKeySkipped = false;
  const apiKeyMode = (): FakeApiKeyMode => apiKeyOverride ?? parseFakeApiKeyQuery(typeof window === "undefined" ? "" : window.location.search);
  let billingOverride: boolean | null = null;
  const otherBilling = (): string[] => ((billingOverride ?? parseFakeBillingQuery(typeof window === "undefined" ? "" : window.location.search)) ? [...FAKE_OTHER_BILLING] : []);
  /** 지금 어느 키로 도는가 (진짜는 `api_key.rs` 의 `ApiKeyUse::from_source`) */
  const apiKeyUse = (): ApiKeyUse => {
    const mode = apiKeyMode();
    if (mode === "env") return apiKeySkipped ? "none" : "env";
    return mode === "off" ? "none" : mode;
  };
  /** 지금 세션의 `apiKeySource` (시작할 때 정해진다) */
  let keySource = "none";
  /** 이번 세션에서 `api_key_in_use` 를 아직 안 냈다면 첫 턴에 낼 것 (설정 파일 · helper 의 키는 CLI 가 첫 턴에 알려 준다) */
  let keyNotice: ApiKeyUse | null = null;
  /** 턴이 열렸다 — 진짜 `system/init` 처럼 `apiKeySource` 를 싣고, 미뤄 둔 키 알림이 있으면 한 번 낸다 */
  const emitTurnStarted = (sessionId: string) => {
    emit({ type: "turn_started", sessionId, model: "fake-haiku", cliVersion: "2.1.296", permissionMode: "default", apiKeySource: keySource });
    if (keyNotice !== null) emit({ type: "warning", code: "api_key_in_use", detail: keyNotice });
    keyNotice = null;
  };
  const plannerMode = (): FakePlannerMode => plannerOverride ?? parseFakePlannerQuery(typeof window === "undefined" ? "" : window.location.search);
  const pending = new Map<string, PendingFake>();
  let counter = 0;

  const emit = (event: ClaudeEvent) => {
    for (const listener of [...listeners]) {
      // 한 구독자의 오류가 뒤 구독자를 막지 않게 한다 (실제 Tauri 이벤트도 구독자마다 따로 불린다).
      try {
        listener(event);
      } catch (error) {
        console.error("fake claude: an event listener threw", error);
      }
    }
  };
  const later = (fn: () => void, ms = 5) => {
    setTimeout(fn, ms);
  };
  const log = (dir: RawLogEntry["dir"], text: string) => {
    const entry: RawLogEntry = { seq: rawLog.length, dir, text, truncated: false, originalLen: text.length, atMs: rawLog.length * 10 };
    rawLog.push(entry);
    emit({ type: "raw_log", ...entry });
  };
  const nextId = (prefix: string) => `${prefix}-${++counter}`;

  const requireSession = () => {
    if (!session) throw new AppError("no_session", "no session is running");
    return session;
  };

  function beginTurn(text: string, deferred: boolean) {
    const current = requireSession();
    current.busy = true;
    current.turns += 1;
    emit({ type: "user_message", text, deferred });
    log("send", JSON.stringify({ type: "user", message: { role: "user", content: text } }));
    later(() => {
      if (!session) return;
      lastSessions.set(fakeProjectKey(session.projectDir), session.sessionId);
      emitTurnStarted(session.sessionId);
      emit({ type: "text", text: t("lab.fake.greeting") });
      const workersChoice = workersMode();
      if (workersChoice !== "none") runWorkers(workersChoice);
      else if (text.includes("권한3")) for (let i = 0; i < 3; i += 1) askPermission(i === 1 ? "Write" : "Bash");
      else if (text.includes("질문4")) askQuestion(true);
      else if (text.includes("질문")) askQuestion();
      else if (text.includes("승인")) askApproval();
      else if (text.includes("쓰기")) askPermission("Write");
      else askPermission("Bash");
    });
  }

  // ── 작업자(서브에이전트) 시나리오 (P7-02) ──

  /** 작업자를 부른다: 메인의 `Agent` 도구 호출 줄 + 시작 이벤트 */
  function startWorker(spec: FakeWorkerSpec, background: boolean): string {
    workerSeq += 1;
    const toolUseId = `toolu-agent-${workerSeq}`;
    emit({ type: "tool_use", toolUseId, tool: AGENT_TOOL, summary: spec.description });
    const started: WorkerStartedEvent = { type: "worker_started", toolUseId, agentId: `agent-${toolUseId}`, name: spec.name, description: spec.description, background, depth: 1, atMs: Date.now() };
    workers.set(toolUseId, started);
    emit(started);
    return toolUseId;
  }

  /** 아직 일하는 중이면 `fn` 을 부르는 타이머 (끝났거나 세션이 없어졌으면 아무것도 안 한다) */
  function whileWorking(toolUseId: string, steps: number, fn: () => void) {
    later(() => {
      if (session && workers.has(toolUseId)) fn();
    }, workerPace * steps);
  }

  function workerActivity(toolUseId: string, spec: FakeWorkerSpec, index: number) {
    const step = spec.steps[index];
    if (!step) return;
    emit({ type: "worker_activity", toolUseId, tool: step.tool, summary: step.summary, toolUses: index + 1 });
  }

  /** 작업자 하나를 끝낸다. 이미 끝났으면 `false` (두 번 끝나지 않는다) */
  function endWorker(toolUseId: string, outcome: WorkerOutcome): boolean {
    if (!workers.delete(toolUseId)) return false;
    emit({ type: "worker_ended", toolUseId, outcome, atMs: Date.now() });
    return true;
  }

  function endAllWorkers(outcome: WorkerOutcome) {
    for (const toolUseId of [...workers.keys()]) endWorker(toolUseId, outcome);
  }

  /** 작업자 하나가 일하는 모습: 하는 일이 바뀌다가 끝난다. 끝나면 `after` */
  function work(spec: FakeWorkerSpec, toolUseId: string, endAt: number, after: () => void) {
    spec.steps.forEach((_, index) => {
      whileWorking(toolUseId, index + 1, () => workerActivity(toolUseId, spec, index));
    });
    whileWorking(toolUseId, endAt, () => {
      if (endWorker(toolUseId, "done")) after();
    });
  }

  function runWorkers(mode: Exclude<FakeWorkersMode, "none">) {
    const current = requireSession();
    const spec = FAKE_WORKERS.tester;
    if (mode === "one") {
      const id = startWorker(spec, false);
      work(spec, id, 3, () => {
        emit({ type: "tool_result", toolUseId: id, isError: false, summary: spec.description });
        finishTurn("success", t("lab.fake.done"));
      });
    } else if (mode === "two") {
      const first = startWorker(FAKE_WORKERS.ui, false);
      const second = startWorker(FAKE_WORKERS.system, false);
      const closeTurn = () => {
        if (workers.size === 0) finishTurn("success", t("lab.fake.done"));
      };
      work(FAKE_WORKERS.ui, first, 3, closeTurn);
      work(FAKE_WORKERS.system, second, 4, closeTurn);
    } else if (mode === "background") {
      // 부른 턴은 바로 끝나고 작업자는 그 뒤에도 일한다 — 끝 알림이 오면 CLI 가 스스로 둘째 턴을 연다
      const id = startWorker(spec, true);
      emit({ type: "tool_result", toolUseId: id, isError: false, summary: "launched" });
      later(() => finishTurn("success", t("lab.fake.done")), workerPace / 4);
      work(spec, id, 4, () => {
        if (!session || session.busy) return;
        session.busy = true;
        session.turns += 1;
        emitTurnStarted(current.sessionId);
        finishTurn("success", t("lab.fake.done"));
      });
    } else {
      // 작업자가 권한이 필요한 도구를 쓴다 — 요청에 어느 작업자인지 붙는다. 답하면 작업자가 끝난다 (`claude_session_respond`)
      const id = startWorker(spec, false);
      workerActivity(id, spec, 0);
      whileWorking(id, 1, () => askPermission("Write", workerRefOf(id, spec)));
    }
  }

  function askPermission(tool: "Bash" | "Write", worker?: WorkerRef) {
    const current = requireSession();
    const requestId = nextId("fake-perm");
    const info: PermissionRequestInfo =
      tool === "Bash"
        ? {
            requestId,
            toolUseId: nextId("toolu"),
            ...(worker ? { worker } : {}),
            tool: "Bash",
            displayName: "Bash",
            description: "mkdir demo",
            command: "mkdir demo",
            path: null,
            cwd: current.projectDir,
            input: { command: "mkdir demo" },
            alwaysRule: { rule: "Bash(mkdir demo *)", scope: "suggested", folder: null },
          }
        : {
            requestId,
            toolUseId: nextId("toolu"),
            ...(worker ? { worker } : {}),
            tool: "Write",
            displayName: "Write",
            description: "src/new.ts",
            command: null,
            path: `${current.projectDir}\\src\\new.ts`,
            cwd: current.projectDir,
            input: { file_path: `${current.projectDir}\\src\\new.ts`, content: "export {};" },
            alwaysRule: { rule: "Edit(/src/**)", scope: "folder", folder: "src" },
          };
    emit({ type: "tool_use", toolUseId: info.toolUseId ?? "", tool: info.tool, summary: info.command ?? info.path ?? "" });
    pending.set(requestId, { info });
    emit({ type: "permission_request", ...info });
  }

  function askQuestion(four = false) {
    const requestId = nextId("fake-q");
    const info: QuestionRequestInfo = {
      requestId,
      toolUseId: nextId("toolu"),
      questions: [
        {
          question: t("lab.fake.q1.question"),
          header: t("lab.fake.q1.header"),
          multiSelect: false,
          options: [
            { label: t("lab.fake.q1.o1"), description: t("lab.fake.q1.d1"), preview: null },
            { label: t("lab.fake.q1.o2"), description: null, preview: null },
            { label: t("lab.fake.q1.o3"), description: null, preview: null },
          ],
        },
        {
          question: t("lab.fake.q2.question"),
          header: t("lab.fake.q2.header"),
          multiSelect: true,
          options: [
            { label: t("lab.fake.q2.o1"), description: null, preview: null },
            { label: t("lab.fake.q2.o2"), description: null, preview: null },
            { label: t("lab.fake.q2.o3"), description: null, preview: null },
          ],
        },
      ],
    };
    if (four) {
      info.questions.push(
        {
          question: t("lab.fake.q3.question"),
          header: t("lab.fake.q3.header"),
          multiSelect: false,
          options: [
            { label: t("lab.fake.q3.o1"), description: null, preview: null },
            { label: t("lab.fake.q3.o2"), description: null, preview: null },
          ],
        },
        {
          question: t("lab.fake.q4.question"),
          header: t("lab.fake.q4.header"),
          multiSelect: false,
          options: [
            { label: t("lab.fake.q4.o1"), description: null, preview: null },
            { label: t("lab.fake.q4.o2"), description: null, preview: null },
          ],
        },
      );
    }
    pending.set(requestId, { info });
    emit({ type: "question_request", ...info });
  }

  /** 단계 승인 질문 — 질문 글이 하네스 약속 §7-2 의 모양이다 (앱이 네 칸으로 읽어 승인 카드로 보인다) */
  function askApproval() {
    const requestId = nextId("fake-appr");
    const info: QuestionRequestInfo = {
      requestId,
      toolUseId: nextId("toolu"),
      questions: [
        {
          question: t("lab.fake.approval.question"),
          header: t("lab.fake.approval.header"),
          multiSelect: false,
          options: [
            { label: t("lab.fake.approval.o1"), description: t("lab.fake.approval.d1"), preview: null },
            { label: t("lab.fake.approval.o2"), description: t("lab.fake.approval.d2"), preview: null },
          ],
        },
      ],
    };
    pending.set(requestId, { info });
    emit({ type: "question_request", ...info });
  }

  function finishTurn(outcome: TurnSummary["outcome"], message?: string) {
    const current = session;
    if (!current) return;
    if (message) emit({ type: "text", text: message });
    current.busy = false;
    current.finishedTurns += 1;
    emit({ type: "turn_ended", ...turnSummary(outcome, FAKE_TURN_COST * current.turns) });
  }

  /** 진짜 CLI 처럼 키로 돌면 `authMethod` 가 키를 말한다 */
  const authMethod = (): string => {
    const use = apiKeyUse();
    if (use === "none") return "claude.ai";
    return use === "helper" ? "api_key_helper" : "api_key";
  };

  const discover = (): ClaudeStatus => ({
    found: true,
    path: "C:\\fake\\claude.exe",
    version: "2.1.296",
    knownVersion: "2.1.296",
    versionMatches: true,
    loggedIn: true,
    authMethod: authMethod(),
    subscriptionType: "pro",
    apiKeyPresent: apiKeyMode() === "env",
    apiKeySkipped,
    apiKeyUse: apiKeyUse(),
    otherBilling: otherBilling(),
    problem: null,
  });

  const handlers: Record<string, Handler> = {
    claude_discover: discover,
    claude_api_key_skip: (args): ClaudeStatus => {
      if (typeof args.skip !== "boolean") throw new AppError("invalid_input", "skip is not a boolean");
      apiKeySkipped = args.skip;
      return discover();
    },
    claude_open_login: (): LoginLaunch => (loginMode() === "copy" ? { kind: "copy", command: FAKE_LOGIN_COMMAND } : { kind: "opened" }),
    claude_session_start: (args): StartInfo => {
      const request = args.request as StartRequest | undefined;
      // 진짜처럼 번호만 받는다 (경로 · 모델 · 수준 칸이 없다). 번호가 아니면 거절 — Rust 의 `deny_unknown_fields` + 정수 해석과 같은 쪽
      const projectId = request?.projectId;
      if (typeof projectId !== "number" || !Number.isSafeInteger(projectId)) throw new AppError("invalid_input", "project id is not a number");
      const extra = Object.keys(request ?? {}).filter((key) => !["projectId", "resume"].includes(key));
      if (extra.length > 0) throw new AppError("invalid_input", `unknown field: ${extra[0] ?? ""}`);
      // 진짜 순서: 프로젝트 번호 확인(등록 · 폴더) → 폴더 신뢰 확인 → 돌고 있는 세션 확인 → 이어 하기 기록 확인
      const projectDir = fakeProjects.existingDir(projectId);
      fakeProjects.requireTrusted(projectId); // 폴더의 훅 · 허용 규칙 · MCP 등을 확인하기 전에는 시작하지 않는다 (D-54)
      if (session) throw new AppError("session_running", "a session is already running");
      const saved = lastSessions.get(fakeProjectKey(projectDir)) ?? null;
      if (request?.resume && !saved) throw new AppError("no_saved_session", "no saved session for this project");
      const planner = plannerChoice(plannerMode());
      session = { projectId, projectDir, sessionId: saved ?? nextId("fake-session"), busy: false, turns: 0, finishedTurns: 0 };
      rawLog.length = 0;
      const info: StartInfo = {
        projectId,
        projectDir,
        pid: 4242,
        resumed: !!request?.resume,
        resumeSessionId: request?.resume ? saved : null,
        cliVersion: "2.1.296",
        model: planner.model,
        effort: planner.effort,
      };
      emit({ type: "session_started", ...info });
      for (const warning of planner.warnings) emit({ type: "warning", ...warning });
      const use = apiKeyUse();
      keySource = use === "none" ? "none" : use === "helper" ? "apiKeyHelper" : use === "other" ? "other" : "ANTHROPIC_API_KEY";
      // 환경 키는 시작할 때, 설정 파일 · helper 의 키는 첫 턴에 (`session.rs` 와 같은 때)
      if (use === "env") emit({ type: "warning", code: "api_key_in_use", detail: use });
      keyNotice = use === "env" || use === "none" ? null : use;
      const touchFailed = fakeProjects.touchQuiet(projectId);
      if (touchFailed) emit({ type: "warning", code: "project_touch_failed", detail: touchFailed });
      return info;
    },
    claude_session_send: (args) => {
      const text = String(args.text ?? "");
      const current = requireSession();
      if (!text.trim()) throw new AppError("invalid_input", "message is empty");
      if (current.busy) throw new AppError("turn_in_progress", "a turn is already in progress");
      beginTurn(text, false);
    },
    claude_session_respond: (args) => {
      const requestId = String(args.requestId ?? "");
      const response = args.response as ClaudeResponse;
      requireSession();
      const waiting = pending.get(requestId);
      if (!waiting) throw new AppError("request_not_found", `request not found: ${requestId}`);
      const isQuestion = "questions" in waiting.info;
      if (isQuestion && response.kind !== "answer" && response.kind !== "deny") {
        throw new AppError("invalid_input", "that answer does not fit this kind of request");
      }
      if (!isQuestion && response.kind === "answer") {
        throw new AppError("invalid_input", "that answer does not fit this kind of request");
      }
      if (response.kind === "always_allow" && !("alwaysRule" in waiting.info && waiting.info.alwaysRule)) {
        throw new AppError("invalid_input", "this request has no always-allow rule");
      }
      pending.delete(requestId);
      // 작업자 안의 요청이면 답한 뒤 그 작업자가 마친다 (거부면 실패 · 다르게 말하기면 멈춤)
      const askedBy = waiting.info.worker?.toolUseId ?? null;
      log("send", JSON.stringify({ type: "control_response", response: { request_id: requestId, kind: response.kind } }));
      // 진짜처럼 답이 전해지면 바로 알린다 — 화면과 채팅 기록이 같이 받는다 (글은 다듬은 값)
      emit({
        type: "request_answered",
        requestId,
        kind: response.kind,
        text: response.kind === "tell" ? response.text.trim() : response.kind === "deny" ? response.message?.trim() || null : null,
        answers: response.kind === "answer" ? Object.fromEntries(Object.entries(response.answers).map(([question, value]) => [question, Array.isArray(value) ? value.map((item) => item.trim()) : value.trim()])) : null,
      });
      later(() => {
        if (askedBy) endWorker(askedBy, response.kind === "deny" ? "failed" : response.kind === "tell" ? "stopped" : "done");
        if (response.kind === "tell") {
          finishTurn("interrupted");
          later(() => {
            if (session) beginTurn(response.text, true);
          });
        } else if (response.kind === "deny") {
          emit({ type: "tool_result", toolUseId: "fake", isError: true, summary: t("lab.fake.denied") });
          finishTurn("success", t("lab.fake.denied"));
        } else if (response.kind === "answer") {
          finishTurn("success", t("lab.fake.answered"));
        } else {
          emit({ type: "tool_result", toolUseId: "fake", isError: false, summary: "ok" });
          finishTurn("success", t("lab.fake.done"));
        }
      });
    },
    claude_session_interrupt: () => {
      requireSession();
      for (const [requestId] of pending) emit({ type: "request_cancelled", requestId });
      const hadPending = pending.size > 0;
      pending.clear();
      // 중단하면 일하던 작업자는 모두 멈춘다 (백그라운드 작업자도)
      const hadWorkers = workers.size > 0;
      endAllWorkers("stopped");
      if (session?.busy && (hadPending || hadWorkers)) later(() => finishTurn("interrupted"));
    },
    claude_session_stop: (): StopInfo => {
      if (!session) return { wasRunning: false, forced: false };
      const midTurn = session.busy;
      for (const [requestId] of pending) emit({ type: "request_cancelled", requestId });
      pending.clear();
      // 끝 알림 앞에서 일하던 작업자를 모두 멈춘다
      endAllWorkers("stopped");
      session = null;
      emit({ type: "session_ended", ended: "normal", exitCode: 0, forced: false, midTurn, stderrTail: [] });
      return { wasRunning: true, forced: false };
    },
    claude_session_state: (): ClaudeSessionState => ({
      running: session !== null,
      projectId: session?.projectId ?? null,
      projectDir: session?.projectDir ?? null,
      pid: session ? 4242 : null,
      sessionId: session?.sessionId ?? null,
      busy: session?.busy ?? false,
      pending: [...pending.values()].map(({ info }) =>
        "questions" in info ? ({ type: "question_request", ...info } as const) : ({ type: "permission_request", ...info } as const),
      ),
      workers: [...workers.values()],
    }),
    claude_last_session: (args) => {
      if (typeof args.projectId !== "number" || !Number.isSafeInteger(args.projectId)) throw new AppError("invalid_input", "project id is not a number");
      return lastSessions.get(fakeProjectKey(fakeProjects.existingDir(args.projectId))) ?? null;
    },
    claude_raw_log: () => [...rawLog],
  };

  return {
    handlers,
    subscribe(handler: (event: ClaudeEvent) => void): () => void {
      listeners.add(handler);
      return () => {
        listeners.delete(handler);
      };
    },
    /** 숨어 있던 창이 열린 것을 듣는다 (`ipc.onWindowShown` 의 브라우저 가짜 — 진짜는 Rust 가 트레이 · 다시 실행 때 보낸다) */
    subscribeWindowShown(handler: (event: WindowShownEvent) => void): () => void {
      windowShownListeners.add(handler);
      return () => {
        windowShownListeners.delete(handler);
      };
    },
    /** 개발 · 시험용: 숨어 있던 창이 열린 것을 흉내 낸다 (듣는 쪽마다 따로 불린다 — 한쪽의 오류가 다른 쪽을 막지 않는다) */
    simulateWindowShown(reason: WindowShownReason = "tray") {
      for (const listener of [...windowShownListeners]) {
        try {
          listener({ reason });
        } catch (error) {
          console.error("fake window shown: a listener threw", error);
        }
      }
    },
    /** 창 보임 바뀜(웹뷰 숨김 · 보임)을 듣는다 (`ipc.onWindowVisibility` 의 브라우저 가짜 — 진짜는 Rust 가 창을 숨기거나 최소화할 때 보낸다) */
    subscribeWindowVisibility(handler: (event: WindowVisibilityEvent) => void): () => void {
      windowVisibilityListeners.add(handler);
      return () => {
        windowVisibilityListeners.delete(handler);
      };
    },
    /** 개발 · 시험용: 창이 숨겨지거나 다시 보이는 것을 흉내 낸다 (듣는 쪽마다 따로 불린다 — 한쪽의 오류가 다른 쪽을 막지 않는다) */
    simulateWindowVisibility(visible: boolean) {
      for (const listener of [...windowVisibilityListeners]) {
        try {
          listener({ visible });
        } catch (error) {
          console.error("fake window visibility: a listener threw", error);
        }
      }
    },
    /** 지금 돌고 있는 가짜 세션 (없으면 null) — 츄르 요약의 "지금 세션" (`fakeHistory.ts`). 끝난 턴만 센다 */
    liveRun(): { projectId: number; sessionId: string | null; turns: number } | null {
      return session ? { projectId: session.projectId, sessionId: session.turns > 0 ? session.sessionId : null, turns: session.finishedTurns } : null;
    },
    /** 시험용: 모든 상태를 처음으로 (`planner` · `workers` · `login` · `apiKey` · `billing` 을 주면 쿼리 대신 그 값, 없으면 다시 쿼리를 읽는다. `pace` 는 작업자 시나리오의 한 걸음 길이) */
    reset(next?: { planner?: FakePlannerMode; workers?: FakeWorkersMode; login?: FakeLoginMode; apiKey?: boolean | Exclude<FakeApiKeyMode, "off">; billing?: boolean; pace?: number }) {
      plannerOverride = next?.planner ?? null;
      loginOverride = next?.login ?? null;
      const apiKey = next?.apiKey;
      apiKeyOverride = apiKey === undefined ? null : apiKey === true ? "env" : apiKey === false ? "off" : apiKey;
      apiKeySkipped = false;
      billingOverride = next?.billing ?? null;
      keySource = "none";
      keyNotice = null;
      workersOverride = next?.workers ?? null;
      workerPace = next?.pace ?? DEFAULT_WORKER_PACE_MS;
      workers.clear();
      session = null;
      pending.clear();
      lastSessions.clear();
      rawLog.length = 0;
      listeners.clear();
      windowShownListeners.clear();
      windowVisibilityListeners.clear();
      counter = 0;
    },
  };
}

export const fakeClaude = createFakeClaude();
// 앱 업데이트 가짜 (`fakeUpdate.ts`) — `ipc.onAppUpdate` 가 브라우저에서 이 모듈로 이벤트를 듣는다
export { fakeUpdate };
// 프로젝트 빼기(`fakeProjects.ts`)가 "그 프로젝트의 세션이 돌고 있나" 를 물을 수 있게 이어 준다 (진짜 `projects::remove` → `SessionManager::while_project_idle`)
fakeProjects.bindSession(() => fakeClaude.liveRun()?.projectId ?? null);

/** 브라우저 가짜 모드가 `ipc.ts` 대신 명령을 돌려주는 자리 — 앱 정보 가짜도 여기 둔다 (출시 빌드 번들에 안 들어가게 이 파일 안에만). */
export async function fakeCall(command: string, args: Record<string, unknown>): Promise<unknown> {
  const handlers: Record<string, Handler> = {
    app_info: (): AppInfo => ({ name: "Nyanitor", version: "0.0.0-browser" }),
    ...fakeClaude.handlers,
    ...fakeHarness.handlers,
    ...fakeCustom.handlers,
    ...fakeHouse.handlers,
    ...fakeHistory.handlersFor(() => fakeClaude.liveRun()),
    ...fakeProjects.handlers,
    ...fakeProgress.handlers,
    ...fakeSkills.handlers,
    ...fakeUpdate.handlers,
  };
  const handler = handlers[command];
  if (!handler) {
    throw new AppError("internal", `no fake handler for command: ${command}`);
  }
  return handler(args);
}
