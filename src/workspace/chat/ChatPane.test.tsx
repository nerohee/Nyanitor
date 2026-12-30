// 채팅 판 (가짜 세션) — 빈 상태 → 시작 단추 → 먹물 글 · 질문 · 단계 승인 · 권한 카드에 답하기(키보드), 답한 카드는 접힘, 중단 · 세션 끝내기,
// 다른 프로젝트에서 도는 중, 이어 하기 · 새 대화, 준비 안 됨, 기록(`?history=full`) · 이전 쪽 · 지나간 카드, 세션 츄르, 화면을 다시 그릴 때.
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { fakeClaude } from "../../lib/fakeClaude";
import { fakeHistory, type FakeHistoryMode } from "../../lib/fakeHistory";
import { fakeProjects } from "../../lib/fakeProjects";
import { fakeSkills } from "../../lib/fakeSkills";
import { ipc } from "../../lib/ipc";
import { AppError, type ClaudeEvent, type ClaudeStatus, type ProjectEntry } from "../../lib/ipc-types";
import { ChatPane } from "./ChatPane";
import { NoticeLine } from "./Lines";
import { resetSessionStore, startSessionStore, useSessionStore } from "./sessionStore";

function projectsList(): ProjectEntry[] {
  return (fakeProjects.handlers.projects_list({}) as { projects: ProjectEntry[] }).projects;
}
const project = (id: number): ProjectEntry => {
  const found = projectsList().find((entry) => entry.id === id);
  if (!found) throw new Error(`no fake project ${id}`);
  return found;
};

function reset(history: FakeHistoryMode = "empty") {
  resetSessionStore();
  fakeClaude.reset();
  fakeProjects.reset();
  fakeHistory.reset(history);
  fakeSkills.reset();
}

beforeEach(() => reset());
afterEach(() => {
  vi.restoreAllMocks();
  reset();
});

async function mount(id = 1, options: { onGoProject?: (id: number) => void } = {}) {
  await startSessionStore();
  const onGoProject = options.onGoProject ?? vi.fn();
  const view = render(<ChatPane key={id} project={project(id)} projects={projectsList()} onGoProject={onGoProject} />);
  // Claude 확인이 끝나기 전에는 보내지 않는다 (P11-13) — 끝난 상태에서 시작
  await act(async () => {});
  return { ...view, onGoProject };
}

const input = () => screen.getByRole("textbox", { name: "보낼 말" });

async function say(text: string) {
  fireEvent.change(input(), { target: { value: text } });
  fireEvent.keyDown(input(), { key: "Enter" });
}

describe("시작", () => {
  it("대화가 없으면 빈 상태 — 프로젝트 스킬로 시작 단추 → 세션이 시작되고 먹물 글 · 권한 카드가 온다", async () => {
    await mount(1);
    expect(await screen.findByText("요구사항을 쓰고 시작해요")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "/desktop-app requirements.md 로 시작" }));
    // 보낸 말 · 먹물 글 · 권한 카드(가짜 대본: 그 밖의 말은 명령 권한)
    expect(await screen.findByText("/desktop-app requirements.md")).toBeInTheDocument();
    expect(await screen.findByText("가짜 Claude 예요. 정해진 대본대로만 움직여요.")).toBeInTheDocument();
    const card = await screen.findByRole("article", { name: "권한 요청" });
    expect(card).toHaveAttribute("data-pending", "true");
    expect(screen.getByText("답을 기다리는 중", { selector: ".wc-head__pill" })).toBeInTheDocument();
    // 머리: 모델 · 수준(돌려받은 값) · 세션 츄르 · 세션 끝내기
    expect(screen.getByText("opus · high")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByText(/츄르 약/)).toBeInTheDocument());
    expect(screen.getByRole("button", { name: "세션 끝내기" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "기다리는 카드로 (1)" })).toBeInTheDocument();
  });

  it("프로젝트에 스킬이 없으면 스킬 고르기부터 — 단추가 스킬 고르기를 연다", async () => {
    fakeProjects.handlers.project_update({ id: 1, patch: { skill: null } });
    await mount(1);
    fireEvent.click(await screen.findByRole("button", { name: "스킬 고르기" }));
    expect(await screen.findByRole("listbox")).toBeInTheDocument();
    fireEvent.keyDown(screen.getByRole("listbox"), { key: "Enter" });
    expect(input()).toHaveValue("/desktop-app ");
  });

  it("시작이 실패하면(폴더 없음) 한 줄 — 입력은 막지 않는다", async () => {
    vi.spyOn(ipc, "claudeSessionStart").mockRejectedValue(new AppError("project_folder_missing", "x"));
    await mount(1);
    fireEvent.click(await screen.findByRole("button", { name: "/desktop-app requirements.md 로 시작" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("프로젝트 폴더를 찾을 수 없어요.");
    expect(screen.getByRole("textbox", { name: "보낼 말" })).toBeInTheDocument();
  });

  it("폴더가 없어진 프로젝트는 입력줄 대신 한 줄 — 시작 단추도 막힌다", async () => {
    await mount(3);
    expect(await screen.findByText("프로젝트 폴더를 찾을 수 없어서 대화를 시작할 수 없어요.")).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "보낼 말" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: /로 시작/ })).toBeDisabled();
  });
});

