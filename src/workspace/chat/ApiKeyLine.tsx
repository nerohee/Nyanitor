// 입력줄 위의 한 줄 — 대화를 시작하기 전에 어느 키로 돌아 어디로 요금이 나가는지 알리고, 환경의 키는 빼거나 되돌릴 수 있게 한다 (D-60).
// 돌고 있는 세션은 바뀌지 않으므로 세션이 없을 때(또는 다른 세션을 끝내고 시작하려 할 때)만 둔다. 도는 중에는 대화 목록의 알림이 말한다.
// 말할 것이 없어도 `role="status"` 칸은 남겨 둔다 — 확인이 끝나 글이 채워질 때 화면 낭독기가 한 번 읽게.
import { useEffect, useRef, useState } from "react";
import { t } from "../../i18n/ko";
import type { ClaudeStatus } from "../../lib/ipc-types";
import { Icon } from "../../variants/shared/icons";
import { keyNoticeText, type KeyNotice } from "./apiKeyNotice";

interface Props {
  notice: KeyNotice | null;
  status: ClaudeStatus | null;
  /** 다시 확인하는 중 (단추를 누른 뒤) */
  checking: boolean;
  /** 글의 id — 입력칸 · 확인 창의 `aria-describedby` */
  textId: string;
  onSkip: (skip: boolean) => void;
  onRecheck: () => void;
  /** 누른 단추가 사라져 포커스를 둘 곳이 이 줄에 없다 */
  onFocusLost: () => void;
}

export function ApiKeyLine({ notice, status, checking, textId, onSkip, onRecheck, onFocusLost }: Props) {
  const box = useRef<HTMLDivElement>(null);
  const hadFocus = useRef(false);
  /** 확인하는 동안 글이 짧아져도 줄 높이가 출렁이지 않게 누를 때의 높이를 잡아 둔다 */
  const [held, setHeld] = useState(0);
  const toggle = notice !== null && status?.apiKeyPresent === true;
  const retry = notice?.kind === "unchecked";
  const skipped = status?.apiKeySkipped === true;

  useEffect(() => {
    if (!hadFocus.current || (document.activeElement && document.activeElement !== document.body)) return;
    hadFocus.current = false;
    const next = box.current?.querySelector("button");
    if (next) next.focus();
    else onFocusLost();
  });

  // 확인하는 중에도 `disabled` 로 끄지 않는다 — 포커스가 body 로 빠지지 않게
  const press = (run: () => void) => {
    if (checking) return;
    setHeld(box.current?.offsetHeight ?? 0);
    run();
  };

  return (
    <div
      ref={box}
      className={notice ? "wc-block wc-block--key" : "wc-keyslot"}
      data-skipped={notice ? skipped : undefined}
      style={checking && notice ? { minHeight: held } : undefined}
      onFocus={() => {
        hadFocus.current = true;
      }}
      onBlur={() => {
        hadFocus.current = false;
      }}
    >
      <p id={textId} className="wc-block__text" role="status">
        {notice && (
          <>
            <Icon name="key" size={16} />
            {checking ? t("ws.chat.checking") : keyNoticeText(notice)}
          </>
        )}
      </p>
      {(toggle || retry) && (
        <div className="wc-block__actions">
          {toggle && (
            <button key="toggle" type="button" className="ws-btn" aria-disabled={checking} onClick={() => press(() => onSkip(!skipped))}>
              {t(skipped ? "ws.chat.key.use" : "ws.chat.key.skip")}
            </button>
          )}
          {retry && (
            <button key="retry" type="button" className="ws-btn" aria-disabled={checking} onClick={() => press(onRecheck)}>
              {t("ws.chat.recheck")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
