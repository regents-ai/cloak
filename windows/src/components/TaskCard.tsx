import { useState, type ReactNode } from "react";
import { ChevronRight, CircleAlert, CircleStop, Hammer, LoaderCircle, RotateCw } from "lucide-react";
import { DOOR_ROUTE_META, type AgentStep } from "../types/cloak";
import type { ChatMessage, PendingTurn } from "../lib/chatHistory";
import { plural } from "../lib/ipc";
import { AnswerText } from "./AnswerText";
import { Elapsed } from "./ChatTurnDetails";
import { ShowMoreFooter } from "./primitives";
import { MessageText, Pane as WordingPane, WordingPanes } from "./WordingPanes";

type TaskEnd = NonNullable<ChatMessage["end"]>;
const STEP_LABELS: Record<string, string> = { bash: "Ran", read: "Read", edit: "Edited", write: "Wrote" };
const END_COPY: Record<TaskEnd["kind"], [string, string | null]> = {
  stopped: ["Stopped", null], cloakStopped: ["Cloak stopped", "Cloak was paused or stopped, so the task ended."],
  unreachable: ["No connection", "The agent couldn't reach Cloak."], failed: ["Not finished", "The agent stopped before it finished."],
};
export const taskEndTitle = (end: TaskEnd) => END_COPY[end.kind][0];

const Pane = ({ title, accessory, children }: { title: string; accessory?: ReactNode; children: ReactNode }) => (
  <section aria-label={title} className="space-y-1"><div className="flex min-h-6 items-center justify-between gap-2"><h3 className="text-[11px] font-medium text-muted">{title}</h3>{accessory}</div><div className="rounded-[7px] bg-subtle border border-hairline px-3 py-2">{children}</div></section>
);
function StepList({ steps, paginate = false }: { steps: AgentStep[]; paginate?: boolean }) {
  const [limit, setLimit] = useState(50);
  const shown = paginate ? steps.slice(0, limit) : steps;
  return (
    <>
      <ol aria-label="Steps" className="space-y-1">{shown.map((s, i) => <li key={i} className="flex min-w-0 items-baseline gap-2 text-[12.5px]"><span className="shrink-0 font-medium">{STEP_LABELS[s.tool] ?? (s.tool.charAt(0).toUpperCase() + s.tool.slice(1))}</span>{s.detail !== null && <span className="font-mono-cloak min-w-0 truncate text-[11.5px] text-sec" title={s.detail}>{s.detail}</span>}</li>)}</ol>
      {paginate && <ShowMoreFooter shown={shown.length} total={steps.length} onMore={() => setLimit((n) => n + 50)} />}
    </>
  );
}

export function TaskCard({ task, reply, running, newest, block, busy, answerTools, onStop, onRunAgain }: {
  task: ChatMessage; reply: ChatMessage | null; running: PendingTurn | null; newest: boolean; block: string | null; busy: boolean; answerTools?: ReactNode; onStop: () => void; onRunAgain: () => void;
}) {
  const [showingSteps, setShowingSteps] = useState(false), steps = running?.steps ?? reply?.steps ?? [], reworded = running?.reworded ?? reply?.reworded;
  const answer = reply && reply.text.trim() ? reply.text : null, end = reply?.end, endWords = end ? (end.kind === "failed" && end.sentence ? end.sentence : END_COPY[end.kind][1]) : null;
  const headerLabel = `Agent · ${DOOR_ROUTE_META[task.route].label} · ${task.model}`;
  return (
    <article aria-label="Task" aria-busy={running !== null || undefined} className="rounded-[9px] bg-card border border-hairline p-3.5 space-y-2.5">
      <div className="flex min-w-0 items-center gap-1.5 text-[11.5px] font-semibold"><Hammer aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" /><span className="truncate" title={headerLabel}>{headerLabel}</span></div>
      {reworded !== undefined || running ? <WordingPanes original={task.text} rewritten={reworded !== undefined ? <MessageText text={reworded} /> : <p className="flex items-center gap-2 text-[13px] leading-relaxed text-sec"><LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />Rewriting</p>} /> : <WordingPane title="Original"><MessageText text={task.text} /></WordingPane>}
      {steps.length > 0 && (running ? <Pane title="Steps"><StepList steps={steps.slice(-5)} /></Pane> : (
        <div className="space-y-1">
          <button type="button" aria-expanded={showingSteps} onClick={() => setShowingSteps((s) => !s)} className="-mx-1 inline-flex min-h-6 items-center gap-1.5 rounded-[6px] px-1 text-[12.5px] font-semibold cursor-pointer transition-colors duration-150 hover:bg-hover"><ChevronRight aria-hidden="true" className={`h-3.5 w-3.5 text-sec transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform ${showingSteps ? "rotate-90" : ""}`} />{plural(steps.length, "step", "steps")}</button>
          {showingSteps && <div className="rounded-[7px] bg-subtle border border-hairline px-3 py-2"><StepList steps={steps} paginate /></div>}
        </div>
      ))}
      {answer !== null && <Pane title="Answer" accessory={answerTools}><AnswerText text={answer} /></Pane>}
      {!running && !answer && (end ? <div className="flex items-start gap-2.5 text-[12.5px]"><CircleAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" /><div className="min-w-0 space-y-0.5"><p className="font-medium">{taskEndTitle(end)}</p>{endWords && <p className="text-sec [overflow-wrap:anywhere]">{endWords}</p>}</div></div> : <p className="text-[12.5px] text-sec">Not finished</p>)}
      {running ? <div className="flex min-h-8 flex-wrap items-center gap-2 text-[12.5px] text-sec"><LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" /><span role="status">Working</span><Elapsed since={running.started} /><button type="button" onClick={onStop} className="cloak-btn-secondary ml-auto inline-flex items-center gap-1.5"><CircleStop aria-hidden="true" className="h-3.5 w-3.5" />Stop</button></div>
        : newest && !answer && <div className="flex min-h-8 flex-wrap items-center justify-end gap-3">{block && <span className="min-w-0 truncate text-[12px] text-sec" title={block}>{block}</span>}<button type="button" disabled={block !== null || busy} onClick={onRunAgain} className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5"><RotateCw aria-hidden="true" className="h-3.5 w-3.5" />Run Again</button></div>}
    </article>
  );
}
