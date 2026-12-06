import { useEffect, useEffectEvent, useRef, useState, type ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  CircleCheck,
  CircleStop,
  ClipboardCheck,
  ClipboardPaste,
  Cloud,
  Copy,
  Eraser,
  Folder,
  FolderCheck,
  Laptop,
  MessageSquare,
  Mic,
  Send,
  ShieldAlert,
  ShieldCheck,
  Sparkles,
  Square,
  WandSparkles,
  X,
} from "lucide-react";
import {
  formatMicroUsd,
  routeAllowedInProfile,
  type AppStateSnapshot,
  type ChatTurnResponse,
  type DoorRoute,
  type ScrubPreviewResult,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime, plural } from "../lib/ipc";
import { startAnswerModel } from "../lib/answerModel";
import { useDictation } from "../lib/voiceCapture";
import { NEAR_DEFAULT_MODEL, SURPLUS_DEFAULT_MODEL } from "../lib/models";
import { CloakTileLogo } from "../components/BrandMark";
import { AnswerText } from "../components/AnswerText";
import { StatusPill } from "../components/Controls";

interface QuickBarWindowProps {
  onCloseBrowserPreview?: () => void;
}

/** The most of the clipboard a question takes, in characters (`QuickPrompt.swift:249`). */
const CLIPBOARD_LIMIT = 12_000;

/** The preset chips and the words each asks with (`QuickPrompt.swift:740`). */
const PRESETS = [
  { title: "Explain", prefix: "Explain this concisely:", Icon: Sparkles },
  { title: "Fix & Polish", prefix: "Fix any issues and rewrite clearly:", Icon: WandSparkles },
] as const;

/** Clipboard text added to the question, its length in characters, and the kinds of secret in it. */
interface AttachedClipboard {
  text: string;
  length: number;
  secretKinds: string[];
}

/** The characters of `text` as a person counts them, as Swift's `String` does, at most `limit`. */
function characters(text: string, limit: number): string[] {
  const kept: string[] = [];
  for (const { segment } of new Intl.Segmenter().segment(text)) {
    if (kept.length === limit) break;
    kept.push(segment);
  }
  return kept;
}

/**
 * The clouds the Quick Bar offers, as the Mac's `readyQuickBarCloudProvider`
 * (`RegentsCloakApp.swift:273`): NEAR AI and Surplus Intelligence only while
 * Allowed connections permits the route, its key is saved, and (when Tor is on)
 * Cloak's Tor is running (`NearMode.swift:184` `sendBlock`).
 */
interface ReadyCloudProviders {
  near: boolean;
  surplus: boolean;
}

async function readyCloudProviders(): Promise<ReadyCloudProviders> {
  const [snapshot, credentials, runtime] = await Promise.all([
    cloakIpc.getAppState(),
    cloakIpc.getProviderCredentialsStatus(),
    cloakIpc.getPhase3RuntimeStatus(),
  ]);
  const near =
    routeAllowedInProfile("near", snapshot.securityProfile) &&
    credentials.hasNearKey &&
    (!snapshot.firewallSnapshot.nearTor || runtime.torState === "running");
  const surplus =
    routeAllowedInProfile("surplus", snapshot.securityProfile) &&
    Boolean(credentials.hasSurplusKey) &&
    (!snapshot.firewallSnapshot.tokenTor || runtime.torState === "running");
  return { near, surplus };
}

/** The question as sent: the typed text, with the attached clipboard in a code block under it (`QuickPrompt.swift:307`). */
function composedPrompt(draft: string, clipboard: string | null): string {
  const typed = draft.trim();
  if (!clipboard) return typed;
  if (!typed) return clipboard;
  return `${typed}\n\n\`\`\`\n${clipboard}\n\`\`\``;
}

const CHIP_TONES = {
  neutral:
    "border-[var(--border-hairline)] bg-[var(--bg-card-subtle)] text-[var(--text-secondary)] hover:bg-[var(--bg-active)] hover:text-[var(--text-primary)]",
  green: "border-[var(--status-green-border)] bg-[var(--status-green-bg)] text-[var(--status-green)]",
  amber: "border-[var(--status-amber-border)] bg-[var(--status-amber-bg)] text-[var(--status-amber)]",
} as const;

