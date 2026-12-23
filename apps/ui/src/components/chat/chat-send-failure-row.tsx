"use client";

import { RefreshCw } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useLocale, useUiTranslations } from "@/providers/locale-provider";
import type { PendingSend } from "@/lib/chat-turn-state";

export function ChatSendFailureRow({
  send,
  onRetrySend,
  onDiscardSend,
}: {
  send: PendingSend;
  onRetrySend?: (clientId: string) => void;
  onDiscardSend?: (clientId: string) => void;
}) {
  const { t } = useLocale();
  const ui = useUiTranslations();
  return (
    <div
      role="alert"
      className="flex min-w-0 flex-col items-end gap-1 text-sm text-destructive"
      data-testid="turn-not-delivered"
    >
      <div className="flex flex-wrap items-center justify-end gap-2">
        <span>
          {send.retryExpired
            ? ui("Retry window expired. Review this conversation before sending again.")
            : send.failureKind === "unconfirmed"
              ? t("turn_delivery_unconfirmed")
              : t("turn_not_delivered")}
        </span>
        {onRetrySend && !send.retryExpired && (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="h-7 px-2"
            onClick={() => onRetrySend(send.clientId)}
          >
            <RefreshCw className="mr-1 h-3.5 w-3.5" />
            {t("turn_retry_send")}
          </Button>
        )}
        {onDiscardSend && (
          <Button
            type="button"
            variant="ghost"
            size="sm"
            className="h-7 px-2"
            onClick={() => onDiscardSend(send.clientId)}
          >
            {ui("Discard")}
          </Button>
        )}
      </div>
      {!send.retryExpired && (send.error || send.failureKind === "unconfirmed") && (
        <p className="max-w-full break-words text-right text-xs text-destructive/80">
          {send.error ?? t("turn_delivery_unconfirmed_detail")}
          {send.requestId && (
            <span className="block">
              {t("turn_send_request_id")} {send.requestId}
            </span>
          )}
        </p>
      )}
    </div>
  );
}
