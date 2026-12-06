"use client";
import { useState } from "react";
import { usePresentation } from "../presentation/provider";

export type Question = {
  id: string;
  question: string;
  options?: Array<{ label: string; description?: string }>;
  multi_select?: boolean;
  kind?: string;
  allow_other?: boolean;
  /** On a `secret` question: what the credential will be used for. */
  purpose?: string;
};
/**
 * A `secret` question asks the person for a credential. It is typed into a
 * password field and sent to its own route, which stores it in the session's
 * encrypted secret store; the agent only ever sees the stored name. It is
 * never sent as an ordinary answer, which would put the value in the
 * transcript. ask_user keeps a secret question alone in its call.
 */
export function SecretQuestionForm({
  question,
  onSave,
  onDecline,
}: {
  question: Question;
  onSave: (value: string) => Promise<void>;
  onDecline: () => Promise<void>;
}) {
  const { t } = usePresentation();
  const [value, setValue] = useState("");
  const [sending, setSending] = useState(false);
  const run = async (action: () => Promise<void>) => {
    setSending(true);
    try {
      await action();
      setValue("");
    } finally {
      setSending(false);
    }
  };
  return (
    <form
      className="request"
      onSubmit={(event) => {
        event.preventDefault();
        if (value) void run(() => onSave(value));
      }}
    >
      <fieldset>
        <legend>{question.question}</legend>
        {question.purpose && <small>{question.purpose}</small>}
        <input
          type="password"
          autoComplete="off"
          spellCheck={false}
          aria-label={t("Secret: {question}", { question: question.question })}
          placeholder={t("Paste the value…")}
          value={value}
          onChange={(event) => setValue(event.target.value)}
        />
        <small>{t("Stored encrypted for this chat. The agent never sees the value.")}</small>
      </fieldset>
      <button disabled={sending || !value}>{t("Save")}</button>{" "}
      <button type="button" disabled={sending} onClick={() => void run(onDecline)}>
        {t("Decline")}
      </button>
    </form>
  );
}

export function QuestionForm({
  questions,
  onSubmit,
}: {
  questions: Question[];
  onSubmit: (
    answers: Array<{
      id: string;
      selected: string[];
      other_text: string | null;
    }>,
  ) => Promise<void>;
}) {
  const { t } = usePresentation();
  const [answers, setAnswers] = useState<
    Record<string, { selected: string[]; other_text: string }>
  >({});
  const [sending, setSending] = useState(false);
  return (
    <form
      className="request"
      onSubmit={async (event) => {
        event.preventDefault();
        setSending(true);
        try {
          await onSubmit(
            questions.map((q) => ({
              id: q.id,
              selected: answers[q.id]?.selected ?? [],
              other_text: answers[q.id]?.other_text || null,
            })),
          );
        } finally {
          setSending(false);
        }
      }}
    >
      {questions.map((question) => {
        const answer = answers[question.id] ?? { selected: [], other_text: "" };
        return (
          <fieldset key={question.id}>
            <legend>{question.question}</legend>
            {question.options?.map((option) => (
              <label className="question-option" key={option.label}>
                <input
                  type={question.multi_select ? "checkbox" : "radio"}
                  name={question.id}
                  checked={answer.selected.includes(option.label)}
                  onChange={() =>
                    setAnswers((old) => ({
                      ...old,
                      [question.id]: {
                        ...answer,
                        selected: question.multi_select
                          ? answer.selected.includes(option.label)
                            ? answer.selected.filter((v) => v !== option.label)
                            : [...answer.selected, option.label]
                          : [option.label],
                      },
                    }))
                  }
                />
                <span>
                  {option.label}
                  {option.description && <small>{option.description}</small>}
                </span>
              </label>
            ))}
            {(!question.options?.length || question.allow_other) && (
              <input
                aria-label={t("Answer: {question}", { question: question.question })}
                placeholder={question.options?.length ? t("Another answer…") : t("Your answer…")}
                value={answer.other_text}
                onChange={(event) =>
                  setAnswers((old) => ({
                    ...old,
                    [question.id]: {
                      ...answer,
                      other_text: event.target.value,
                    },
                  }))
                }
              />
            )}
          </fieldset>
        );
      })}
      <button disabled={sending}>{t("Continue")}</button>
    </form>
  );
}