describe("카드에 답하기 (키보드)", () => {
  it("질문 → 고르고 Enter → 접혀서 고른 답이 보이고, 턴이 끝나면 쉬는 중", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("질문 하나 해 줘");
    const card = await screen.findByRole("article", { name: "질문" });
    expect(within(card).getByText("어떤 색이 좋아요?")).toBeInTheDocument();
    // 질문은 하나씩 — 하나 고르기는 고르면 다음, 여러 개 고르기는 Enter 로 다음, 요약에서 보낸다
    fireEvent.click(within(card).getByRole("radio", { name: /초록/ }));
    const box = await within(card).findByRole("checkbox", { name: /그림/ });
    box.focus();
    fireEvent.click(box);
    fireEvent.keyDown(box, { key: "Enter" });
    await within(card).findByRole("heading", { name: "이렇게 보낼까요?" });
    fireEvent.click(within(card).getByRole("button", { name: "답 보내기" }));
    // 접힘: 단추 · 선택지 없음, 고른 답
    await waitFor(() => expect(within(screen.getByRole("article", { name: "질문" })).getByText("초록")).toBeInTheDocument());
    const done = screen.getByRole("article", { name: "질문" });
    expect(within(done).queryByRole("radio")).not.toBeInTheDocument();
    expect(done).toHaveAttribute("data-status", "answered");
    expect(within(done).getByText("그림")).toBeInTheDocument();
    expect(await screen.findByText("답을 받았어요.")).toBeInTheDocument();
    await waitFor(() => expect(screen.getByText("쉬는 중", { selector: ".wc-head__pill" })).toBeInTheDocument());
  });

  it("단계 승인 — 네 칸 카드에서 승인", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("계획을 보여 주고 승인 받아 줘");
    const card = await screen.findByRole("article", { name: "승인 요청" });
    expect(within(card).getByText("앱에서 하네스를 받아 설치하고 원본 업데이트를 미리 본다")).toBeInTheDocument();
    fireEvent.click(within(card).getByRole("button", { name: "승인" }));
    await waitFor(() => expect(screen.getByRole("article", { name: "승인 요청" })).toHaveAttribute("data-status", "answered"));
    expect(screen.getByText("승인함")).toBeInTheDocument();
  });

  it("권한 — 이번만 허용 → 접힌 결과 한 줄", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("폴더를 만들어 줘");
    const card = await screen.findByRole("article", { name: "권한 요청" });
    expect(within(card).getByText("mkdir demo", { selector: "pre code" })).toBeInTheDocument();
    fireEvent.click(within(card).getByRole("button", { name: "이번만 허용" }));
    await waitFor(() => expect(screen.getByText("이번만 허용함")).toBeInTheDocument());
    expect(await screen.findByText("끝났어요.")).toBeInTheDocument();
  });

  it("권한 요청이 동시에 셋 — 카드는 맨 앞 하나 + 남은 요청 수, 답할 때마다 다음 카드가 그 자리에 (기다리는 수는 전체 그대로)", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("권한3 해 줘");
    await screen.findByRole("button", { name: "기다리는 카드로 (3)" });
    let cards = screen.getAllByRole("article", { name: "권한 요청" });
    expect(cards).toHaveLength(1);
    expect(within(cards[0]!).getByText("남은 요청 2개")).toBeInTheDocument();
    expect(within(cards[0]!).getByText("mkdir demo", { selector: "pre code" })).toBeInTheDocument();
    fireEvent.click(within(cards[0]!).getByRole("button", { name: "이번만 허용" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "기다리는 카드로 (2)" })).toBeInTheDocument());
    // 답한 카드는 기록으로 남고, 기다리는 카드는 다시 하나 (두 번째 요청: 파일 쓰기)
    cards = screen.getAllByRole("article", { name: "권한 요청" });
    const waiting = cards.filter((el) => el.getAttribute("data-pending") === "true");
    expect(cards).toHaveLength(2);
    expect(waiting).toHaveLength(1);
    expect(within(waiting[0]!).getByText("남은 요청 1개")).toBeInTheDocument();
    expect(within(waiting[0]!).getByRole("button", { name: "이 프로젝트에서 항상 허용" })).toBeInTheDocument();
    fireEvent.click(within(waiting[0]!).getByRole("button", { name: "이번만 허용" }));
    await waitFor(() => expect(screen.getByRole("button", { name: "기다리는 카드로 (1)" })).toBeInTheDocument());
    const last = screen.getAllByRole("article", { name: "권한 요청" }).filter((el) => el.getAttribute("data-pending") === "true");
    expect(last).toHaveLength(1);
    expect(within(last[0]!).queryByText(/남은 요청/)).not.toBeInTheDocument();
  });

  it("카드에 답한 뒤 포커스 — 다음 기다리는 카드로, 마지막이면 입력줄로 (D-55)", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("권한3 해 줘");
    await screen.findByRole("button", { name: "기다리는 카드로 (3)" });
    const waiting = () => screen.getAllByRole("article", { name: "권한 요청" }).filter((el) => el.getAttribute("data-pending") === "true");
    for (const left of [2, 1]) {
      const allow = within(waiting()[0]!).getByRole("button", { name: "이번만 허용" });
      allow.focus();
      fireEvent.click(allow);
      await waitFor(() => expect(screen.getByRole("button", { name: `기다리는 카드로 (${left})` })).toBeInTheDocument());
      await waitFor(() => expect(document.activeElement).toBe(waiting()[0]));
    }
    const allow = within(waiting()[0]!).getByRole("button", { name: "이번만 허용" });
    allow.focus();
    fireEvent.click(allow);
    await waitFor(() => expect(waiting()).toHaveLength(0));
    await waitFor(() => expect(document.activeElement).toBe(input()));
  });

  it("기다리는 카드가 있으면 채팅 안의 첫 Tab 은 카드로 — 한 번만, 새 카드가 오면 다시 (2026-11-14 고객)", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("권한3 해 줘");
    await screen.findByRole("button", { name: "기다리는 카드로 (3)" });
    const first = () => screen.getAllByRole("article", { name: "권한 요청" }).find((el) => el.getAttribute("data-pending-card") === "true")!;
    input().focus();
    // 입력줄에서 Tab → 기다리는 카드 (기본 이동은 막는다)
    expect(fireEvent.keyDown(input(), { key: "Tab" })).toBe(false);
    expect(document.activeElement).toBe(first());
    // 다시 입력줄로 와서 Tab → 이번엔 보통 순서 (채팅에 갇히지 않게)
    input().focus();
    expect(fireEvent.keyDown(input(), { key: "Tab" })).toBe(true);
    expect(document.activeElement).toBe(input());
    // Shift+Tab 은 건드리지 않는다
    expect(fireEvent.keyDown(input(), { key: "Tab", shiftKey: true })).toBe(true);
    // 포커스가 채팅 밖으로 나갔다가 Tab 으로 들어오면 다시 카드부터
    const outside = document.createElement("button");
    document.body.appendChild(outside);
    outside.focus();
    fireEvent.keyDown(outside, { key: "Tab" });
    input().focus();
    expect(document.activeElement).toBe(first());
    // 마우스로 누른 것(바로 앞 Tab 이 없음)은 그대로
    outside.focus();
    await new Promise((resolve) => setTimeout(resolve, 250));
    input().focus();
    expect(document.activeElement).toBe(input());
    outside.remove();
  });

  it("카드에 답해도 포커스가 카드 밖(입력줄)에 있었다면 옮기지 않는다", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("권한3 해 줘");
    await screen.findByRole("button", { name: "기다리는 카드로 (3)" });
    const other = screen.getByRole("button", { name: "세션 끝내기" });
    other.focus();
    const allow = within(screen.getAllByRole("article", { name: "권한 요청" })[0]!).getByRole("button", { name: "이번만 허용" });
    fireEvent.click(allow);
    await waitFor(() => expect(screen.getByRole("button", { name: "기다리는 카드로 (2)" })).toBeInTheDocument());
    expect(document.activeElement).toBe(other);
  });

  it("권한 — 항상 허용 · 다르게 하라고 말하기(중단 줄 + 말이 새 메시지로)", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("쓰기 해 줘");
    let card = await screen.findByRole("article", { name: "권한 요청" });
    fireEvent.click(within(card).getByRole("button", { name: "이 프로젝트에서 항상 허용" }));
    await waitFor(() => expect(screen.getByText("이 프로젝트에서 항상 허용함")).toBeInTheDocument());
    await screen.findByText("끝났어요.");
    await say("명령 하나 돌려 줘");
    await waitFor(() => expect(screen.getAllByRole("article", { name: "권한 요청" }).some((el) => el.getAttribute("data-pending") === "true")).toBe(true));
    card = screen.getAllByRole("article", { name: "권한 요청" }).find((el) => el.getAttribute("data-pending") === "true") as HTMLElement;
    fireEvent.click(within(card).getByRole("button", { name: "다르게 하라고 말하기" }));
    fireEvent.change(within(card).getByRole("textbox", { name: "거부하는 이유 · 대신 할 것" }), { target: { value: "라이브러리 없이 해 줘" } });
    fireEvent.click(within(card).getByRole("button", { name: "거부하고 보내기" }));
    expect(await screen.findByText("다르게 하라고 말했어요: 라이브러리 없이 해 줘")).toBeInTheDocument();
    // 중단된 턴(중단 줄) 뒤에 그 말이 새 사용자 말로 간다
    expect(await screen.findByText("중단했어요")).toBeInTheDocument();
    expect(await screen.findByText("중단한 뒤 전해졌어요")).toBeInTheDocument();
  });

  it("새 카드가 와도 입력줄의 초점을 빼앗지 않는다", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    input().focus();
    fireEvent.change(input(), { target: { value: "질문 해 줘" } });
    fireEvent.keyDown(input(), { key: "Enter" });
    await screen.findByRole("article", { name: "질문" });
    expect(document.activeElement?.closest("article")).toBeNull();
  });
});

