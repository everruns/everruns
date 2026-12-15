"use client";
import { api, type Session } from "./chat-api";
import { QuestionForm, SecretQuestionForm } from "./question-form";
import { SignInCard, connectAccount } from "./sign-in-card";
import { usePresentation } from "../presentation/provider";

export function ChatRequests({
  session,
  selected,
  online,
  fail,
  send,
}: {
  session: Session | null;
  selected: string | null;
  online: boolean;
  fail: (error: unknown) => void;
  send: (text: string) => Promise<void>;
}) {
  const { t } = usePresentation();
  return (
    <>
      {session?.pending_approvals?.map((approval) => (
        <section className="request" key={approval.tool_call_id}>
          <strong>
            {approval.answerable
              ? t("Approve {name}?", { name: approval.tool_name ?? "" })
              : t("Waiting for operator approval")}
          </strong>
          {approval.answerable && (
            <>
              <pre>{JSON.stringify(approval.arguments, null, 2)}</pre>
              <button
                disabled={!online}
                onClick={() =>
                  api(`sessions/${selected}/tool-approvals`, "POST", {
                    decisions: [
                      {
                        tool_call_id: approval.tool_call_id,
                        decision: "allow",
                      },
                    ],
                  }).catch(fail)
                }
              >
                {t("Allow once")}
              </button>
              <button
                disabled={!online}
                onClick={() =>
                  api(`sessions/${selected}/tool-approvals`, "POST", {
                    decisions: [
                      {
                        tool_call_id: approval.tool_call_id,
                        decision: "reject",
                      },
                    ],
                  }).catch(fail)
                }
              >
                {t("Reject")}
              </button>
            </>
          )}
        </section>
      ))}
      <fieldset className="connection-actions" disabled={!online}>
        {session?.pending_questions?.map((request) =>
          request.questions.length === 1 && request.questions[0].kind === "secret" ? (
            <SecretQuestionForm
              key={request.tool_call_id}
              question={request.questions[0]}
              onSave={(value) =>
                api(`sessions/${selected}/secret-answer`, "POST", {
                  tool_call_id: request.tool_call_id,
                  question_id: request.questions[0].id,
                  value,
                })
                  .then(() => {})
                  .catch(fail)
              }
              onDecline={() =>
                api(`sessions/${selected}/question-answers`, "POST", {
                  tool_call_id: request.tool_call_id,
                  status: "declined",
                  answers: [],
                })
                  .then(() => {})
                  .catch(fail)
              }
            />
          ) : (
            <QuestionForm
              key={request.tool_call_id}
              questions={request.questions}
              onSubmit={(answers) =>
                api(`sessions/${selected}/question-answers`, "POST", {
                  tool_call_id: request.tool_call_id,
                  status: "answered",
                  answers,
                })
                  .then(() => {})
                  .catch(fail)
              }
            />
          ),
        )}
        {session?.sign_in_needed?.map((need) => (
          <SignInCard
            key={`sign-in:${need.server}`}
            need={need}
            onConnect={() => connectAccount(need.provider).catch(fail)}
            onRetry={(text) => send(text)}
          />
        ))}
      </fieldset>
    </>
  );
}
