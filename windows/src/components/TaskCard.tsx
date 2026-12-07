import { useState, type ReactNode } from "react";
import { ChevronRight, CircleAlert, CircleStop, Hammer, LoaderCircle, RotateCw } from "lucide-react";
import { DOOR_ROUTE_META, type AgentStep } from "../types/cloak";
import type { ChatMessage, PendingTurn } from "../lib/chatHistory";
import { AnswerText } from "./AnswerText";
import { Elapsed } from "./ChatTurnDetails";
import { MessageText, Pane as WordingPane, WordingPanes } from "./WordingPanes";

type TaskEnd = NonNullable<ChatMessage["end"]>;

/** What the agent did, in a word: its four own tools by what they do, any other by its name (`Step.label`). */
function stepLabel(tool: string): string {
  switch (tool) {
    case "bash":
      return "Ran";
    case "read":
      return "Read";
    case "edit":
      return "Edited";
    case "write":
      return "Wrote";
    default:
      return tool.charAt(0).toUpperCase() + tool.slice(1);
  }
}

/** Why a task ended without an answer, in the Mac's words (`Agent.End.title`). */
export function taskEndTitle(end: TaskEnd): string {
  switch (end.kind) {
    case "stopped":
      return "Stopped";
    case "cloakStopped":
      return "Cloak stopped";
    case "unreachable":
      return "No connection";
    case "failed":
      return "Not finished";
  }
}

function taskEndWords(end: TaskEnd): string | null {
  switch (end.kind) {
    case "stopped":
      return null;
    case "cloakStopped":
      return "Cloak was paused or stopped, so the task ended.";
    case "unreachable":
      return "The agent couldn't reach Cloak.";
    case "failed":
      return end.sentence ?? "The agent stopped before it finished.";
  }
}

const PANE_BOX = { background: "var(--bg-card-subtle)", border: "1px solid var(--border-hairline)" };

function Pane({ title, accessory, children }: { title: string; accessory?: ReactNode; children: ReactNode }) {
  return (
    <section aria-label={title} className="space-y-1">
      <div className="flex h-6 items-center justify-between gap-2">
        <h3 className="text-[11px] font-medium" style={{ color: "var(--text-muted)" }}>
          {title}
        </h3>
        {accessory}
      </div>
      <div className="rounded-[7px] px-3 py-2" style={PANE_BOX}>
        {children}
      </div>
    </section>
  );
}

/** A task's steps, one a line: the tool, then the command or the file. */
function StepList({ steps }: { steps: AgentStep[] }) {
  return (
    <ol aria-label="Steps" className="space-y-1">
      {steps.map((step, i) => (
        <li key={i} className="flex min-w-0 items-baseline gap-2 text-[12.5px]">
          <span className="shrink-0 font-medium">{stepLabel(step.tool)}</span>
          {step.detail !== null && (
            <span
              className="font-mono-cloak min-w-0 truncate text-[11.5px]"
              style={{ color: "var(--text-secondary)" }}
              title={step.detail}
            >
              {step.detail}
            </span>
          )}
        </li>
      ))}
    </ol>
  );
}

/**
 * One task for the agent, as on the Mac (`ChatView.swift:1448`): as written and, once the door
 * has reworded it, as reworded, side by side as a message is; the steps the agent took; its
 * answer. While it runs, its newest steps, how long it has run, and Stop. One that ended without
 * an answer says why and, as the newest, can run again.
 */
