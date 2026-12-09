import { lazy, memo, Suspense } from "react";

const AnswerTextBody = lazy(() => import("./AnswerTextBody"));

export const AnswerText = memo(function AnswerText({ text }: { text: string }) {
  return (
    <Suspense fallback={<div className="answer-text whitespace-pre-wrap">{text}</div>}>
      <AnswerTextBody text={text} />
    </Suspense>
  );
});
