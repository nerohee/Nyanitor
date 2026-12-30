// 시작 전 한 줄에 무엇을 말할지 (D-60) — 어디로 요금이 나가는지는 `apiKeyUse` · `otherBilling` 으로 정한다. 화면과 따로 시험한다.
import { t, tf } from "../../i18n/ko";
import type { ClaudeReady } from "./useChatEnv";

export type KeyNotice = { kind: "billing"; names: string } | { kind: "env" | "settingsSkipped" | "settings" | "helper" | "other" | "skipped" | "unchecked" };

/** 위에서부터 맞는 첫 줄 하나. 말할 것이 없거나 아직 확인 중이거나 Claude 를 못 찾았으면 `null` */
export function keyNotice(ready: ClaudeReady): KeyNotice | null {
  if (ready.state === "loading") return null;
  if (ready.state === "unknown") return { kind: "unchecked" };
  const { found, loggedIn, apiKeyUse, apiKeyPresent, apiKeySkipped, otherBilling } = ready.status;
  if (!found) return null;
  // 이 설정들은 `ANTHROPIC_API_KEY` 보다 먼저 쓰여서, 있으면 키 · 로그인 이야기가 둘 다 틀린다
  if (otherBilling.length > 0) return { kind: "billing", names: otherBilling.join(", ") };
  if (apiKeyUse === "settings") return { kind: apiKeyPresent && apiKeySkipped ? "settingsSkipped" : "settings" };
  if (apiKeyUse !== "none") return { kind: apiKeyUse };
  if (loggedIn === null) return { kind: "unchecked" };
  return apiKeyPresent && apiKeySkipped ? { kind: "skipped" } : null;
}

export function keyNoticeText(notice: KeyNotice): string {
  switch (notice.kind) {
    case "billing":
      return tf("ws.chat.key.billing", { names: notice.names });
    case "env":
      return t("ws.chat.key.used");
    default:
      return t(`ws.chat.key.${notice.kind}`);
  }
}
