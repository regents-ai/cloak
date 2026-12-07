import { useState, type ReactNode } from "react";
import { ChevronRight, CircleAlert, CircleStop, Hammer, LoaderCircle, RotateCw } from "lucide-react";
import { DOOR_ROUTE_META, type AgentStep } from "../types/cloak";
import type { ChatMessage, PendingTurn } from "../lib/chatHistory";
import { AnswerText } from "./AnswerText";
import { Elapsed } from "./ChatTurnDetails";
import { MessageText, Pane as WordingPane, WordingPanes } from "./WordingPanes";

type TaskEnd = NonNullable<ChatMessage["end"]>;

const STEP_LABELS: Record<string, string> = { bash: "Ran", read: "Read", edit: "Edited", write: "Wrote" };
const stepLabel = (tool: string) => STEP_LABELS[tool] ?? (tool.charAt(0).toUpperCase() + tool.slice(1));

export function taskEndTitle(end: TaskEnd): string {
  return ({ stopped: "Stopped", cloakStopped: "Cloak stopped", unreachable: "No connection", failed: "Not finished" })[end.kind];
}

function taskEndWords(end: TaskEnd): string | null {
  if (end.kind === "stopped") return null;
  if (end.kind === "cloakStopped") return "Cloak was paused or stopped, so the task ended.";
  if (end.kind === "unreachable") return "The agent couldn't reach Cloak.";
  return end.kind === "failed" && end.sentence ? end.sentence : "The agent stopped before it finished.";
}

function Pane({ title, accessory, children }: { title: string; accessory?: ReactNode; children: ReactNode }) {
  return (
    <section aria-label={title} className="space-y-1">
      <div className="flex h-6 items-center justify-between gap-2">
        <h3 className="text-[11px] font-medium text-muted">{title}</h3>
        {accessory}
      </div>
      <div className="rounded-[7px] bg-subtle border border-hairline px-3 py-2">{children}</div>
    </section>
  );
}

function StepList({ steps }: { steps: AgentStep[] }) {
  return (
    <ol aria-label="Steps" className="space-y-1">
      {steps.map((step, i) => (
        <li key={i} className="flex min-w-0 items-baseline gap-2 text-[12.5px]">
          <span className="shrink-0 font-medium">{stepLabel(step.tool)}</span>
          {step.detail !== null && (
            <span className="font-mono-cloak min-w-0 truncate text-[11.5px] text-sec" title={step.detail}>{step.detail}</span>
          )}
        </li>
      ))}
    </ol>
  );
}

/** One task for the agent: original/rewritten wording, steps, answer, and stop/run-again controls. */
export function TaskCard({
  task, reply, running, newest, block, busy, answerTools, onStop, onRunAgain,
}: {
  task: ChatMessage; reply: ChatMessage | null; running: PendingTurn | null; newest: boolean;
  block: string | null; busy: boolean; answerTools?: ReactNode; onStop: () => void; onRunAgain: () => void;
}) {
  const [showingSteps, setShowingSteps] = useState(false);
  const steps = running?.steps ?? reply?.steps ?? [];
  const reworded = running?.reworded ?? reply?.reworded;
  const answer = reply !== null && reply.text.trim() !== "" ? reply.text : null;
  const end = reply?.end;
  const endWords = end ? taskEndWords(end) : null;

  return (
    <article aria-label="Task" aria-busy={running !== null || undefined} className="rounded-[9px] bg-card border border-hairline p-3.5 space-y-2.5">
      <div className="flex min-w-0 items-center gap-1.5 text-[11.5px] font-semibold">
        <Hammer aria-hidden="true" className="h-3.5 w-3.5 shrink-0 text-muted" />
        <span className="truncate">Agent · {DOOR_ROUTE_META[task.route].label} · {task.model}</span>
      </div>

      {reworded !== undefined || running ? (
        <WordingPanes original={task.text} rewritten={
          reworded !== undefined ? <MessageText text={reworded} /> : (
            <p className="flex items-center gap-2 text-[13px] leading-relaxed text-sec">
              <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />Rewriting
            </p>
          )
        } />
      ) : <WordingPane title="Original"><MessageText text={task.text} /></WordingPane>}

      {steps.length > 0 && (running ? (
        <Pane title="Steps"><StepList steps={steps.slice(-5)} /></Pane>
      ) : (
        <div className="space-y-1">
          <button type="button" aria-expanded={showingSteps} onClick={() => setShowingSteps((s) => !s)}
            className="-mx-1 inline-flex h-6 items-center gap-1.5 rounded-[6px] px-1 text-[12.5px] font-semibold cursor-pointer transition-colors duration-150 hover:bg-hover">
            <ChevronRight aria-hidden="true" className={`h-3.5 w-3.5 text-sec transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform ${showingSteps ? "rotate-90" : ""}`} />
            {steps.length === 1 ? "1 step" : `${steps.length} steps`}
          </button>
          {showingSteps && <div className="rounded-[7px] bg-subtle border border-hairline px-3 py-2"><StepList steps={steps} /></div>}
        </div>
      ))}

      {answer !== null && <Pane title="Answer" accessory={answerTools}><AnswerText text={answer} /></Pane>}

      {running === null && answer === null && (end ? (
        <div className="flex items-start gap-2.5 text-[12.5px]">
          <CircleAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0 text-warn" />
          <div className="min-w-0 space-y-0.5">
            <p className="font-medium">{taskEndTitle(end)}</p>
            {endWords !== null && <p className="text-sec">{endWords}</p>}
          </div>
        </div>
      ) : <p className="text-[12.5px] text-sec">Not finished</p>)}

      {running ? (
        <div className="flex h-8 items-center gap-2 text-[12.5px] text-sec">
          <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
          <span role="status">Working</span>
          <Elapsed since={running.started} />
          <button type="button" onClick={onStop} className="cloak-btn-secondary ml-auto inline-flex items-center gap-1.5">
            <CircleStop aria-hidden="true" className="h-3.5 w-3.5" />Stop
          </button>
        </div>
      ) : newest && answer === null && (
        <div className="flex h-8 items-center justify-end gap-3">
          {block !== null && <span className="truncate text-[12px] text-sec">{block}</span>}
          <button type="button" disabled={block !== null || busy} onClick={onRunAgain} className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5">
            <RotateCw aria-hidden="true" className="h-3.5 w-3.5" />Run Again
          </button>
        </div>
      )}
    </article>
  );
}
