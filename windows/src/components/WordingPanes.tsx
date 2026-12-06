import type { ReactNode } from "react";

/** One wording of a message, under its title (`Pane`, `ChatView.swift:1134`). */
export function Pane({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section aria-label={title} className="min-w-0 space-y-1">
      <h3 className="text-[11px] font-semibold uppercase tracking-[0.05em]" style={{ color: "var(--text-muted)" }}>
        {title}
      </h3>
      {children}
    </section>
  );
}

export function MessageText({ text }: { text: string }) {
  return <p className="whitespace-pre-wrap text-[13px] leading-relaxed">{text}</p>;
}

/** A message as written and as reworded on this PC, side by side (`TurnCard`, `ChatView.swift:1134`). */
export function WordingPanes({ original, rewritten }: { original: string; rewritten: ReactNode }) {
  return (
    <div className="grid gap-3 @4xl:grid-cols-2">
      <Pane title="Original">
        <MessageText text={original} />
      </Pane>
      <Pane title="Rewritten">{rewritten}</Pane>
    </div>
  );
}