export function TaskCard({
  task,
  reply,
  running,
  newest,
  block,
  busy,
  answerTools,
  onStop,
  onRunAgain,
}: {
  task: ChatMessage;
  /** The reply that ended it, once it has ended. */
  reply: ChatMessage | null;
  /** The turn under way, while it runs. */
  running: PendingTurn | null;
  newest: boolean;
  /** Why Run Again is off now; null while it is on. */
  block: string | null;
  /** Cloak is starting for a task, or the chat is busy: Run Again waits. */
  busy: boolean;
  /** Beside the answer. */
  answerTools?: ReactNode;
  onStop: () => void;
  onRunAgain: () => void;
}) {
  const [showingSteps, setShowingSteps] = useState(false);
  const steps = running?.steps ?? reply?.steps ?? [];
  const reworded = running?.reworded ?? reply?.reworded;
  // A blank answer is no answer: the task did not finish.
  const answer = reply !== null && reply.text.trim() !== "" ? reply.text : null;
  const end = reply?.end;

  return (
    <article
      aria-label="Task"
      aria-busy={running !== null || undefined}
      className="rounded-[9px] p-3.5 space-y-2.5"
      style={{ background: "var(--bg-card)", border: "1px solid var(--border-hairline)" }}
    >
      <div className="flex min-w-0 items-center gap-1.5 text-[11.5px] font-semibold">
        <Hammer aria-hidden="true" className="h-3.5 w-3.5 shrink-0" style={{ color: "var(--text-muted)" }} />
        <span className="truncate">
          Agent · {DOOR_ROUTE_META[task.route].label} · {task.model}
        </span>
      </div>

      {reworded !== undefined || running ? (
        <WordingPanes
          original={task.text}
          rewritten={
            reworded !== undefined ? (
              <MessageText text={reworded} />
            ) : (
              <p className="flex items-center gap-2 text-[13px] leading-relaxed" style={{ color: "var(--text-secondary)" }}>
                <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
                Rewriting
              </p>
            )
          }
        />
      ) : (
        <WordingPane title="Original">
          <MessageText text={task.text} />
        </WordingPane>
      )}

      {steps.length > 0 &&
        (running ? (
          // The newest few, the newest last.
          <Pane title="Steps">
            <StepList steps={steps.slice(-5)} />
          </Pane>
        ) : (
          <div className="space-y-1">
            <button
              type="button"
              aria-expanded={showingSteps}
              onClick={() => setShowingSteps((shown) => !shown)}
              className="-mx-1 inline-flex h-6 items-center gap-1.5 rounded-[6px] px-1 text-[12.5px] font-semibold cursor-pointer transition-colors duration-150 hover:bg-[var(--bg-hover)]"
            >
              <ChevronRight
                aria-hidden="true"
                className="h-3.5 w-3.5 transition-transform duration-150 ease-[var(--ease-out)] cloak-reduce-no-transform"
                style={{ color: "var(--text-secondary)", transform: showingSteps ? "rotate(90deg)" : undefined }}
              />
              {steps.length === 1 ? "1 step" : `${steps.length} steps`}
            </button>
            {showingSteps && (
              <div className="rounded-[7px] px-3 py-2" style={PANE_BOX}>
                <StepList steps={steps} />
              </div>
            )}
          </div>
        ))}

      {answer !== null && (
        <Pane title="Answer" accessory={answerTools}>
          <AnswerText text={answer} />
        </Pane>
      )}

      {running === null &&
        answer === null &&
        (end ? (
          <div className="flex items-start gap-2.5 text-[12.5px]">
            <CircleAlert aria-hidden="true" className="mt-0.5 h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-amber)" }} />
            <div className="min-w-0 space-y-0.5">
              <p className="font-medium">{taskEndTitle(end)}</p>
              {taskEndWords(end) !== null && <p style={{ color: "var(--text-secondary)" }}>{taskEndWords(end)}</p>}
            </div>
          </div>
        ) : (
          <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
            Not finished
          </p>
        ))}

      {running ? (
        <div className="flex h-8 items-center gap-2 text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
          <LoaderCircle aria-hidden="true" className="h-3.5 w-3.5 shrink-0 animate-spin" />
          <span role="status">Working</span>
          <Elapsed since={running.started} />
          <button type="button" onClick={onStop} className="cloak-btn-secondary ml-auto inline-flex items-center gap-1.5">
            <CircleStop aria-hidden="true" className="h-3.5 w-3.5" />
            Stop
          </button>
        </div>
      ) : (
        newest &&
        answer === null && (
          <div className="flex h-8 items-center justify-end gap-3">
            {block !== null && (
              <span className="truncate text-[12px]" style={{ color: "var(--text-secondary)" }}>
                {block}
              </span>
            )}
            <button
              type="button"
              disabled={block !== null || busy}
              onClick={onRunAgain}
              className="cloak-btn-secondary inline-flex shrink-0 items-center gap-1.5"
            >
              <RotateCw aria-hidden="true" className="h-3.5 w-3.5" />
              Run Again
            </button>
          </div>
        )
      )}
    </article>
  );
}