describe("중단 · 끝내기", () => {
  it("중단 → 확인 → 기다리던 카드가 취소됨으로, 중단 줄이 생긴다", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("폴더를 만들어 줘");
    const card = await screen.findByRole("article", { name: "권한 요청" });
    fireEvent.click(screen.getByRole("button", { name: "중단" }));
    fireEvent.click(screen.getByRole("button", { name: "멈추기" }));
    await waitFor(() => expect(card).toHaveAttribute("data-status", "cancelled"));
    expect(within(card).getByText("중단했거나 세션이 끝나서 취소됐어요.")).toBeInTheDocument();
    expect(within(card).queryByRole("button")).not.toBeInTheDocument();
    expect(await screen.findByText("중단했어요")).toBeInTheDocument();
  });

  it("세션 끝내기 → 확인 한 번 → 세션이 끝난다 (머리의 끝내기 · 모델 · 츄르가 사라진다)", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    await screen.findByRole("article", { name: "권한 요청" });
    fireEvent.click(screen.getByRole("button", { name: "세션 끝내기" }));
    const dialog = screen.getByRole("alertdialog", { name: "이 세션을 끝낼까요?" });
    expect(within(dialog).getByRole("button", { name: "세션 끝내기" })).toHaveFocus();
    fireEvent.click(within(dialog).getByRole("button", { name: "세션 끝내기" }));
    await waitFor(() => expect(useSessionStore.getState().session).toBeNull());
    await waitFor(() => expect(screen.queryByRole("button", { name: "세션 끝내기" })).not.toBeInTheDocument());
    expect(screen.queryByText("opus · high")).not.toBeInTheDocument();
    expect(screen.getByRole("article", { name: "권한 요청" })).toHaveAttribute("data-status", "cancelled");
  });

  it("끝내기 확인에서 Esc · 계속 두기는 세션을 그대로 둔다", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    await screen.findByRole("article", { name: "권한 요청" });
    fireEvent.click(screen.getByRole("button", { name: "세션 끝내기" }));
    fireEvent.keyDown(screen.getByRole("alertdialog"), { key: "Escape" });
    expect(screen.queryByRole("alertdialog")).not.toBeInTheDocument();
    expect(useSessionStore.getState().session).not.toBeNull();
  });
});

describe("다른 프로젝트에서 도는 중", () => {
  async function runningElsewhere() {
    await startSessionStore();
    await ipc.claudeSessionStart({ projectId: 2 });
    await waitFor(() => expect(useSessionStore.getState().session?.projectId).toBe(2));
  }

  it("입력줄 대신 이유 + 그 프로젝트로 가기 · 그 세션 끝내고 여기서 시작", async () => {
    await runningElsewhere();
    const { onGoProject } = await mount(1);
    expect(await screen.findByText("지금 「레시피 상자」에서 먹물이 일하는 중이에요")).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "보낼 말" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "세션 끝내기" })).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "/desktop-app requirements.md 로 시작" })).toBeDisabled();
    fireEvent.click(screen.getByRole("button", { name: "그 프로젝트로 가기" }));
    expect(onGoProject).toHaveBeenCalledWith(2);
  });

  it("그 세션 끝내고 여기서 시작 — 확인 한 번 뒤에 끝내고 이 프로젝트에서 시작한다", async () => {
    await runningElsewhere();
    await mount(1);
    fireEvent.click(await screen.findByRole("button", { name: "그 세션 끝내고 여기서 시작" }));
    const dialog = screen.getByRole("alertdialog", { name: "그 세션을 끝내고 여기서 시작할까요?" });
    expect(useSessionStore.getState().session?.projectId).toBe(2);
    fireEvent.click(within(dialog).getByRole("button", { name: "끝내고 여기서 시작" }));
    await waitFor(() => expect(useSessionStore.getState().session?.projectId).toBe(1));
    expect(await screen.findByRole("textbox", { name: "보낼 말" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "세션 끝내기" })).toBeInTheDocument();
  });

  it("확인에서 그대로 두면 아무것도 끝나지 않는다", async () => {
    await runningElsewhere();
    await mount(1);
    fireEvent.click(await screen.findByRole("button", { name: "그 세션 끝내고 여기서 시작" }));
    fireEvent.click(screen.getByRole("button", { name: "그대로 두기" }));
    expect(useSessionStore.getState().session?.projectId).toBe(2);
    expect(screen.getByRole("button", { name: "그 프로젝트로 가기" })).toBeInTheDocument();
  });

  it("그 프로젝트 채팅은 입력줄이 열려 있고 먹물 상태가 '쉬는 중' 이 아니라 세션 정보가 보인다", async () => {
    await runningElsewhere();
    await mount(2);
    expect(await screen.findByRole("textbox", { name: "보낼 말" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "세션 끝내기" })).toBeInTheDocument();
  });
});

describe("이어 하기", () => {
  it("끝난 대화가 있으면 머리에 '새 대화로 시작' — 그냥 보내면 이어 하기(resume)로 시작한다", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    await screen.findByRole("article", { name: "권한 요청" });
    await act(async () => {
      await ipc.claudeSessionStop();
    });
    await waitFor(() => expect(screen.getByRole("button", { name: "새 대화로 시작" })).toBeInTheDocument());
    const start = vi.spyOn(ipc, "claudeSessionStart");
    await say("이어서 해 줘");
    await waitFor(() => expect(start).toHaveBeenCalledWith({ projectId: 1, resume: true }));
  });

  it("새 대화로 시작은 이어 하지 않고(resume: false) 세션만 시작한다", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    await screen.findByRole("article", { name: "권한 요청" });
    await act(async () => {
      await ipc.claudeSessionStop();
    });
    const start = vi.spyOn(ipc, "claudeSessionStart");
    fireEvent.click(await screen.findByRole("button", { name: "새 대화로 시작" }));
    await waitFor(() => expect(start).toHaveBeenCalledWith({ projectId: 1, resume: false }));
    await waitFor(() => expect(useSessionStore.getState().session?.projectId).toBe(1));
  });
});

