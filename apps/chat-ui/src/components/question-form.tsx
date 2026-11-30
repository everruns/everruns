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
};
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