/** One of the chips under the question (`QuickPrompt.swift:933`), shaped like Chat's. */
function Chip({
  label,
  icon,
  tone,
  pressed,
  shrinks = false,
  disabled = false,
  describedBy,
  onClick,
}: {
  label: string;
  icon: ReactNode;
  tone: keyof typeof CHIP_TONES;
  /** Set on a chip that turns something on or off. */
  pressed?: boolean;
  /** Lets a long label give way so the chips stay on one line. */
  shrinks?: boolean;
  disabled?: boolean;
  describedBy?: string;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      aria-pressed={pressed}
      aria-describedby={describedBy}
      disabled={disabled}
      onClick={onClick}
      className={`inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer transition-colors duration-150 disabled:cursor-not-allowed disabled:opacity-40 ${shrinks ? "min-w-0" : "shrink-0"} ${CHIP_TONES[tone]}`}
    >
      {icon}
      <span className="truncate">{label}</span>
    </button>
  );
}

export function QuickBarWindow({ onCloseBrowserPreview }: QuickBarWindowProps) {
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [route, setRoute] = useState<DoorRoute>("local");
  /** Clouds ready to answer beside Local right now (`QuickPrompt.swift:751`). */
  const [readyClouds, setReadyClouds] = useState<ReadyCloudProviders>({
    near: false,
    surplus: false,
  });
  const [input, setInput] = useState("");
  const [preview, setPreview] = useState<ScrubPreviewResult | null>(null);
  const [reply, setReply] = useState<ChatTurnResponse | null>(null);
  /** The turn being answered, with the model it was asked of. */
  const [turn, setTurn] = useState<{ id: string; model: string } | null>(null);
  /** Reply text as it arrives. */
  const [answer, setAnswer] = useState("");
  const [error, setError] = useState<string | null>(null);
  /** A line after a chip press, such as "Clipboard has no text." */
  const [notice, setNotice] = useState<string | null>(null);
  const [attached, setAttached] = useState<AttachedClipboard | null>(null);
  /** Whether the clipboard held text when the Quick Bar last came forward. */
  const [clipboardAvailable, setClipboardAvailable] = useState(false);
  const [folderCount, setFolderCount] = useState(0);
  /** Search Folders stays on across questions until pressed again, as on the Mac. */
  const [searchFolders, setSearchFolders] = useState(false);
  /** Local offline dictation (`QuickPrompt.swift`, plan row 29). */
  const {
    dictating,
    transcribing,
    toggle: toggleDictation,
    cancel: cancelDictation,
  } = useDictation({
    onStart: () => {
      setError(null);
      setNotice(null);
    },
    draft: () => input,
    onDraft: (text) => setInput(text),
    onNoSpeech: () => setNotice("No speech heard. Try again."),
    onError: setError,
  });
  // Pieces and results of a turn that was stopped by closing are dropped.
  const currentTurn = useRef<string | null>(null);
  const promptInputRef = useRef<HTMLTextAreaElement | null>(null);

  /** Stops the answer and clears the Quick Bar, as the Mac's hiding does (`QuickPrompt.swift:219`). */
  const clear = () => {
    cancelDictation();
    const running = currentTurn.current;
    currentTurn.current = null;
    if (running !== null) cloakIpc.stopChatTurn(running).catch((err) => setError(String(err)));
    setTurn(null);
    setInput("");
    setAttached(null);
    setReply(null);
    setAnswer("");
    setError(null);
    setNotice(null);
  };

  /** Hides the Quick Bar and clears it; Alt+Space and the tray hide it from the back end. */
  const dismiss = async () => {
    clear();
    if (isTauriRuntime()) {
      await getCurrentWindow().hide();
    } else {
      onCloseBrowserPreview?.();
    }
  };

  const onKeyDown = useEffectEvent((e: KeyboardEvent) => {
    if (e.key === "Escape") {
      e.preventDefault();
      void dismiss();
    }
  });

  const onHidden = useEffectEvent(clear);

  /**
   * Reads which clouds can answer now and offers them; with none ready the bar answers
   * on this PC, as the Mac's does on the Mac (`QuickPrompt.swift:183`).
   */
  const readCloud = async (): Promise<ReadyCloudProviders> => {
    const ready = await readyCloudProviders();
    setReadyClouds(ready);
    setRoute((currentRoute) => {
      if (currentRoute === "near" && !ready.near) return "local";
      if (currentRoute === "surplus" && !ready.surplus) return "local";
      return currentRoute;
    });
    return ready;
  };

  /** Local or a ready cloud, checked live first: a cloud no longer ready leaves the bar on Local (`QuickPrompt.swift:277`). */
  const selectRoute = async (picked: DoorRoute) => {
    const ready = await readCloud();
    if (picked === "near" && !ready.near) return;
    if (picked === "surplus" && !ready.surplus) return;
    setRoute(picked);
    setError(null);
  };

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | undefined;
    let unlistenHidden: (() => void) | undefined;
    void cloakIpc
      .getAppState()
      .then((snap) => {
        if (active) setState(snap);
      })
      .catch((err) => {
        if (active) setError(String(err));
      });
    void cloakIpc.onStateChanged(setState).then((fn) => {
      if (active) unlisten = fn;
      else fn();
    });
    void cloakIpc.onQuickBarHidden(() => onHidden()).then((fn) => {
      if (active) unlistenHidden = fn;
      else fn();
    });

    const onKey = (e: KeyboardEvent) => onKeyDown(e);
    window.addEventListener("keydown", onKey);
    return () => {
      active = false;
      unlisten?.();
      unlistenHidden?.();
      window.removeEventListener("keydown", onKey);
    };
  }, []);

  // Each time the Quick Bar comes forward it looks at the clipboard, the
  // approved folders and which cloud is ready, as the Mac does when it opens
  // (`QuickPrompt.swift:176`, `:178`, `:196`). The stand-in mounts the bar each
  // time it opens; the app's window stays loaded and is focused when shown.
  useEffect(() => {
    let active = true;
    const present = () => {
      requestAnimationFrame(() => {
        promptInputRef.current?.focus();
      });
      void Promise.all([cloakIpc.readClipboardText(), cloakIpc.listRagFolders(), readCloud()])
        .then(([text, folders]) => {
          if (!active) return;
          setClipboardAvailable((text?.trim() ?? "") !== "");
          setFolderCount(folders.length);
          if (folders.length === 0) setSearchFolders(false);
        })
        .catch((err) => {
          if (active) setError(String(err));
        });
    };
    if (!isTauriRuntime()) {
      present();
      return () => {
        active = false;
      };
    }
    let unlistenFocus: (() => void) | undefined;
    void getCurrentWindow()
      .onFocusChanged(({ payload: focused }) => {
        if (focused) present();
      })
      .then((stop) => {
        if (active) unlistenFocus = stop;
        else stop();
      });
    return () => {
      active = false;
      unlistenFocus?.();
    };
  }, []);

  // The question as it will be sent, attached clipboard included.
  const prompt = composedPrompt(input, attached?.text ?? null);

  useEffect(() => {
    if (!prompt) {
      setPreview(null);
      return;
    }
    let active = true;
    const timer = window.setTimeout(() => {
      void cloakIpc
        .scrubPreview(prompt, state?.firewallSnapshot.maskEntities ?? true)
        .then((res) => {
          if (active) setPreview(res);
        })
        .catch(() => {
          if (active) setPreview(null);
        });
    }, 80);
    return () => {
      active = false;
      window.clearTimeout(timer);
    };
  }, [prompt, state?.firewallSnapshot.maskEntities]);

  /** Takes the clipboard's text into the question (`QuickPrompt.swift:233`); the text, or null when there is none. */
  const attachClipboard = async (): Promise<string | null> => {
    const text = (await cloakIpc.readClipboardText())?.trim() ?? "";
    if (!text) {
      setNotice("Clipboard has no text.");
      return null;
    }
    const kept = characters(text, CLIPBOARD_LIMIT);
    const capped = kept.join("");
    const { secretKinds } = await cloakIpc.scrubPreview(capped, false);
    setAttached({ text: capped, length: kept.length, secretKinds });
    setNotice(null);
    return capped;
  };

  /** Attach Clipboard, or take the attached text out again on a second press. */
  const toggleClipboard = () => {
    if (attached) {
      setAttached(null);
      return;
    }
    attachClipboard().catch((err) => setError(String(err)));
  };

  /**
   * Scrub Secrets cleans the attached text, or else the clipboard, and puts
   * the result on the clipboard (`QuickPrompt.swift:261`).
   */
  const scrubClipboard = async () => {
    const source = attached?.text ?? (await cloakIpc.readClipboardText()) ?? "";
    const { scrubbed, secretCount } = await cloakIpc.scrubPreview(source, false);
    if (secretCount === 0) {
      setNotice("No credentials or secrets found on clipboard.");
      return;
    }
    await navigator.clipboard.writeText(scrubbed);
    if (attached) {
      setAttached({ text: scrubbed, length: characters(scrubbed, Infinity).length, secretKinds: [] });
    }
    setNotice(`Scrubbed ${secretCount} secret${secretCount === 1 ? "" : "s"} on clipboard locally.`);
  };

  /**
   * Asks the typed text with the clipboard text attached, if any (`QuickPrompt.swift:318`).
   * The cloud goes only while it is still ready; otherwise this PC answers (`:331`).
   */
  const ask = async (draft: string, clipboard: string | null) => {
    cancelDictation();
    const question = composedPrompt(draft, clipboard);
    if (!question || turn !== null || !state) return;
    const id = crypto.randomUUID();
    const current = () => currentTurn.current === id;
    currentTurn.current = id;
    setReply(null);
    setAnswer("");
    setError(null);
    setNotice(null);
    try {
      const ready = await readCloud();
      if (!current()) return;
      const sendRoute: DoorRoute =
        route === "near" && ready.near
          ? "near"
          : route === "surplus" && ready.surplus
            ? "surplus"
            : "local";
      const model =
        sendRoute === "local"
          ? state.defaultModel
          : sendRoute === "surplus"
            ? (state.chatModels.surplus ?? SURPLUS_DEFAULT_MODEL)
            : (state.chatModels.near ?? NEAR_DEFAULT_MODEL);
      setTurn({ id, model });
      if (sendRoute === "local") {
        await startAnswerModel();
        if (!current()) return;
      }
      const response = await cloakIpc.sendChatTurn(
        {
          turnId: id,
          chatId: crypto.randomUUID(),
          route: sendRoute,
          model,
          prompt: question,
          wording: { kind: "asWritten" },
          history: [],
          attachments: [],
          allowScrubAndSend: false,
          useRag: searchFolders,
        },
        (piece) => {
          if (current()) setAnswer((text) => text + piece);
        },
      );
      if (current()) setReply(response);
    } catch (err) {
      if (current()) setError(String(err));
    } finally {
      if (current()) {
        currentTurn.current = null;
        setTurn(null);
      }
    }
  };

  const handleSubmit = (e?: React.FormEvent) => {
    e?.preventDefault();
    void ask(input, attached?.text ?? null);
  };

  /**
   * Explain and Fix & Polish attach the clipboard when it is not yet attached,
   * then ask with the preset's words in place of the typed text (`QuickPrompt.swift:299`).
   */
  const applyPreset = async (prefix: string) => {
    const clipboard =
      attached === null && clipboardAvailable ? await attachClipboard() : (attached?.text ?? null);
    setInput(prefix);
    await ask(prefix, clipboard);
  };

  /** Stop, as on the Mac (`QuickPrompt.swift:696`): what has arrived stays. */
  const stopAnswer = () => {
    if (turn) cloakIpc.stopChatTurn(turn.id).catch((err) => setError(String(err)));
  };

  // The answer as it arrives, what had arrived when it was stopped, or the whole answer.
  const answerText =
    reply === null || reply.stopped ? answer : reply.blocked || reply.failure ? "" : reply.reply;

  /** Copy Answer copies the answer and hides the Quick Bar (`QuickPrompt.swift:460`). */
  const copyAnswer = async () => {
    const text = answerText.trim();
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
    } catch (err) {
      setError(String(err));
      return;
    }
    await dismiss();
  };

  /** Open in Chat: the question, attached clipboard included, goes to a new chat's message box, unsent (`QuickPrompt.swift:325`). */
  const openInChat = async () => {
    if (!prompt) return;
    const text = prompt;
    await dismiss();
    await cloakIpc.openChatWithDraft(text);
  };

  const clipboardHasSecrets = attached !== null && attached.secretKinds.length > 0;

  return (
    <div
      className="flex h-full w-full flex-col overflow-hidden rounded-[12px]"
      style={{
        background: "var(--bg-card)",
        border: "1px solid var(--border-strong)",
        boxShadow: "var(--shadow-float)",
      }}
    >
      {/* Draggable Header */}
      <div
        data-tauri-drag-region
        className="flex items-center justify-between gap-2 px-4 py-2.5 select-none"
        style={{
          background: "var(--bg-mica)",
          borderBottom: "1px solid var(--border-hairline)",
        }}
      >
        <div data-tauri-drag-region className="flex items-center gap-2 min-w-0">
          <CloakTileLogo size={22} />
          <span className="text-[13px] font-semibold tracking-tight">
            Cloak Quick Bar
          </span>
          {state?.quickBarShortcut && (
            <kbd
              className="font-mono-cloak rounded px-1.5 py-0.5 text-[10.5px]"
              style={{
                background: "var(--bg-card)",
                border: "1px solid var(--border-hairline)",
                color: "var(--text-muted)",
              }}
            >
              {state.quickBarShortcut}
            </kbd>
          )}
        </div>

        {/* A fixed height, so offering a cloud or not never changes the bar's height. */}
        <div className="flex h-9 items-center gap-1.5">
          {/* Local and any ready cloud, shown only while at least one is ready (`QuickPrompt.swift:751`). */}
          {(readyClouds.near || readyClouds.surplus) && (
            <div
              role="group"
              aria-label="Quick Bar route"
              title="Switch between 100% offline local answers and Private Cloud (with local secret scrubbing)."
              className="inline-flex rounded-[6px] p-0.5"
              style={{
                background: "var(--bg-card)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <button
                type="button"
                aria-pressed={route === "local"}
                onClick={() => void selectRoute("local").catch((err) => setError(String(err)))}
                className="inline-flex items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer"
                style={
                  route === "local"
                    ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                    : { color: "var(--text-secondary)" }
                }
              >
                <Laptop aria-hidden="true" className="h-3 w-3" />
                Local
              </button>
              {readyClouds.near && (
                <button
                  type="button"
                  aria-pressed={route === "near"}
                  onClick={() => void selectRoute("near").catch((err) => setError(String(err)))}
                  title="Send scrubbed prompt to NEAR TEE"
                  className="inline-flex items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer"
                  style={
                    route === "near"
                      ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                      : { color: "var(--text-secondary)" }
                  }
                >
                  <Cloud aria-hidden="true" className="h-3 w-3" />
                  NEAR AI
                </button>
              )}
              {readyClouds.surplus && (
                <button
                  type="button"
                  aria-pressed={route === "surplus"}
                  onClick={() => void selectRoute("surplus").catch((err) => setError(String(err)))}
                  title="Send scrubbed prompt to Surplus Intelligence (discounted ZDR)"
                  className="inline-flex items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer"
                  style={
                    route === "surplus"
                      ? { background: "var(--cta-bg)", color: "var(--cta-text)" }
                      : { color: "var(--text-secondary)" }
                  }
                >
                  <Sparkles aria-hidden="true" className="h-3 w-3" />
                  Surplus
                </button>
              )}
            </div>
          )}

          <button
            type="button"
            onClick={() => void dismiss()}
            aria-label="Close Quick Bar"
            className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] cursor-pointer"
            style={{ color: "var(--text-secondary)", background: "var(--bg-hover)" }}
          >
            <X aria-hidden="true" className="h-4 w-4" />
          </button>
        </div>
      </div>

      {/* Composer */}
      <form onSubmit={(e) => void handleSubmit(e)} className="p-3.5 space-y-2.5">
        <label htmlFor="quickbar-prompt" className="sr-only">
          Question
        </label>
        <textarea
          id="quickbar-prompt"
          ref={promptInputRef}
          autoFocus
          rows={3}
          value={input}
          onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" && !e.shiftKey) {
              e.preventDefault();
              void handleSubmit();
            }
          }}
          placeholder={
            dictating
              ? "Listening offline on this PC…"
              : transcribing
                ? "Transcribing on this PC…"
                : "Ask Cloak anything privately…"
          }
          className="cloak-input w-full resize-none"
        />

        {/* One line of chips, so pressing one or a new clipboard never changes the height (`QuickPrompt.swift:718`). */}
        <div className="flex h-7 min-w-0 items-center gap-1.5">
          <Chip
            label={attached ? `Clipboard (${attached.length} chars)` : "Attach Clipboard"}
            icon={
              attached ? (
                <ClipboardCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
              ) : (
                <ClipboardPaste aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
              )
            }
            tone={attached ? (clipboardHasSecrets ? "amber" : "green") : "neutral"}
            pressed={attached !== null}
            shrinks
            onClick={toggleClipboard}
          />
          {folderCount > 0 && (
            <Chip
              label={searchFolders ? `Folders ON (${folderCount})` : "Search Folders"}
              icon={
                searchFolders ? (
                  <FolderCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                ) : (
                  <Folder aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />
                )
              }
              tone={searchFolders ? "green" : "neutral"}
              pressed={searchFolders}
              onClick={() => setSearchFolders((on) => !on)}
            />
          )}
          {(attached !== null || clipboardAvailable) && (
            <>
              {PRESETS.map(({ title, prefix, Icon }) => (
                <Chip
                  key={title}
                  label={title}
                  icon={<Icon aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />}
                  tone="neutral"
                  disabled={turn !== null}
                  onClick={() => void applyPreset(prefix).catch((err) => setError(String(err)))}
                />
              ))}
              <Chip
                label="Scrub Secrets"
                icon={<Eraser aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />}
                tone={clipboardHasSecrets ? "amber" : "neutral"}
                describedBy={clipboardHasSecrets ? "quickbar-clipboard-secrets" : undefined}
                onClick={() => void scrubClipboard().catch((err) => setError(String(err)))}
              />
            </>
          )}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 min-w-0">
            {preview && preview.secretCount > 0 ? (
              <StatusPill
                tone="red"
                icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}
              >
                {plural(preview.secretCount, "secret", "secrets")}: {preview.secretKinds.join(", ")}
              </StatusPill>
            ) : preview && preview.entityCount > 0 ? (
              <StatusPill tone="amber">
                {plural(preview.entityCount, "personal detail", "personal details")}
              </StatusPill>
            ) : (
              <span className="inline-flex items-center gap-1 text-[11.5px]" style={{ color: "var(--text-muted)" }}>
                <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5" style={{ color: "var(--status-green)" }} />
                0ms local secret scan active
              </span>
            )}
          </div>

          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={turn !== null || transcribing}
              aria-pressed={dictating}
              aria-label={dictating ? "Stop dictating" : "Dictate offline"}
              title={dictating ? "Stop dictating" : "Dictate offline on this PC"}
              onClick={() => void toggleDictation()}
              className="cloak-btn-secondary inline-flex items-center gap-1"
              style={
                dictating
                  ? {
                      borderColor: "var(--status-red-border)",
                      background: "var(--status-red-bg)",
                      color: "var(--status-red)",
                    }
                  : undefined
              }
            >
              {dictating ? (
                <Square aria-hidden="true" className="h-3.5 w-3.5" />
              ) : (
                <Mic aria-hidden="true" className="h-3.5 w-3.5" />
              )}
              {dictating ? "Stop" : transcribing ? "…" : "Voice"}
            </button>
            <button
              type="button"
              disabled={!prompt}
              onClick={() => void openInChat().catch((err) => setError(String(err)))}
              title="Open this text in a new chat"
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <MessageSquare aria-hidden="true" className="h-3.5 w-3.5" />
              Open in Chat
            </button>
            {turn ? (
              <button
                type="button"
                onClick={stopAnswer}
                className="cloak-btn-primary inline-flex items-center gap-1.5"
              >
                <CircleStop aria-hidden="true" className="h-3.5 w-3.5" />
                Stop
              </button>
            ) : (
              <button
                type="submit"
                disabled={!prompt}
                className="cloak-btn-primary inline-flex items-center gap-1.5"
              >
                <Send aria-hidden="true" className="h-3.5 w-3.5" />
                Ask
              </button>
            )}
          </div>
        </div>
      </form>

      {/* Output Area */}
      <div
        className="flex-1 overflow-y-auto px-4 py-3 text-[12.5px]"
        style={{
          background: "var(--bg-card-subtle)",
          borderTop: "1px solid var(--border-hairline)",
        }}
      >
        {error !== null && (
          <p role="alert" className="mb-2" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}
        <div role="status">
          {attached !== null && clipboardHasSecrets && (
            <p
              id="quickbar-clipboard-secrets"
              className="mb-2 flex items-start gap-1.5 text-[11.5px]"
              style={{ color: "var(--status-amber)" }}
            >
              <ShieldAlert aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0" />
              Clipboard contains {attached.secretKinds.join(", ")}. Click Scrub Secrets before sharing externally.
            </p>
          )}
          {notice !== null && (
            <p className="mb-2 flex items-start gap-1.5 text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
              <CircleCheck aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0" style={{ color: "var(--status-green)" }} />
              {notice}
            </p>
          )}
        </div>
        {turn ? (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11.5px] font-semibold">{turn.model}</span>
              <StatusPill tone="neutral">Answering</StatusPill>
            </div>
            {answer !== "" && <AnswerText text={answer} />}
          </div>
        ) : reply ? (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between gap-2">
              <span className="text-[11.5px] font-semibold">
                {reply.model}
              </span>
              <StatusPill tone={reply.blocked ? "red" : reply.failure ? "amber" : "green"}>
                {reply.blocked
                  ? "Blocked"
                  : reply.stopped
                    ? "Stopped"
                    : reply.failure
                      ? "Not answered"
                      : reply.route === "local" ? "On-device" : "Scrubbed"}
              </StatusPill>
            </div>
            {reply.stopped ? (
              answer !== "" ? (
                <AnswerText text={answer} />
              ) : (
                <p style={{ color: "var(--text-secondary)" }}>{reply.reply || "Nothing left this PC."}</p>
              )
            ) : (
              <div
                role={reply.failure ? "alert" : undefined}
                style={{ color: reply.failure ? "var(--status-red)" : "var(--text-primary)" }}
              >
                <AnswerText text={reply.reply} />
              </div>
            )}
          </div>
        ) : error === null ? (
          <p style={{ color: "var(--text-muted)" }}>
            Press <kbd className="font-mono-cloak">Esc</kbd> to hide.
          </p>
        ) : null}
        {answerText.trim() !== "" && (
          <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5 text-[11px] tabular-nums" style={{ color: "var(--text-muted)" }}>
              {reply?.tokens && (
                <span>
                  {reply.tokens.input.toLocaleString()} in · {reply.tokens.output.toLocaleString()} out
                </span>
              )}
              {reply && reply.costMicroUsd > 0 && (
                <span style={{ color: "var(--text-secondary)" }}>
                  · {formatMicroUsd(reply.costMicroUsd)}
                </span>
              )}
              {reply?.surplusReceipt?.discountPct != null && reply.surplusReceipt.discountPct > 0 && (
                <span style={{ color: "var(--status-green)" }}>
                  · {Math.round(reply.surplusReceipt.discountPct)}% saved
                </span>
              )}
            </div>
            <button
              type="button"
              onClick={() => void copyAnswer()}
              className="cloak-btn-secondary inline-flex items-center gap-1.5"
            >
              <Copy aria-hidden="true" className="h-3.5 w-3.5" />
              Copy Answer
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
