import type { ReactNode } from "react";

export const Pane = ({ title, children }: { title: string; children: ReactNode }) => (
  <section aria-label={title} className="min-w-0 space-y-1">
    <h3 className="text-[11px] font-semibold uppercase tracking-[0.05em] text-muted">{title}</h3>
    {children}
  </section>
);
export const MessageText = ({ text }: { text: string }) => <p dir="auto" className="whitespace-pre-wrap [overflow-wrap:anywhere] text-[13px] leading-relaxed">{text}</p>;
export const WordingPanes = ({ original, rewritten }: { original: string; rewritten: ReactNode }) => (
  <div className="grid gap-3 @4xl:grid-cols-2"><Pane title="Original"><MessageText text={original} /></Pane><Pane title="Rewritten">{rewritten}</Pane></div>
);
