import { useEffect, useEffectEvent, useRef, useState, type ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  CircleCheck, CircleStop, ClipboardCheck, ClipboardPaste, Cloud, Copy, Eraser, Folder,
  FolderCheck, Laptop, MessageSquare, Mic, Send, ShieldAlert, ShieldCheck, Sparkles, Square,
  WandSparkles, X,
} from "lucide-react";
import {
  formatMicroUsd, routeAllowedInProfile, type AppStateSnapshot, type ChatTurnResponse,
  type DoorRoute, type ScrubPreviewResult,
} from "../types/cloak";
import { cloakIpc, isTauriRuntime, plural } from "../lib/ipc";
import { startAnswerModel } from "../lib/answerModel";
import { useDictation } from "../lib/voiceCapture";
import { NEAR_DEFAULT_MODEL, SURPLUS_DEFAULT_MODEL } from "../lib/models";
import { CloakTileLogo } from "../components/BrandMark";
import { AnswerText } from "../components/AnswerText";
import { StatusPill } from "../components/Controls";

interface QuickBarWindowProps { onCloseBrowserPreview?: () => void }
interface AttachedClipboard { text: string; length: number; secretKinds: string[] }
interface ReadyCloudProviders { near: boolean; surplus: boolean }

const CLIPBOARD_LIMIT = 12_000;
const PRESETS = [
  { title: "Explain", prefix: "Explain this concisely:", Icon: Sparkles },
  { title: "Fix & Polish", prefix: "Fix any issues and rewrite clearly:", Icon: WandSparkles },
] as const;

function characters(text: string, limit: number): string[] {
  const kept: string[] = [];
  for (const { segment } of new Intl.Segmenter().segment(text)) {
    if (kept.length === limit) break;
    kept.push(segment);
  }
  return kept;
}

async function readyCloudProviders(): Promise<ReadyCloudProviders> {
  const [snapshot, credentials, runtime] = await Promise.all([
    cloakIpc.getAppState(), cloakIpc.getProviderCredentialsStatus(), cloakIpc.getPhase3RuntimeStatus(),
  ]);
  return {
    near: routeAllowedInProfile("near", snapshot.securityProfile) && credentials.hasNearKey && (!snapshot.firewallSnapshot.nearTor || runtime.torState === "running"),
    surplus: routeAllowedInProfile("surplus", snapshot.securityProfile) && Boolean(credentials.hasSurplusKey) && (!snapshot.firewallSnapshot.tokenTor || runtime.torState === "running"),
  };
}

function composedPrompt(draft: string, clipboard: string | null): string {
  const typed = draft.trim();
  if (!clipboard) return typed;
  if (!typed) return clipboard;
  return `${typed}\n\n\`\`\`\n${clipboard}\n\`\`\``;
}

const CHIP_TONES = {
  neutral: "border-hairline bg-subtle text-sec hover:bg-active hover:text-ink",
  green: "cloak-tone-ok text-ok",
  amber: "cloak-tone-warn text-warn",
} as const;

function Chip({
  label, icon, tone, pressed, shrinks = false, disabled = false, describedBy, onClick,
}: {
  label: string; icon: ReactNode; tone: keyof typeof CHIP_TONES; pressed?: boolean;
  shrinks?: boolean; disabled?: boolean; describedBy?: string; onClick: () => void;
}) {
  return (
    <button type="button" aria-pressed={pressed} aria-describedby={describedBy} disabled={disabled} onClick={onClick}
      className={`inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer disabled:cursor-not-allowed disabled:opacity-40 ${shrinks ? "min-w-0" : "shrink-0"} ${CHIP_TONES[tone]}`}>
      {icon}<span className="truncate">{label}</span>
    </button>
  );
}