describe("준비 안 됨", () => {
  const status = (patch: Partial<ClaudeStatus>): ClaudeStatus => ({
    found: true,
    path: "C:\\claude.exe",
    version: "2.1.296",
    knownVersion: "2.1.296",
    versionMatches: true,
    loggedIn: true,
    authMethod: null,
    subscriptionType: null,
    apiKeyPresent: false,
    apiKeySkipped: false,
    apiKeyUse: "none",
    otherBilling: [],
    problem: null,
    ...patch,
  });

  it("Claude 가 없으면 입력줄 대신 한 줄 + 다시 확인", async () => {
    const discover = vi.spyOn(ipc, "claudeDiscover").mockResolvedValue(status({ found: false, path: null }));
    await mount(1);
    expect(await screen.findByText("Claude Code 를 찾을 수 없어요. 설치한 뒤 다시 확인해 주세요.")).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "보낼 말" })).not.toBeInTheDocument();
    discover.mockResolvedValue(status({}));
    fireEvent.click(screen.getByRole("button", { name: "다시 확인" }));
    expect(await screen.findByRole("textbox", { name: "보낼 말" })).toBeInTheDocument();
  });

  it("로그인 안 됨이면 한 줄 + 로그인 단추(claudeOpenLogin)", async () => {
    vi.spyOn(ipc, "claudeDiscover").mockResolvedValue(status({ loggedIn: false }));
    const login = vi.spyOn(ipc, "claudeOpenLogin").mockResolvedValue({ kind: "opened" });
    await mount(1);
    expect(await screen.findByText("Claude Code 에 로그인되어 있지 않아요.")).toBeInTheDocument();
    expect(screen.queryByRole("textbox", { name: "보낼 말" })).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "로그인" }));
    expect(login).toHaveBeenCalledTimes(1);
  });

  it("Linux — 로그인 창 대신 붙여 넣을 명령과 복사 단추 (D-59)", async () => {
    vi.spyOn(ipc, "claudeDiscover").mockResolvedValue(status({ loggedIn: false }));
    vi.spyOn(ipc, "claudeOpenLogin").mockResolvedValue({ kind: "copy", command: "'/home/me/.local/bin/claude' auth login" });
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await mount(1);
    expect(screen.queryByText("'/home/me/.local/bin/claude' auth login")).not.toBeInTheDocument();
    fireEvent.click(await screen.findByRole("button", { name: "로그인" }));
    expect(await screen.findByText("'/home/me/.local/bin/claude' auth login")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "명령 복사" }));
    expect(writeText).toHaveBeenCalledWith("'/home/me/.local/bin/claude' auth login");
    expect(await screen.findByRole("button", { name: "복사했어요" })).toBeInTheDocument();
  });

  it("Linux — 복사를 못 하면 알리고 명령은 그대로 보인다", async () => {
    vi.spyOn(ipc, "claudeDiscover").mockResolvedValue(status({ loggedIn: false }));
    vi.spyOn(ipc, "claudeOpenLogin").mockResolvedValue({ kind: "copy", command: "'/x/claude' auth login" });
    Object.defineProperty(navigator, "clipboard", { value: { writeText: vi.fn().mockRejectedValue(new Error("denied")) }, configurable: true });
    await mount(1);
    fireEvent.click(await screen.findByRole("button", { name: "로그인" }));
    fireEvent.click(await screen.findByRole("button", { name: "명령 복사" }));
    expect(await screen.findByText("복사하지 못했어요. 명령을 직접 골라 복사해 주세요.")).toBeInTheDocument();
    expect(screen.getByText("'/x/claude' auth login")).toBeInTheDocument();
  });

  it("Linux — 클립보드 자체가 없어도 알린다 (WebKitGTK)", async () => {
    vi.spyOn(ipc, "claudeDiscover").mockResolvedValue(status({ loggedIn: false }));
    vi.spyOn(ipc, "claudeOpenLogin").mockResolvedValue({ kind: "copy", command: "'/x/claude' auth login" });
    Object.defineProperty(navigator, "clipboard", { value: undefined, configurable: true });
    await mount(1);
    fireEvent.click(await screen.findByRole("button", { name: "로그인" }));
    fireEvent.click(await screen.findByRole("button", { name: "명령 복사" }));
    expect(await screen.findByText("복사하지 못했어요. 명령을 직접 골라 복사해 주세요.")).toBeInTheDocument();
  });

  it("확인 자체를 못 했거나 로그인 여부를 모르면 막지 않는다", async () => {
    vi.spyOn(ipc, "claudeDiscover").mockResolvedValue(status({ loggedIn: null }));
    await mount(1);
    expect(await screen.findByRole("textbox", { name: "보낼 말" })).toBeInTheDocument();
  });
});

describe("환경의 API 키 (D-60)", () => {
  const USED = "환경 변수에 ANTHROPIC_API_KEY 가 있어요. 대화하면 구독이 아니라 이 키로 API 요금이 나가요.";
  const SKIPPED = "환경 변수의 ANTHROPIC_API_KEY 를 빼고 Claude Code 로그인으로 실행해요.";

  it("키가 없으면 아무 말도 하지 않는다", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    expect(screen.queryByText(/ANTHROPIC_API_KEY/)).not.toBeInTheDocument();
  });

  it("시작하기 전에 키로 요금이 나간다고 알리고, 시작하면 대화 목록의 알림이 대신한다", async () => {
    fakeClaude.reset({ apiKey: true });
    await mount(1);
    expect(await screen.findByText(USED)).toBeInTheDocument();
    expect(input()).toBeInTheDocument(); // 막지 않는다
    await say("안녕");
    expect(await screen.findByText("구독이 아니라 API 요금으로 돌고 있어요")).toBeInTheDocument();
    expect(screen.queryByText(USED)).not.toBeInTheDocument();
  });

  it("빼기를 고르면 포커스를 지키며 바뀌고, 그 뒤 세션에는 키 알림이 없다. 되돌릴 수도 있다", async () => {
    fakeClaude.reset({ apiKey: true });
    await mount(1);
    const button = await screen.findByRole("button", { name: "키 빼고 로그인으로 쓰기" });
    button.focus();
    fireEvent.click(button);
    expect(await screen.findByText(SKIPPED)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "이 API 키로 쓰기" })).toHaveFocus();
    fireEvent.click(screen.getByRole("button", { name: "이 API 키로 쓰기" }));
    expect(await screen.findByText(USED)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "키 빼고 로그인으로 쓰기" }));
    expect(await screen.findByText(SKIPPED)).toBeInTheDocument();
    await say("안녕");
    expect(await screen.findByText("가짜 Claude 예요. 정해진 대본대로만 움직여요.")).toBeInTheDocument();
    expect(screen.queryByText("구독이 아니라 API 요금으로 돌고 있어요")).not.toBeInTheDocument();
  });

  it("뺐더니 로그인이 없으면 로그인 안내와 함께 보인다 — 키로 돌아갈 길이 남는다", async () => {
    fakeClaude.reset({ apiKey: true });
    const found = await ipc.claudeDiscover();
    vi.spyOn(ipc, "claudeApiKeySkip").mockResolvedValue({ ...found, apiKeySkipped: true, loggedIn: false });
    await mount(1);
    fireEvent.click(await screen.findByRole("button", { name: "키 빼고 로그인으로 쓰기" }));
    expect(await screen.findByText("Claude Code 에 로그인되어 있지 않아요.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "이 API 키로 쓰기" })).toBeInTheDocument();
  });

  it("저장하지 못하면 알리고 고른 값은 그대로다", async () => {
    fakeClaude.reset({ apiKey: true });
    vi.spyOn(ipc, "claudeApiKeySkip").mockRejectedValue(new AppError("db_read_only", "read only"));
    await mount(1);
    fireEvent.click(await screen.findByRole("button", { name: "키 빼고 로그인으로 쓰기" }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(screen.getByText(USED)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "키 빼고 로그인으로 쓰기" })).toHaveAttribute("aria-disabled", "false");
  });
});

