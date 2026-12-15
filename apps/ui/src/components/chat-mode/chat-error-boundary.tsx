"use client";

// Chat renders in the shared (main) layout, beside a page and in full screen
// alike, so without its own boundary a render error in any conversation
// escapes to the app's top-level error page and takes the whole console down
// (the "500" seen on 2026-12-05). This boundary keeps the failure inside the
// Chat column, sends it to the server log, and resets when another chat opens.

import { Component, type ErrorInfo, type ReactNode } from "react";
import { AlertTriangle } from "lucide-react";
import { Button } from "@/components/ui/button";
import { reportClientError } from "@/lib/api/client-errors";
import { useUiTranslations } from "@/providers/locale-provider";

function ChatCrashed({ onRetry }: { onRetry: () => void }) {
  const ui = useUiTranslations();
  return (
    <div
      role="alert"
      className="flex h-full flex-col items-center justify-center gap-3 p-6 text-center"
    >
      <AlertTriangle aria-hidden="true" className="size-5 text-destructive" />
      <p className="text-sm font-medium">{ui("This chat couldn't be shown")}</p>
      <p className="max-w-xs text-sm text-muted-foreground">
        {ui("The rest of the page still works. Nothing in the chat was lost.")}
      </p>
      <Button size="sm" variant="outline" onClick={onRetry}>
        {ui("Try again")}
      </Button>
    </div>
  );
}

interface Props {
  /** A new value (another chat or thread) clears a caught error. */
  resetKey?: string;
  children: ReactNode;
}

interface State {
  failed: boolean;
  resetKey?: string;
}

export class ChatErrorBoundary extends Component<Props, State> {
  state: State = { failed: false, resetKey: this.props.resetKey };

  static getDerivedStateFromError(): Partial<State> {
    return { failed: true };
  }

  static getDerivedStateFromProps(props: Props, state: State): Partial<State> | null {
    return props.resetKey === state.resetKey ? null : { failed: false, resetKey: props.resetKey };
  }

  componentDidCatch(error: Error, info: ErrorInfo) {
    console.error("Chat render error:", error);
    reportClientError(error, { boundary: "chat", componentStack: info.componentStack });
  }

  render() {
    return this.state.failed ? (
      <ChatCrashed onRetry={() => this.setState({ failed: false })} />
    ) : (
      this.props.children
    );
  }
}