export function QuickBarWindow({ onCloseBrowserPreview }: QuickBarWindowProps) {
  const [state, setState] = useState<AppStateSnapshot | null>(null);
  const [route, setRoute] = useState<DoorRoute>("local");
  const [readyClouds, setReadyClouds] = useState<ReadyCloudProviders>({ near: false, surplus: false });
  const [input, setInput] = useState("");
  const [preview, setPreview] = useState<ScrubPreviewResult | null>(null);
  const [reply, setReply] = useState<ChatTurnResponse | null>(null);
  const [turn, setTurn] = useState<{ id: string; model: string } | null>(null);
  const [answer, setAnswer] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [attached, setAttached] = useState<AttachedClipboard | null>(null);
  const [clipboardAvailable, setClipboardAvailable] = useState(false);
  const [folderCount, setFolderCount] = useState(0);
  const [searchFolders, setSearchFolders] = useState(false);
  const currentTurn = useRef<string | null>(null);
  const promptInputRef = useRef<HTMLTextAreaElement | null>(null);

  const { dictating, transcribing, toggle: toggleDictation, cancel: cancelDictation } = useDictation({
    onStart: () => { setError(null); setNotice(null); },
    draft: () => input,
    onDraft: setInput,
    onNoSpeech: () => setNotice("No speech heard. Try again."),
    onError: setError,
  });

  const clear = () => {
    cancelDictation();
    const running = currentTurn.current;
    currentTurn.current = null;
    if (running !== null) cloakIpc.stopChatTurn(running).catch((err) => setError(String(err)));
    setTurn(null); setInput(""); setAttached(null); setReply(null); setAnswer(""); setError(null); setNotice(null);
  };

  const dismiss = async () => {
    clear();
    if (isTauriRuntime()) await getCurrentWindow().hide();
    else onCloseBrowserPreview?.();
  };

  const onKeyDown = useEffectEvent((e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); void dismiss(); } });
  const onHidden = useEffectEvent(clear);

  const readCloud = async (): Promise<ReadyCloudProviders> => {
    const ready = await readyCloudProviders();
    setReadyClouds(ready);
    setRoute((cur) => ((cur === "near" && !ready.near) || (cur === "surplus" && !ready.surplus) ? "local" : cur));
    return ready;
  };

  const selectRoute = async (picked: DoorRoute) => {
    const ready = await readCloud();
    if ((picked === "near" && !ready.near) || (picked === "surplus" && !ready.surplus)) return;
    setRoute(picked); setError(null);
  };

  useEffect(() => {
    let active = true;
    const stops: (() => void)[] = [];
    const keep = (fn: () => void) => { if (active) stops.push(fn); else fn(); };
    void cloakIpc.getAppState().then((s) => { if (active) setState(s); }).catch((err) => { if (active) setError(String(err)); });
    void cloakIpc.onStateChanged(setState).then(keep);
    void cloakIpc.onQuickBarHidden(() => onHidden()).then(keep);
    const onKey = (e: KeyboardEvent) => onKeyDown(e);
    window.addEventListener("keydown", onKey);
    return () => { active = false; stops.forEach((s) => s()); window.removeEventListener("keydown", onKey); };
  }, []);

  useEffect(() => {
    let active = true;
    const present = () => {
      requestAnimationFrame(() => promptInputRef.current?.focus());
      void Promise.all([cloakIpc.readClipboardText(), cloakIpc.listRagFolders(), readCloud()])
        .then(([text, folders]) => {
          if (!active) return;
          setClipboardAvailable((text?.trim() ?? "") !== "");
          setFolderCount(folders.length);
          if (folders.length === 0) setSearchFolders(false);
        })
        .catch((err) => { if (active) setError(String(err)); });
    };
    if (!isTauriRuntime()) { present(); return () => { active = false; }; }
    let unlistenFocus: (() => void) | undefined;
    void getCurrentWindow().onFocusChanged(({ payload: focused }) => { if (focused) present(); })
      .then((stop) => { if (active) unlistenFocus = stop; else stop(); });
    return () => { active = false; unlistenFocus?.(); };
  }, []);

  const prompt = composedPrompt(input, attached?.text ?? null);

  useEffect(() => {
    if (!prompt) { setPreview(null); return; }
    let active = true;
    const timer = window.setTimeout(() => {
      void cloakIpc.scrubPreview(prompt, state?.firewallSnapshot.maskEntities ?? true)
        .then((res) => { if (active) setPreview(res); })
        .catch(() => { if (active) setPreview(null); });
    }, 80);
    return () => { active = false; window.clearTimeout(timer); };
  }, [prompt, state?.firewallSnapshot.maskEntities]);

  const attachClipboard = async (): Promise<string | null> => {
    const text = (await cloakIpc.readClipboardText())?.trim() ?? "";
    if (!text) { setNotice("Clipboard has no text."); return null; }
    const kept = characters(text, CLIPBOARD_LIMIT);
    const capped = kept.join("");
    const { secretKinds } = await cloakIpc.scrubPreview(capped, false);
    setAttached({ text: capped, length: kept.length, secretKinds });
    setNotice(null);
    return capped;
  };

  const scrubClipboard = async () => {
    const source = attached?.text ?? (await cloakIpc.readClipboardText()) ?? "";
    const { scrubbed, secretCount } = await cloakIpc.scrubPreview(source, false);
    if (secretCount === 0) return setNotice("No credentials or secrets found on clipboard.");
    await navigator.clipboard.writeText(scrubbed);
    if (attached) setAttached({ text: scrubbed, length: characters(scrubbed, Infinity).length, secretKinds: [] });
    setNotice(`Scrubbed ${secretCount} secret${secretCount === 1 ? "" : "s"} on clipboard locally.`);
  };

  const ask = async (draft: string, clipboard: string | null) => {
    cancelDictation();
    const question = composedPrompt(draft, clipboard);
    if (!question || turn !== null || !state) return;
    const id = crypto.randomUUID();
    const current = () => currentTurn.current === id;
    currentTurn.current = id;
    setReply(null); setAnswer(""); setError(null); setNotice(null);
    try {
      const ready = await readCloud();
      if (!current()) return;
      const sendRoute: DoorRoute = route === "near" && ready.near ? "near" : route === "surplus" && ready.surplus ? "surplus" : "local";
      const model = sendRoute === "local" ? state.defaultModel
        : sendRoute === "surplus" ? (state.chatModels.surplus ?? SURPLUS_DEFAULT_MODEL)
        : (state.chatModels.near ?? NEAR_DEFAULT_MODEL);
      setTurn({ id, model });
      if (sendRoute === "local") { await startAnswerModel(); if (!current()) return; }
      const response = await cloakIpc.sendChatTurn(
        { turnId: id, chatId: crypto.randomUUID(), route: sendRoute, model, prompt: question, wording: { kind: "asWritten" }, history: [], attachments: [], allowScrubAndSend: false, useRag: searchFolders },
        (piece) => { if (current()) setAnswer((t) => t + piece); },
      );
      if (current()) setReply(response);
    } catch (err) {
      if (current()) setError(String(err));
    } finally {
      if (current()) { currentTurn.current = null; setTurn(null); }
    }
  };

  const handleSubmit = (e?: React.FormEvent) => { e?.preventDefault(); void ask(input, attached?.text ?? null); };

  const applyPreset = async (prefix: string) => {
    const clipboard = attached === null && clipboardAvailable ? await attachClipboard() : (attached?.text ?? null);
    setInput(prefix);
    await ask(prefix, clipboard);
  };

  const answerText = reply === null || reply.stopped ? answer : reply.blocked || reply.failure ? "" : reply.reply;

  const copyAnswer = async () => {
    const text = answerText.trim();
    if (!text) return;
    try { await navigator.clipboard.writeText(text); } catch (err) { setError(String(err)); return; }
    await dismiss();
  };

  const openInChat = async () => {
    if (!prompt) return;
    const text = prompt;
    await dismiss();
    await cloakIpc.openChatWithDraft(text);
  };

  const clipboardHasSecrets = attached !== null && attached.secretKinds.length > 0;
  const routeBtns: Array<{ id: DoorRoute; label: string; title?: string; Icon: typeof Laptop; show: boolean }> = [
    { id: "local", label: "Local", Icon: Laptop, show: true },
    { id: "near", label: "NEAR AI", title: "Send scrubbed prompt to NEAR TEE", Icon: Cloud, show: readyClouds.near },
    { id: "surplus", label: "Surplus", title: "Send scrubbed prompt to Surplus Intelligence (discounted ZDR)", Icon: Sparkles, show: readyClouds.surplus },
  ];

  return (
    <div className="flex h-full w-full flex-col overflow-hidden rounded-[12px] bg-card border border-strong shadow-[var(--shadow-float)]">
      <div data-tauri-drag-region className="flex items-center justify-between gap-2 px-4 py-2.5 select-none bg-mica border-b border-hairline">
        <div data-tauri-drag-region className="flex items-center gap-2 min-w-0">
          <CloakTileLogo size={22} />
          <span className="text-[13px] font-semibold tracking-tight">Cloak Quick Bar</span>
          {state?.quickBarShortcut && (
            <kbd className="font-mono-cloak rounded bg-card border border-hairline px-1.5 py-0.5 text-[10.5px] text-muted">{state.quickBarShortcut}</kbd>
          )}
        </div>

        <div className="flex h-9 items-center gap-1.5">
          {(readyClouds.near || readyClouds.surplus) && (
            <div role="group" aria-label="Quick Bar route" title="Switch between local answers on this PC and Private Cloud."
              className="inline-flex rounded-[6px] bg-card border border-hairline p-0.5">
              {routeBtns.filter((b) => b.show).map(({ id, label, title, Icon }) => (
                <button key={id} type="button" aria-pressed={route === id} title={title}
                  onClick={() => void selectRoute(id).catch((err) => setError(String(err)))}
                  className={`inline-flex items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer ${
                    route === id ? "bg-cta text-cta-text" : "text-sec"
                  }`}>
                  <Icon aria-hidden="true" className="h-3 w-3" />{label}
                </button>
              ))}
            </div>
          )}
          <button type="button" onClick={() => void dismiss()} aria-label="Close Quick Bar"
            className="inline-flex h-7 w-7 items-center justify-center rounded-[6px] cursor-pointer text-sec bg-hover">
            <X aria-hidden="true" className="h-4 w-4" />
          </button>
        </div>
      </div>

      <form onSubmit={(e) => void handleSubmit(e)} className="p-3.5 space-y-2.5">
        <label htmlFor="quickbar-prompt" className="sr-only">Question</label>
        <textarea id="quickbar-prompt" ref={promptInputRef} autoFocus rows={3} value={input} onChange={(e) => setInput(e.target.value)}
          onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); void handleSubmit(); } }}
          placeholder={dictating ? "Listening offline on this PC…" : transcribing ? "Transcribing on this PC…" : "Ask Cloak anything privately…"}
          className="cloak-input w-full resize-none" />

        <div className="flex h-7 min-w-0 items-center gap-1.5">
          <Chip
            label={attached ? `Clipboard (${attached.length} chars)` : "Attach Clipboard"}
            icon={attached ? <ClipboardCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /> : <ClipboardPaste aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />}
            tone={attached ? (clipboardHasSecrets ? "amber" : "green") : "neutral"} pressed={attached !== null} shrinks
            onClick={() => { if (attached) setAttached(null); else attachClipboard().catch((err) => setError(String(err))); }}
          />
          {folderCount > 0 && (
            <Chip
              label={searchFolders ? `Folders ON (${folderCount})` : "Search Folders"}
              icon={searchFolders ? <FolderCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /> : <Folder aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />}
              tone={searchFolders ? "green" : "neutral"} pressed={searchFolders}
              onClick={() => setSearchFolders((on) => !on)}
            />
          )}
          {(attached !== null || clipboardAvailable) && (
            <>
              {PRESETS.map(({ title, prefix, Icon }) => (
                <Chip key={title} label={title} icon={<Icon aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />} tone="neutral"
                  disabled={turn !== null} onClick={() => void applyPreset(prefix).catch((err) => setError(String(err)))} />
              ))}
              <Chip label="Scrub Secrets" icon={<Eraser aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />}
                tone={clipboardHasSecrets ? "amber" : "neutral"} describedBy={clipboardHasSecrets ? "quickbar-clipboard-secrets" : undefined}
                onClick={() => void scrubClipboard().catch((err) => setError(String(err)))} />
            </>
          )}
        </div>

        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 min-w-0">
            {preview && preview.secretCount > 0 ? (
              <StatusPill tone="red" icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}>
                {plural(preview.secretCount, "secret", "secrets")}: {preview.secretKinds.join(", ")}
              </StatusPill>
            ) : preview && preview.entityCount > 0 ? (
              <StatusPill tone="amber">{plural(preview.entityCount, "personal detail", "personal details")}</StatusPill>
            ) : (
              <span className="inline-flex items-center gap-1 text-[11.5px] text-muted">
                <ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 text-ok" />0ms local secret scan active
              </span>
            )}
          </div>

          <div className="flex items-center gap-2">
            <button type="button" disabled={turn !== null || transcribing} aria-pressed={dictating}
              aria-label={dictating ? "Stop dictating" : "Dictate offline"} title={dictating ? "Stop dictating" : "Dictate offline on this PC"}
              onClick={() => void toggleDictation()}
              className={`cloak-btn-secondary inline-flex items-center gap-1 ${dictating ? "cloak-tone-err text-err" : ""}`}>
              {dictating ? <Square aria-hidden="true" className="h-3.5 w-3.5" /> : <Mic aria-hidden="true" className="h-3.5 w-3.5" />}
              {dictating ? "Stop" : transcribing ? "…" : "Voice"}
            </button>
            <button type="button" disabled={!prompt} onClick={() => void openInChat().catch((err) => setError(String(err)))}
              title="Open this text in a new chat" className="cloak-btn-secondary inline-flex items-center gap-1.5">
              <MessageSquare aria-hidden="true" className="h-3.5 w-3.5" />Open in Chat
            </button>
            {turn ? (
              <button type="button" onClick={() => { if (turn) cloakIpc.stopChatTurn(turn.id).catch((err) => setError(String(err))); }}
                className="cloak-btn-primary inline-flex items-center gap-1.5">
                <CircleStop aria-hidden="true" className="h-3.5 w-3.5" />Stop
              </button>
            ) : (
              <button type="submit" disabled={!prompt} className="cloak-btn-primary inline-flex items-center gap-1.5">
                <Send aria-hidden="true" className="h-3.5 w-3.5" />Ask
              </button>
            )}
          </div>
        </div>
      </form>

      <div className="flex-1 overflow-y-auto px-4 py-3 text-[12.5px] bg-subtle border-t border-hairline">
        {error !== null && <p role="alert" className="mb-2 text-err">{error}</p>}
        <div role="status">
          {attached !== null && clipboardHasSecrets && (
            <p id="quickbar-clipboard-secrets" className="mb-2 flex items-start gap-1.5 text-[11.5px] text-warn">
              <ShieldAlert aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0" />
              Clipboard contains {attached.secretKinds.join(", ")}. Click Scrub Secrets before sharing externally.
            </p>
          )}
          {notice !== null && (
            <p className="mb-2 flex items-start gap-1.5 text-[11.5px] text-sec">
              <CircleCheck aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0 text-ok" />{notice}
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
              <span className="text-[11.5px] font-semibold">{reply.model}</span>
              <StatusPill tone={reply.blocked ? "red" : reply.failure ? "amber" : "green"}>
                {reply.blocked ? "Blocked" : reply.stopped ? "Stopped" : reply.failure ? "Not answered" : reply.route === "local" ? "On-device" : "Scrubbed"}
              </StatusPill>
            </div>
            {reply.stopped ? (
              answer !== "" ? <AnswerText text={answer} /> : <p className="text-sec">{reply.reply || "Nothing left this PC."}</p>
            ) : (
              <div role={reply.failure ? "alert" : undefined} className={reply.failure ? "text-err" : "text-ink"}>
                <AnswerText text={reply.reply} />
              </div>
            )}
          </div>
        ) : error === null ? (
          <p className="text-muted">Press <kbd className="font-mono-cloak">Esc</kbd> to hide.</p>
        ) : null}
        {answerText.trim() !== "" && (
          <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5 text-[11px] tabular-nums text-muted">
              {reply?.tokens && <span>{reply.tokens.input.toLocaleString()} in · {reply.tokens.output.toLocaleString()} out</span>}
              {reply && reply.costMicroUsd > 0 && <span className="text-sec">· {formatMicroUsd(reply.costMicroUsd)}</span>}
              {reply?.surplusReceipt?.discountPct != null && reply.surplusReceipt.discountPct > 0 && (
                <span className="text-ok">· {Math.round(reply.surplusReceipt.discountPct)}% saved</span>
              )}
            </div>
            <button type="button" onClick={() => void copyAnswer()} className="cloak-btn-secondary inline-flex items-center gap-1.5">
              <Copy aria-hidden="true" className="h-3.5 w-3.5" />Copy Answer
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