describe("시작 전 한 줄 — 상태마다 (P11-13)", () => {
  const base = (): ClaudeStatus => ({ ...(fakeClaude.handlers.claude_discover!({}) as ClaudeStatus) });
  const line = () => document.querySelector(".wc-block--key .wc-block__text");
  const show = async (patch: Partial<ClaudeStatus>) => {
    vi.spyOn(ipc, "claudeDiscover").mockResolvedValue({ ...base(), ...patch });
    await mount(1);
  };
  const SKIP = "키 빼고 로그인으로 쓰기";
  const USE = "이 API 키로 쓰기";
  const SETTINGS = "Claude Code 설정에 ANTHROPIC_API_KEY 가 있어요. 대화하면 구독이 아니라 이 키로 API 요금이 나가요. 바꾸려면 Claude Code 설정에서 지워 주세요.";
  const UNCHECKED = "Claude Code 의 로그인 상태를 확인하지 못했어요. 대화하면 어디로 요금이 나가는지 알 수 없어요.";

  it.each<[string, Partial<ClaudeStatus>, string, string[]]>([
    [
      "다른 과금 설정이 키보다 먼저",
      { otherBilling: ["CLAUDE_CODE_USE_BEDROCK", "ANTHROPIC_AUTH_TOKEN"], apiKeyUse: "env", apiKeyPresent: true },
      "환경 변수에 CLAUDE_CODE_USE_BEDROCK, ANTHROPIC_AUTH_TOKEN 설정이 있어요. 대화하면 요금이 구독이 아니라 그쪽으로 나갈 수 있어요.",
      [SKIP],
    ],
    ["env", { apiKeyUse: "env", apiKeyPresent: true }, "환경 변수에 ANTHROPIC_API_KEY 가 있어요. 대화하면 구독이 아니라 이 키로 API 요금이 나가요.", [SKIP]],
    [
      "환경 키를 뺐는데 설정에도 키",
      { apiKeyUse: "settings", apiKeyPresent: true, apiKeySkipped: true },
      "환경 변수의 키는 뺐지만, Claude Code 설정에도 ANTHROPIC_API_KEY 가 있어요. 대화하면 구독이 아니라 그 키로 API 요금이 나가요. 바꾸려면 Claude Code 설정에서 지워 주세요.",
      [USE],
    ],
    ["설정의 키만", { apiKeyUse: "settings" }, SETTINGS, []],
    ["helper", { apiKeyUse: "helper" }, "Claude Code 설정의 apiKeyHelper 가 주는 키로 실행해요. 대화하면 구독이 아니라 API 요금이 나가요. 바꾸려면 Claude Code 설정에서 지워 주세요.", []],
    ["other", { apiKeyUse: "other" }, "Claude Code 가 구독이 아닌 다른 키로 로그인되어 있어요. 대화하면 API 요금이 나갈 수 있어요.", []],
    ["뺌", { apiKeyPresent: true, apiKeySkipped: true }, "환경 변수의 ANTHROPIC_API_KEY 를 빼고 Claude Code 로그인으로 실행해요.", [USE]],
    ["로그인 여부를 모름", { loggedIn: null }, UNCHECKED, ["다시 확인"]],
    ["로그인 여부를 모름 + 환경 키를 뺌", { loggedIn: null, apiKeyPresent: true, apiKeySkipped: true }, UNCHECKED, [USE, "다시 확인"]],
  ])("%s", async (_name, patch, text, buttons) => {
    await show(patch);
    expect(line()).toHaveTextContent(text);
    expect(input()).toHaveAccessibleDescription(text);
    const actions = [...document.querySelectorAll(".wc-block--key button")].map((button) => button.textContent);
    expect(actions).toEqual(buttons);
  });

  it("키가 없으면 줄도 입력칸 설명도 없다", async () => {
    await show({});
    expect(line()).toBeNull();
    expect(input()).not.toHaveAttribute("aria-describedby");
  });

  it("「다시 확인」 — 확인하는 동안 단추가 남고 보내지 않으며, 줄이 없어지면 포커스는 입력줄로", async () => {
    const ok = base();
    let done: (status: ClaudeStatus) => void = () => undefined;
    const discover = vi.spyOn(ipc, "claudeDiscover").mockResolvedValue({ ...ok, loggedIn: null });
    await mount(1);
    discover.mockReturnValue(new Promise<ClaudeStatus>((resolve) => (done = resolve)));
    const start = vi.spyOn(ipc, "claudeSessionStart");
    const retry = screen.getByRole("button", { name: "다시 확인" });
    retry.focus();
    fireEvent.click(retry);
    expect(line()).toHaveTextContent("Claude Code 를 확인하는 중이에요…");
    expect(retry).toHaveFocus();
    expect(retry).toHaveAttribute("aria-disabled", "true");
    await say("안녕");
    expect(start).not.toHaveBeenCalled();
    await act(async () => done(ok));
    expect(line()).toBeNull();
    expect(input()).toHaveFocus();
    expect(input()).toHaveValue("안녕");
    expect(start).not.toHaveBeenCalled(); // 저절로 보내지 않는다
  });
});

describe("확인이 끝나기 전에는 시작하지 않는다 (P11-13)", () => {
  const CHECKING = "Claude Code 를 확인하는 중이에요…";
  const hold = () => {
    const status = fakeClaude.handlers.claude_discover!({}) as ClaudeStatus;
    let resolve: (value: ClaudeStatus) => void = () => undefined;
    let reject: (reason: unknown) => void = () => undefined;
    vi.spyOn(ipc, "claudeDiscover").mockReturnValue(
      new Promise<ClaudeStatus>((yes, no) => {
        resolve = yes;
        reject = no;
      }),
    );
    return { done: () => act(async () => resolve(status)), fail: () => act(async () => reject(new Error("no"))) };
  };

  it("Enter · 보내기 · 스킬 시작이 막히고 글은 남으며, 풀린 뒤에 보낸다", async () => {
    const check = hold();
    const start = vi.spyOn(ipc, "claudeSessionStart");
    await mount(1);
    await say("안녕");
    const send = screen.getByRole("button", { name: "보내기" });
    expect(send).toBeDisabled();
    fireEvent.click(send);
    fireEvent.submit(input().closest("form")!);
    const skill = await screen.findByRole("button", { name: /requirements\.md|로 시작/ });
    expect(skill).toBeDisabled();
    fireEvent.click(skill);
    const note = await screen.findByText(CHECKING);
    expect(note).toHaveAttribute("role", "status");
    expect(input()).toHaveAccessibleDescription(CHECKING);
    expect(start).not.toHaveBeenCalled();
    expect(input()).toHaveValue("안녕");

    await check.done();
    expect(screen.queryByText(CHECKING)).not.toBeInTheDocument();
    expect(skill).toBeEnabled();
    expect(start).not.toHaveBeenCalled();
    await say("안녕");
    await waitFor(() => expect(start).toHaveBeenCalledTimes(1));
    await screen.findByRole("article", { name: "권한 요청" }); // 턴이 다 흐른 뒤에 끝낸다 (다음 시험에 새지 않게)
  });

  it("확인을 못 했으면 막지 않고 알린다", async () => {
    const check = hold();
    const start = vi.spyOn(ipc, "claudeSessionStart");
    await mount(1);
    await check.fail();
    expect(screen.getByText("Claude Code 의 로그인 상태를 확인하지 못했어요. 대화하면 어디로 요금이 나가는지 알 수 없어요.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "다시 확인" })).toBeInTheDocument();
    await say("안녕");
    await waitFor(() => expect(start).toHaveBeenCalledTimes(1));
    await screen.findByRole("article", { name: "권한 요청" }); // 턴이 다 흐른 뒤에 끝낸다 (다음 시험에 새지 않게)
  });

  it("이 프로젝트에서 도는 세션이 있으면 확인 중에도 보낸다", async () => {
    await startSessionStore();
    await act(async () => {
      await ipc.claudeSessionStart({ projectId: 1 });
    });
    hold();
    const send = vi.spyOn(ipc, "claudeSessionSend");
    await mount(1);
    await say("안녕");
    await waitFor(() => expect(send).toHaveBeenCalledWith("안녕"));
  });

  it("키를 바꾸는 동안 바로 확인 중이 되고 막으며, 실패하면 원래 글로 돌아온다", async () => {
    fakeClaude.reset({ apiKey: true });
    let fail: (reason: unknown) => void = () => undefined;
    vi.spyOn(ipc, "claudeApiKeySkip").mockReturnValue(new Promise<ClaudeStatus>((_, no) => (fail = no)));
    const start = vi.spyOn(ipc, "claudeSessionStart");
    await mount(1);
    const USED = "환경 변수에 ANTHROPIC_API_KEY 가 있어요. 대화하면 구독이 아니라 이 키로 API 요금이 나가요.";
    const toggle = screen.getByRole("button", { name: "키 빼고 로그인으로 쓰기" });
    fireEvent.click(toggle);
    expect(screen.queryByText(USED)).not.toBeInTheDocument();
    expect(screen.getByText(CHECKING)).toHaveAttribute("role", "status");
    expect(screen.getAllByText(CHECKING)).toHaveLength(1);
    expect(toggle).toHaveAttribute("aria-disabled", "true");
    expect(screen.getByRole("button", { name: /requirements\.md|로 시작/ })).toBeDisabled();
    await say("안녕");
    expect(start).not.toHaveBeenCalled();
    await act(async () => fail(new AppError("db_read_only", "read only")));
    expect(screen.getByText(USED)).toBeInTheDocument();
    expect(screen.getByRole("alert")).toBeInTheDocument();
    expect(toggle).toHaveAttribute("aria-disabled", "false");
    expect(input()).toHaveValue("안녕");
  });

  it("「새 대화로 시작」 도 확인 중에는 쓸 수 없다", async () => {
    const first = await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    await screen.findByRole("article", { name: "권한 요청" });
    await act(async () => {
      await ipc.claudeSessionStop();
    });
    first.unmount();
    const check = hold();
    await mount(1);
    const fresh = await screen.findByRole("button", { name: "새 대화로 시작" });
    expect(fresh).toBeDisabled();
    await check.done();
    expect(fresh).toBeEnabled();
  });
});

describe("「끝내고 여기서 시작」 의 알림 (P11-13)", () => {
  const USED = "환경 변수에 ANTHROPIC_API_KEY 가 있어요. 대화하면 구독이 아니라 이 키로 API 요금이 나가요.";

  it("확인 창이 열릴 때만 글 · 고르기가 보이고 창의 설명이 그 글을 가리킨다. 바꾸는 동안은 시작할 수 없다", async () => {
    fakeClaude.reset({ apiKey: true });
    await startSessionStore();
    await act(async () => {
      await ipc.claudeSessionStart({ projectId: 1 });
    });
    await mount(2);
    expect(screen.queryByText(USED)).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "그 세션 끝내고 여기서 시작" }));
    const dialog = screen.getByRole("alertdialog");
    expect(screen.getByText(USED)).toBeInTheDocument();
    expect(dialog).toHaveAccessibleDescription(expect.stringContaining(USED));

    let done: (status: ClaudeStatus) => void = () => undefined;
    const skipped = { ...(fakeClaude.handlers.claude_discover!({}) as ClaudeStatus), apiKeySkipped: true, apiKeyUse: "none" as const };
    vi.spyOn(ipc, "claudeApiKeySkip").mockReturnValue(new Promise<ClaudeStatus>((yes) => (done = yes)));
    fireEvent.click(screen.getByRole("button", { name: "키 빼고 로그인으로 쓰기" }));
    const go = screen.getByRole("button", { name: "끝내고 여기서 시작" });
    expect(go).toBeDisabled();
    await act(async () => done(skipped));
    expect(go).toBeEnabled();
    expect(screen.getByRole("button", { name: "이 API 키로 쓰기" })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "그대로 두기" }));
    expect(screen.queryByRole("button", { name: "이 API 키로 쓰기" })).not.toBeInTheDocument();
  });
});

