// 환경에 `ANTHROPIC_API_KEY` 가 있을 때 입력줄 위의 한 줄 (D-60) — 기본은 키를 그대로 넘기므로, 대화를 시작하기 전에 어디로 요금이 나가는지 알리고 바꿀 수 있게 한다.
// 돌고 있는 세션은 바뀌지 않으므로 세션이 없을 때만 보인다 (도는 중에는 대화 목록의 "API 키로 돌고 있어요" 알림이 말한다).
import { useState } from "react";
import { t } from "../../i18n/ko";
import type { ClaudeStatus } from "../../lib/ipc-types";
import { Icon } from "../../variants/shared/icons";

export function ApiKeyLine({ status, onSkip }: { status: ClaudeStatus; onSkip: (skip: boolean) => Promise<void> }) {
  const [saving, setSaving] = useState(false);
  const skipped = status.apiKeySkipped;
  return (
    <div className="wc-block wc-block--key" data-skipped={skipped}>
      <p className="wc-block__text" role="status">
        <Icon name="key" size={16} />
        {t(skipped ? "ws.chat.key.skipped" : "ws.chat.key.used")}
      </p>
      <div className="wc-block__actions">
        {/* 저장 중에도 `disabled` 로 끄지 않는다 — 포커스가 body 로 빠지지 않게 */}
        <button
          type="button"
          className="ws-btn"
          aria-disabled={saving}
          onClick={() => {
            if (saving) return;
            setSaving(true);
            void onSkip(!skipped).finally(() => setSaving(false));
          }}
        >
          {t(skipped ? "ws.chat.key.use" : "ws.chat.key.skip")}
        </button>
      </div>
    </div>
  );
}
