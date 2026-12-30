// 채팅이 읽는 바깥 상태 — Claude 준비 (`claudeDiscover`) · 입력줄의 스킬 목록 (`skillsList`).
import { useCallback, useEffect, useState } from "react";
import { ipc } from "../../lib/ipc";
import type { ClaudeStatus, SkillInfo, SkillsState } from "../../lib/ipc-types";

export type ClaudeReady = { state: "loading" } | { state: "unknown" } | { state: "ready"; status: ClaudeStatus };

/** Claude 가 있고 로그인돼 있는가. 확인을 못 했거나(오류) 로그인 여부를 모르면(`null`) 막지 않는다 — 보내 보면 알 수 있다.
 *  `checking` 인 동안(처음 확인 · 다시 확인 · 키 바꾸기)은 새 세션을 시작하지 않는다 */
export function useClaudeReady(): {
  ready: ClaudeReady;
  checking: boolean;
  /** 처음부터 다시 확인 */
  recheck: () => void;
  /** 지금 상태를 둔 채 다시 확인 (누른 단추가 남게) */
  recheckInPlace: () => void;
  skipApiKey: (skip: boolean) => Promise<void>;
} {
  const [ready, setReady] = useState<ClaudeReady>({ state: "loading" });
  const [round, setRound] = useState(0);
  const [busy, setBusy] = useState(false);
  useEffect(() => {
    let alive = true;
    const settle = (next: ClaudeReady) => {
      if (!alive) return;
      setReady(next);
      setBusy(false);
    };
    ipc.claudeDiscover().then(
      (status) => settle({ state: "ready", status }),
      () => settle({ state: "unknown" }),
    );
    return () => {
      alive = false;
    };
  }, [round]);
  const recheck = useCallback(() => {
    setReady({ state: "loading" });
    setRound((n) => n + 1);
  }, []);
  const recheckInPlace = useCallback(() => {
    setBusy(true);
    setRound((n) => n + 1);
  }, []);
  /** API 키를 뺄지 고르고 다시 확인한 상태로 바꾼다 (D-60). 실패하면 상태를 둔 채 던진다 */
  const skipApiKey = useCallback(async (skip: boolean) => {
    setBusy(true);
    try {
      const status = await ipc.claudeApiKeySkip(skip);
      setReady({ state: "ready", status });
    } finally {
      setBusy(false);
    }
  }, []);
  return { ready, checking: busy || ready.state === "loading", recheck, recheckInPlace, skipApiKey };
}

/** `active` 가 `ms` 넘게 이어질 때만 참 — 금방 끝나는 확인의 표시가 번쩍이지 않게 */
export function useLate(active: boolean, ms: number): boolean {
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!active) return;
    const id = setTimeout(() => setLate(true), ms);
    return () => {
      clearTimeout(id);
      setLate(false);
    };
  }, [active, ms]);
  return active && late;
}

export type SkillChoicesState = { state: "loading" } | { state: "failed" } | { state: "ready"; list: SkillsState; skills: SkillInfo[] };

/** 입력줄에서 고를 스킬 — 사용자가 부를 수 있는 것만 (깨진 것 · `user-invocable: false` 는 뺀다) */
export function useSkillList(): SkillChoicesState {
  const [found, setFound] = useState<SkillChoicesState>({ state: "loading" });
  useEffect(() => {
    let alive = true;
    ipc.skillsList().then(
      (list) => {
        if (!alive) return;
        const skills: SkillInfo[] = [];
        for (const entry of list.skills) if (entry.state === "ok" && entry.userInvocable) skills.push(entry);
        setFound({ state: "ready", list: list.state, skills });
      },
      () => {
        if (alive) setFound({ state: "failed" });
      },
    );
    return () => {
      alive = false;
    };
  }, []);
  return found;
}