describe("대화 목록의 키 알림 (P11-13)", () => {
  const TITLE = "구독이 아니라 API 요금으로 돌고 있어요";
  it.each<[string | null, string, string]>([
    ["env", TITLE, "환경 변수의 ANTHROPIC_API_KEY 를 넘겨서 시작했어요. 바꾸려면 세션을 끝내고 입력줄 위에서 골라요."],
    ["settings", TITLE, "Claude Code 설정에 ANTHROPIC_API_KEY 가 있어요. 바꾸려면 Claude Code 설정에서 지우고 세션을 다시 시작해요."],
    ["helper", TITLE, "Claude Code 설정의 apiKeyHelper 가 주는 키를 써요. 바꾸려면 Claude Code 설정에서 지우고 세션을 다시 시작해요."],
    ["other", "구독이 아닌 다른 키로 돌고 있어요", "API 요금이 나갈 수 있어요. Claude Code 의 로그인 방법을 확인해 주세요."],
    [null, TITLE, "이 세션은 API 키로 시작했어요."],
  ])("detail=%s", (detail, title, body) => {
    render(<NoticeLine line={{ key: "l-1", kind: "notice", code: "api_key_in_use", detail, resetsAt: null, utilization: null, limitStatus: null }} />);
    expect(screen.getByText(title)).toBeInTheDocument();
    expect(screen.getByText(body)).toBeInTheDocument();
  });
});

describe("기록", () => {
  it("?history=full — 지난 대화가 보이고 이전 대화 더 보기로 앞쪽을 읽는다", async () => {
    reset("full");
    await mount(1);
    expect(await screen.findByText("계획을 정리했어요. 승인해 주세요.")).toBeInTheDocument();
    expect(screen.queryByText(/옛 대화 1 —/)).not.toBeInTheDocument();
    const older = screen.getByRole("button", { name: "이전 대화 더 보기" });
    fireEvent.click(older);
    await waitFor(() => expect(screen.getByText(/옛 대화 1 — 목록 간격/)).toBeInTheDocument());
    // 다 읽으면 단추가 사라진다
    await waitFor(() => expect(screen.queryByRole("button", { name: "이전 대화 더 보기" })).not.toBeInTheDocument());
  });

  it("기록의 카드 — 답한 것은 접혀 있고, 지나간 · 취소된 카드는 답할 수 없다", async () => {
    reset("full");
    await mount(1);
    await screen.findByText("계획을 정리했어요. 승인해 주세요.");
    const articles = screen.getAllByRole("article");
    const expired = articles.filter((el) => el.getAttribute("data-status") === "expired");
    const cancelled = articles.filter((el) => el.getAttribute("data-status") === "cancelled");
    const answered = articles.filter((el) => el.getAttribute("data-status") === "answered");
    expect(expired).toHaveLength(2);
    expect(cancelled).toHaveLength(1);
    expect(answered.length).toBeGreaterThanOrEqual(5);
    for (const card of [...expired, ...cancelled]) {
      expect(within(card).queryByRole("button")).not.toBeInTheDocument();
      expect(within(card).queryByRole("radio")).not.toBeInTheDocument();
    }
    expect(screen.getAllByText("앱을 다시 켜서 답할 수 없어요.").length).toBe(2);
    // 답한 권한 카드: 도구 입력은 기록에 없다 (D-48)
    expect(screen.queryByText("도구 입력 보기")).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "이번만 허용" })).not.toBeInTheDocument();
    // 지난 세션이 갑자기 멈췄으니 먹물 상태는 멈춤
    expect(screen.getByText("멈춤", { selector: ".wc-head__pill" })).toBeInTheDocument();
  });

  it("기록의 알림 줄 — 이어 할 대화 없음 · 한도 · 먹물이 갑자기 멈춤 · 실패한 도구 · 중단", async () => {
    reset("full");
    await mount(1);
    await screen.findByText("계획을 정리했어요. 승인해 주세요.");
    expect(screen.getByText("이어 할 대화를 찾지 못했어요")).toBeInTheDocument();
    expect(screen.getByText(/5시간 사용 한도가 가까워요 \(86%\)/)).toBeInTheDocument();
    expect(screen.getAllByText("먹물이 갑자기 멈췄어요").length).toBeGreaterThan(0);
    // 실패한 도구 결과는 기록에 글 없이 저장된다 (D-48) — 줄은 남고 글만 비어 있다
    const failed = screen.getByText(/도구가 실패했어요/);
    expect(failed).toBeInTheDocument();
    // 글이 비었으니 끝 대시 없이 "도구가 실패했어요" 만
    expect(failed.textContent).toBe("도구가 실패했어요");
    // 지난 일을 지금 일처럼 읽지 않는다 — 기록에서 그린 줄에는 alert · status 역할이 없다
    expect(failed.closest(".wc-toolerr")).not.toHaveAttribute("role");
    expect(document.querySelectorAll(".wc-note[role], .wc-toolerr[role]")).toHaveLength(0);
    expect(screen.getAllByText("중단했어요").length).toBeGreaterThan(0);
    expect(screen.getByText("사용 한도에 닿아 멈췄어요")).toBeInTheDocument();
  });

  it("기록을 읽지 못하면 한 줄 + 다시 시도", async () => {
    const read = vi.spyOn(ipc, "projectChatHistory").mockRejectedValueOnce(new AppError("db_unavailable", "x")).mockResolvedValue({ entries: [], hasMore: false });
    await mount(1);
    expect(await screen.findByText("대화 기록을 읽지 못했어요.")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "다시 읽기" }));
    expect(await screen.findByText("요구사항을 쓰고 시작해요")).toBeInTheDocument();
    expect(read).toHaveBeenCalledTimes(2);
  });
});

