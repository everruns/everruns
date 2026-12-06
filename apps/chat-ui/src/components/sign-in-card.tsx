"use client";
import { usePresentation } from "../presentation/provider";
import { apiPath } from "./api-path";

/** A sign-in the latest turn stopped on (`subject: user` is this person's own). */
export type SignInNeeded = { server: string; subject: "agent" | "user"; provider: string };

/**
 * Start setup of the person's own account for a server the agent acts as them
 * on. The popup opens before the request, so a popup blocker sees a click.
 */
export async function connectAccount(provider: string) {
  const popup = window.open("", "_blank", "popup,width=520,height=720");
  try {
    const response = await fetch(
      apiPath(`virtual-users/me/connections/${encodeURIComponent(provider)}/authorize`),
      {
        method: "POST",
        headers: { "Content-Type": "application/json", "Idempotency-Key": crypto.randomUUID() },
        body: JSON.stringify({ popup: true }),
        cache: "no-store",
      },
    );
    if (response.status === 401) throw new Error("Sign in to continue");
    if (!response.ok) throw new Error("The request could not be completed");
    const { authorization_url } = (await response.json()) as { authorization_url: string };
    if (popup) popup.location.href = authorization_url;
    else window.location.assign(authorization_url);
  } catch (error) {
    popup?.close();
    throw error;
  }
}

/**
 * A published chat cannot pause on the console's Connect card, so it shows
 * the step under the reply: Connect for the person's own account, or who to
 * ask for the agent's own login. Consumers never get console links.
 */
export function SignInCard({
  need,
  onConnect,
  onRetry,
}: {
  need: SignInNeeded;
  onConnect: () => void;
  onRetry: (text: string) => void;
}) {
  const { t } = usePresentation();
  return (
    <section className="request" role="status">
      {need.subject === "user" ? (
        <>
          <strong>{t("Connect your {server} account", { server: need.server })}</strong>
          <p>
            {t("The agent needs your own {server} account to continue.", { server: need.server })}
          </p>
          <button onClick={onConnect}>{t("Connect")}</button>{" "}
          <button
            onClick={() =>
              onRetry(t("I connected {server}. Please try again.", { server: need.server }))
            }
          >
            {t("Try again")}
          </button>
        </>
      ) : (
        <>
          <strong>{t("{server} needs to be signed in again", { server: need.server })}</strong>
          <p>{t("Ask whoever runs this chat to sign it in again, then try again.")}</p>
        </>
      )}
    </section>
  );
}