describe("세션 츄르", () => {
  const chip = () => document.querySelector(".wc-head__chip:not(.wc-head__chip--mono)")?.textContent ?? "";

  it("턴이 끝날 때마다 바뀐다 — 구독이면 참고용 표시가 붙는다", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("폴더를 만들어 줘");
    const card = await screen.findByRole("article", { name: "권한 요청" });
    await waitFor(() => expect(chip()).toContain("츄르 약 0"));
    fireEvent.click(within(card).getByRole("button", { name: "이번만 허용" }));
    // 가짜 턴 하나 = 토큰 1245
    await waitFor(() => expect(chip()).toContain("츄르 약 1,245"));
    expect(chip()).toContain("참고용");
    // 한 턴 더 → 또 바뀐다
    await screen.findByText("끝났어요.");
    await say("명령 하나 더");
    const next = await waitFor(() => {
      const el = document.querySelector('[data-pending="true"]');
      if (!el) throw new Error("no pending card");
      return el as HTMLElement;
    });
    fireEvent.click(within(next).getByRole("button", { name: "이번만 허용" }));
    await waitFor(() => expect(chip()).toContain("츄르 약 2,490"));
  });

  it("?history=apikey — 키로 과금된 턴이면 참고용 표시가 없다", async () => {
    reset("apikey");
    await mount(1);
    await screen.findByText("계획을 정리했어요. 승인해 주세요.");
    await say("안녕");
    const next = await waitFor(() => {
      const el = document.querySelector('[data-pending="true"]');
      if (!el) throw new Error("no pending card");
      return el as HTMLElement;
    });
    fireEvent.click(within(next).getByRole("button", { name: "이번만 허용" }));
    await waitFor(() => expect(chip()).toContain("츄르 약 1,245"));
    expect(document.querySelector(".wc-head__ref")).toBeNull();
  });
});

describe("화면을 다시 그릴 때", () => {
  it("다른 프로젝트를 갔다 와도(판을 다시 그려도) 대화 · 기다리는 카드가 그대로다 — 세션은 계속 돈다", async () => {
    const { unmount } = await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("질문 해 줘");
    await screen.findByRole("article", { name: "질문" });
    unmount();
    // 고양이 집에 갔다 온 것처럼 새로 그린다 (저장소는 앱 전체에 하나)
    render(<ChatPane project={project(1)} projects={projectsList()} onGoProject={() => undefined} />);
    const card = await screen.findByRole("article", { name: "질문" });
    expect(card).toHaveAttribute("data-pending", "true");
    expect(screen.getByText("질문 해 줘")).toBeInTheDocument();
    expect(useSessionStore.getState().session?.projectId).toBe(1);
    expect(screen.getByText("답을 기다리는 중", { selector: ".wc-head__pill" })).toBeInTheDocument();
  });

  it("앱이 다시 그려져 저장소를 처음부터 시작해도 지금 세션 · 기다리는 카드를 되살린다 (claudeSessionState)", async () => {
    const first = await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("질문 해 줘");
    await screen.findByRole("article", { name: "질문" });
    first.unmount();
    resetSessionStore();
    // 가짜 세션은 그대로 돌고 있다
    await mount(1);
    const card = await screen.findByRole("article", { name: "질문" });
    expect(card).toHaveAttribute("data-pending", "true");
    expect(screen.getByText("답을 기다리는 중", { selector: ".wc-head__pill" })).toBeInTheDocument();
    // 되살린 카드에도 답할 수 있다
    fireEvent.click(within(card).getAllByRole("radio")[0]!);
    fireEvent.click(await within(card).findByRole("checkbox", { name: /그림/ }));
    fireEvent.click(within(card).getByRole("button", { name: "다음" }));
    fireEvent.click(await within(card).findByRole("button", { name: "답 보내기" }));
    await waitFor(() => expect(screen.getByRole("article", { name: "질문" })).toHaveAttribute("data-status", "answered"));
  });
});

describe("목록", () => {
  it("새 글이 오면 맨 아래에 붙는다 — 위를 보고 있으면 끌어내리지 않고 '새 글 n' 단추", async () => {
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    await screen.findByRole("article", { name: "권한 요청" });
    const log = screen.getByTestId("chat-log");
    let top = 0;
    Object.defineProperty(log, "scrollHeight", { configurable: true, get: () => 1000 });
    Object.defineProperty(log, "clientHeight", { configurable: true, get: () => 100 });
    Object.defineProperty(log, "scrollTop", { configurable: true, get: () => top, set: (value: number) => (top = value) });
    // 위로 올려 본다
    top = 0;
    fireEvent.scroll(log);
    act(() => {
      useSessionStore.setState((state) => state);
    });
    fireEvent.click(screen.getByRole("button", { name: "이번만 허용" }));
    await screen.findByText("끝났어요.");
    const button = await screen.findByRole("button", { name: /새 글 \d/ });
    expect(top).toBe(0);
    fireEvent.click(button);
    expect(top).toBe(1000);
    expect(screen.queryByRole("button", { name: /새 글 \d/ })).not.toBeInTheDocument();
  });

  it("맨 아래를 보고 있으면 기다리는 카드가 있어도 새 글 · 다음 카드를 따라 맨 아래로 (편집기 채팅처럼)", async () => {
    let emit: (event: ClaudeEvent) => void = () => undefined;
    vi.spyOn(ipc, "onClaudeEvent").mockImplementation((handler) => {
      emit = handler;
      return Promise.resolve(() => undefined);
    });
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    const perm = (n: number) =>
      ({
        type: "permission_request",
        requestId: `p${n}`,
        toolUseId: `tp${n}`,
        worker: null,
        tool: "Bash",
        displayName: "Bash",
        description: `ping ${n}`,
        command: `ping ${n}`,
        path: null,
        cwd: "C:\\dev\\cat-album",
        input: { command: `ping ${n}` },
        alwaysRule: null,
      }) as ClaudeEvent;
    act(() => {
      emit({ type: "session_started", projectId: 1, projectDir: "C:\\dev\\cat-album", pid: 1, resumed: false, resumeSessionId: null, cliVersion: null, model: null, effort: null });
      emit(perm(1));
      emit(perm(2));
    });
    await screen.findByRole("article", { name: "권한 요청" });
    const log = screen.getByTestId("chat-log");
    let height = 1000;
    let top = 900;
    Object.defineProperty(log, "scrollHeight", { configurable: true, get: () => height });
    Object.defineProperty(log, "clientHeight", { configurable: true, get: () => 100 });
    Object.defineProperty(log, "scrollTop", { configurable: true, get: () => top, set: (value: number) => (top = value) });
    fireEvent.scroll(log);
    // 카드가 기다리는 동안 새 줄 — 카드 머리에 멈추지 않고 맨 아래로
    height = 1400;
    act(() => {
      emit({ type: "tool_use", toolUseId: "t9", tool: "Read", summary: "file9.md" });
    });
    await screen.findByText(/file9\.md/);
    expect(top).toBe(1400);
    // 첫 카드에 답하면 다음 카드가 그 자리에 — 끝 줄이 같아도 맨 아래로
    height = 1600;
    act(() => {
      emit({ type: "request_answered", requestId: "p1" } as ClaudeEvent);
    });
    await waitFor(() => expect(top).toBe(1600));
  });

  it("실시간 줄 — 실패한 도구는 글이 있으면 그대로 · 없으면 대시 없이, 알림 역할을 단다", async () => {
    let emit: (event: ClaudeEvent) => void = () => undefined;
    vi.spyOn(ipc, "onClaudeEvent").mockImplementation((handler) => {
      emit = handler;
      return Promise.resolve(() => undefined);
    });
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    act(() => {
      emit({ type: "session_started", projectId: 1, projectDir: "C:\\dev\\cat-album", pid: 1, resumed: false, resumeSessionId: null, cliVersion: null, model: null, effort: null });
      emit({ type: "tool_result", toolUseId: "a", isError: true, summary: "권한이 없어요" });
      emit({ type: "tool_result", toolUseId: "b", isError: true, summary: "" });
    });
    const withText = await screen.findByText("도구가 실패했어요 — 권한이 없어요");
    expect(withText.closest(".wc-toolerr")).toHaveAttribute("role", "status");
    const bare = screen.getByText("도구가 실패했어요");
    expect(bare.closest(".wc-toolerr")).toHaveAttribute("role", "status");
  });

  it("도구 사용이 이어지면 접는다 — 펼쳐서 볼 수 있다", async () => {
    // 가짜 세션은 정해진 대본만 돌리므로 이 시험은 이벤트를 직접 흘린다
    let emit: (event: ClaudeEvent) => void = () => undefined;
    vi.spyOn(ipc, "onClaudeEvent").mockImplementation((handler) => {
      emit = handler;
      return Promise.resolve(() => undefined);
    });
    await mount(1);
    await screen.findByText("요구사항을 쓰고 시작해요");
    act(() => {
      emit({ type: "session_started", projectId: 1, projectDir: "C:\\dev\\cat-album", pid: 1, resumed: false, resumeSessionId: null, cliVersion: null, model: null, effort: null });
      for (const n of [1, 2, 3, 4]) emit({ type: "tool_use", toolUseId: `t${n}`, tool: "Read", summary: `file${n}.md` });
    });
    const toggle = await screen.findByRole("button", { name: "도구 4개 사용" });
    expect(screen.queryByText("file1.md")).not.toBeInTheDocument();
    fireEvent.click(toggle);
    expect(screen.getByText("file1.md")).toBeInTheDocument();
    expect(screen.getByText("file4.md")).toBeInTheDocument();
    // 모델 · 수준을 못 받았으면(null) "기본"
    expect(screen.getByText("기본", { selector: ".wc-head__chip--mono" })).toBeInTheDocument();
  });
});

describe("폴더 설정 확인 (D-54)", () => {
  const trustDialog = () => screen.findByRole("dialog", { name: "이 폴더의 설정을 확인해 주세요" });

  it("확인이 필요한 폴더로 시작하면 확인 화면 — 저장소 맨 위 파일까지 보이고, 제목에 포커스", async () => {
    await mount(4);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    const dialog = await trustDialog();
    expect(within(dialog).getByRole("heading", { level: 2 })).toHaveFocus();
    expect(within(dialog).getByText(/Claude Code 가 시작할 때 따르는 설정이 있어요/)).toBeInTheDocument();
    expect(within(dialog).getByText(".claude/settings.json")).toBeInTheDocument();
    expect(within(dialog).getByText(".mcp.json")).toBeInTheDocument();
    expect(within(dialog).getByText(".claude/settings.local.json")).toBeInTheDocument();
    expect(within(dialog).getByText("프로젝트 밖 · 저장소 맨 위 (C:\\dev\\bakery)")).toBeInTheDocument();
    // 세션은 아직 시작하지 않았다
    expect(useSessionStore.getState().session).toBeNull();
  });

  it("「믿고 시작」 → 믿는다고 적고 다시 시작 — 말이 가고 세션이 돈다, 확인 화면은 닫히고 입력줄로 포커스", async () => {
    await mount(4);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    const dialog = await trustDialog();
    await within(dialog).findByText(".mcp.json");
    fireEvent.click(within(dialog).getByRole("button", { name: "믿고 시작" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    await waitFor(() => expect(useSessionStore.getState().session?.projectId).toBe(4));
    expect(await screen.findByText("안녕")).toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("「취소」 → 시작하지 않는다 — 오류 줄 없이, 쓴 글은 그대로, 포커스는 입력줄", async () => {
    await mount(4);
    await screen.findByText("요구사항을 쓰고 시작해요");
    input().focus();
    await say("안녕");
    const dialog = await trustDialog();
    fireEvent.click(within(dialog).getByRole("button", { name: "취소" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(useSessionStore.getState().session).toBeNull();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(input()).toHaveValue("안녕");
    expect(input()).toHaveFocus();
  });

  it("Esc 도 취소 — 시작 단추로 연 것은 그 단추로 돌아온다", async () => {
    fakeProjects.handlers.project_update({ id: 4, patch: { skill: "/desktop-app" } });
    await mount(4);
    const start = await screen.findByRole("button", { name: "/desktop-app requirements.md 로 시작" });
    start.focus();
    fireEvent.click(start);
    await trustDialog();
    fireEvent.keyDown(document, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(useSessionStore.getState().session).toBeNull();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    await waitFor(() => expect(screen.getByRole("button", { name: "/desktop-app requirements.md 로 시작" })).toHaveFocus());
  });

  it("보는 사이 폴더 설정이 바뀌면 — 바뀌었다는 띠와 함께 새 내용을 다시 읽는다 (아직 시작하지 않음)", async () => {
    await mount(4);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    const dialog = await trustDialog();
    await within(dialog).findByText(".mcp.json");
    fakeProjects.changeTrustedSettings();
    fireEvent.click(within(dialog).getByRole("button", { name: "믿고 시작" }));
    expect(await screen.findByText(/확인하는 사이 바뀌었어요/)).toBeInTheDocument();
    expect(useSessionStore.getState().session).toBeNull();
    // 새 내용을 믿으면 시작
    await waitFor(() => expect(within(screen.getByRole("dialog")).getByRole("button", { name: "믿고 시작" })).toBeEnabled());
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "믿고 시작" }));
    await waitFor(() => expect(useSessionStore.getState().session?.projectId).toBe(4));
  });

  it("내용을 읽지 못하면 확인 화면 없이 지금 오류 표시대로 한 줄", async () => {
    vi.spyOn(ipc, "projectTrustCheck").mockRejectedValue(new AppError("project_folder_missing", "x"));
    await mount(4);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    expect(await screen.findByRole("alert")).toHaveTextContent("프로젝트 폴더를 찾을 수 없어요.");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });

  it("믿는다고 적다가 다른 오류가 나면 확인 화면을 닫고 오류 한 줄", async () => {
    vi.spyOn(ipc, "projectTrustGrant").mockRejectedValue(new AppError("db_unavailable", "x"));
    fakeProjects.handlers.project_update({ id: 4, patch: { skill: "/desktop-app" } });
    await mount(4);
    fireEvent.click(await screen.findByRole("button", { name: "/desktop-app requirements.md 로 시작" }));
    const dialog = await trustDialog();
    await within(dialog).findByText(".mcp.json");
    fireEvent.click(within(dialog).getByRole("button", { name: "믿고 시작" }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
    expect(useSessionStore.getState().session).toBeNull();
  });

  it("이어 하기로 시작해도 같은 흐름", async () => {
    reset("full");
    await mount(4);
    await waitFor(() => expect(useSessionStore.getState().chats[4]?.load).toBe("ready"));
    await say("이어서");
    const dialog = await trustDialog();
    expect(within(dialog).getByText(".claude/settings.json")).toBeInTheDocument();
    await within(dialog).findByText(".mcp.json");
    fireEvent.click(within(dialog).getByRole("button", { name: "믿고 시작" }));
    await waitFor(() => expect(useSessionStore.getState().session?.projectId).toBe(4));
  });

  it("확인할 폴더 설정이 없으면(?trust=none) 확인 화면 없이 바로 시작", async () => {
    fakeProjects.reset({ trust: "none" });
    await mount(4);
    await screen.findByText("요구사항을 쓰고 시작해요");
    await say("안녕");
    await waitFor(() => expect(useSessionStore.getState().session?.projectId).toBe(4));
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});
