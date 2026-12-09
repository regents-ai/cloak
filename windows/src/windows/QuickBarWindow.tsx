import { useEffect, useEffectEvent, useRef, useState, type FormEvent, type ReactNode } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  CircleCheck, CircleStop, ClipboardCheck, ClipboardPaste, Cloud, Copy, Eraser, Folder,
  FolderCheck, Laptop, MessageSquare, Mic, Send, ShieldAlert, ShieldCheck, Sparkles, Square, WandSparkles, X,
} from "lucide-react";
import { formatMicroUsd, routeAllowedInProfile, type AppStateSnapshot, type ChatTurnResponse, type DoorRoute, type ScrubPreviewResult } from "../types/cloak";
import { cloakIpc, isTauriRuntime, plural } from "../lib/ipc";
import { errText, formatInt } from "../lib/format";
import { useTauriEvent, useWindowReady } from "../lib/hooks";
import { startAnswerModel } from "../lib/answerModel";
import { useDictation } from "../lib/voiceCapture";
import { NEAR_DEFAULT_MODEL, SURPLUS_DEFAULT_MODEL } from "../lib/models";
import { CloakTileLogo } from "../components/BrandMark";
import { AnswerText } from "../components/AnswerText";
import { StatusPill } from "../components/Controls";

interface AttachedClipboard { text: string; length: number; secretKinds: string[]; }
interface ReadyCloudProviders { near: boolean; surplus: boolean; }

const CLIPBOARD_LIMIT = 12_000;
const PRESETS = [{ title: "Explain", prefix: "Explain this concisely:", Icon: Sparkles }, { title: "Fix & Polish", prefix: "Fix any issues and rewrite clearly:", Icon: WandSparkles }] as const;
const CHIP_TONES = { neutral: "border-hairline bg-subtle text-sec hover:bg-active hover:border-strong hover:text-ink", green: "cloak-tone-ok text-ok hover:brightness-95", amber: "cloak-tone-warn text-warn hover:brightness-95" } as const;
const characters = (text: string, limit: number) => [...new Intl.Segmenter().segment(text)].slice(0, limit).map((s) => s.segment);
const composedPrompt = (draft: string, clip: string | null) => { const t = draft.trim(); return !clip ? t : !t ? clip : `${t}\n\n\`\`\`\n${clip}\n\`\`\``; };

async function readyCloudProviders(): Promise<ReadyCloudProviders> {
  const [s, c, rt] = await Promise.all([cloakIpc.getAppState(), cloakIpc.getProviderCredentialsStatus(), cloakIpc.getPhase3RuntimeStatus()]);
  return { near: routeAllowedInProfile("near", s.securityProfile) && c.hasNearKey && (!s.firewallSnapshot.nearTor || rt.torState === "running"), surplus: routeAllowedInProfile("surplus", s.securityProfile) && Boolean(c.hasSurplusKey) && (!s.firewallSnapshot.tokenTor || rt.torState === "running") };
}
const Chip = ({ label, icon, tone, pressed, shrinks = false, disabled = false, describedBy, onClick }: { label: string; icon: ReactNode; tone: keyof typeof CHIP_TONES; pressed?: boolean; shrinks?: boolean; disabled?: boolean; describedBy?: string; onClick: () => void }) => (
  <button type="button" aria-pressed={pressed} aria-describedby={describedBy} disabled={disabled} onClick={onClick} className={`inline-flex items-center gap-1 rounded-full border px-2.5 py-1 text-[11.5px] font-medium cursor-pointer disabled:cursor-not-allowed disabled:opacity-40 ${shrinks ? "min-w-0" : "shrink-0"} ${CHIP_TONES[tone]}`}>{icon}<span className="truncate">{label}</span></button>
);

export function QuickBarWindow({ onCloseBrowserPreview }: { onCloseBrowserPreview?: () => void }) {
  const [state, setState] = useState<AppStateSnapshot | null>(null), [route, setRoute] = useState<DoorRoute>("local"), [readyClouds, setReadyClouds] = useState<ReadyCloudProviders>({ near: false, surplus: false });
  const [input, setInput] = useState(""), [preview, setPreview] = useState<ScrubPreviewResult | null>(null), [reply, setReply] = useState<ChatTurnResponse | null>(null), [turn, setTurn] = useState<{ id: string; model: string } | null>(null);
  const [answer, setAnswer] = useState(""), [error, setError] = useState<string | null>(null), [notice, setNotice] = useState<string | null>(null);
  const [attached, setAttached] = useState<AttachedClipboard | null>(null), [clipboardAvailable, setClipboardAvailable] = useState(false), [folderCount, setFolderCount] = useState(0), [searchFolders, setSearchFolders] = useState(false), [submitting, setSubmitting] = useState(false);
  const currentTurn = useRef<string | null>(null), inFlightRef = useRef(false), sentToBackendRef = useRef(false), presentSeqRef = useRef(0), promptInputRef = useRef<HTMLTextAreaElement | null>(null);

  const fail = (e: unknown) => setError(errText(e));
  const { dictating, transcribing, toggle: toggleDictation, cancel: cancelDictation } = useDictation({ onStart: () => { setError(null); setNotice(null); }, draft: () => input, onDraft: setInput, onNoSpeech: () => setNotice("No speech heard. Try again."), onError: setError });
  const clear = () => { cancelDictation(); const r = currentTurn.current; currentTurn.current = null; inFlightRef.current = false; sentToBackendRef.current = false; setSubmitting(false); if (r) cloakIpc.stopChatTurn(r).catch(fail); setTurn(null); setInput(""); setAttached(null); setReply(null); setAnswer(""); setError(null); setNotice(null); };
  const dismiss = async () => { clear(); if (isTauriRuntime()) await cloakIpc.hideUtilityWindow("quickbar"); else onCloseBrowserPreview?.(); };
  const onKeyDown = useEffectEvent((e: KeyboardEvent) => { if (e.key === "Escape") { e.preventDefault(); void dismiss(); } });
  const readCloud = async () => { const ready = await readyCloudProviders(); setReadyClouds(ready); setRoute((cur) => ((cur === "near" && !ready.near) || (cur === "surplus" && !ready.surplus) ? "local" : cur)); return ready; };
  const selectRoute = async (picked: DoorRoute) => { const ready = await readCloud(); if ((picked === "near" && !ready.near) || (picked === "surplus" && !ready.surplus)) return; setRoute(picked); setError(null); };

  const onListenerReady = useWindowReady("quickbar", 2, cloakIpc.windowReady);
  useTauriEvent(cloakIpc.onStateChanged, setState, onListenerReady);
  useTauriEvent(cloakIpc.onQuickBarHidden, clear, onListenerReady);
  useEffect(() => {
    let active = true, unlistenFocus: (() => void) | undefined;
    const present = () => {
      const seq = ++presentSeqRef.current;
      requestAnimationFrame(() => promptInputRef.current?.focus());
      void Promise.all([cloakIpc.readClipboardText(), cloakIpc.listRagFolders(), readCloud()]).then(([text, folders]) => { if (!active || presentSeqRef.current !== seq) return; setClipboardAvailable((text?.trim() ?? "") !== ""); setFolderCount(folders.length); if (!folders.length) setSearchFolders(false); }, (e) => { if (active && presentSeqRef.current === seq) fail(e); });
    };
    void cloakIpc.getAppState().then((s) => { if (active) setState(s); }, (e) => { if (active) fail(e); });
    if (isTauriRuntime()) void getCurrentWindow().onFocusChanged(({ payload: f }) => { if (f) present(); }).then((u) => { if (active) unlistenFocus = u; else u(); }); else present();
    const onKey = (e: KeyboardEvent) => onKeyDown(e); window.addEventListener("keydown", onKey);
    return () => { active = false; unlistenFocus?.(); window.removeEventListener("keydown", onKey); };
  }, []);

  const prompt = composedPrompt(input, attached?.text ?? null);
  useEffect(() => {
    if (!prompt) { setPreview(null); return; }
    let active = true;
    const t = window.setTimeout(() => void cloakIpc.scrubPreview(prompt, state?.firewallSnapshot.maskEntities ?? true).then((r) => { if (active) setPreview(r); }, () => { if (active) setPreview(null); }), 80);
    return () => { active = false; window.clearTimeout(t); };
  }, [prompt, state?.firewallSnapshot.maskEntities]);

  const attachClipboard = async (): Promise<string | null> => {
    const text = (await cloakIpc.readClipboardText())?.trim() ?? ""; if (!text) { setNotice("Clipboard has no text."); return null; }
    const kept = characters(text, CLIPBOARD_LIMIT), capped = kept.join(""), { secretKinds } = await cloakIpc.scrubPreview(capped, false);
    setAttached({ text: capped, length: kept.length, secretKinds }); setNotice(null); return capped;
  };
  const scrubClipboard = async () => {
    const source = attached?.text ?? (await cloakIpc.readClipboardText()) ?? "", { scrubbed, secretCount } = await cloakIpc.scrubPreview(source, false);
    if (!secretCount) return setNotice("No credentials or secrets found on clipboard.");
    await navigator.clipboard.writeText(scrubbed);
    if (attached) setAttached({ text: scrubbed, length: characters(scrubbed, Infinity).length, secretKinds: [] });
    setNotice(`Scrubbed ${plural(secretCount, "secret", "secrets")} on clipboard locally.`);
  };
  const ask = async (draft: string, clipboard: string | null) => {
    cancelDictation(); const question = composedPrompt(draft, clipboard); if (!question || inFlightRef.current || !state) return;
    const id = crypto.randomUUID(), current = () => currentTurn.current === id;
    inFlightRef.current = true; sentToBackendRef.current = false; currentTurn.current = id; setSubmitting(true);
    setReply(null); setAnswer(""); setError(null); setNotice(null);
    try {
      const ready = await readCloud(); if (!current()) return;
      const sendRoute: DoorRoute = route === "near" && ready.near ? "near" : route === "surplus" && ready.surplus ? "surplus" : "local";
      const model = sendRoute === "local" ? state.defaultModel : sendRoute === "surplus" ? (state.chatModels.surplus ?? SURPLUS_DEFAULT_MODEL) : (state.chatModels.near ?? NEAR_DEFAULT_MODEL);
      setTurn({ id, model }); if (sendRoute === "local") { await startAnswerModel(); if (!current()) return; }
      if (!current()) return;
      sentToBackendRef.current = true;
      const response = await cloakIpc.sendChatTurn({ turnId: id, chatId: crypto.randomUUID(), route: sendRoute, model, prompt: question, wording: { kind: "asWritten" }, history: [], attachments: [], allowScrubAndSend: false, useRag: sendRoute === "local" && searchFolders }, (piece) => { if (current()) setAnswer((t) => t + piece); });
      if (current()) setReply(response);
    } catch (err) { if (current()) fail(err); } finally { if (current()) { inFlightRef.current = false; sentToBackendRef.current = false; currentTurn.current = null; setSubmitting(false); setTurn(null); } }
  };
  const stopActiveTurn = () => {
    const id = currentTurn.current;
    if (!id) return;
    if (!sentToBackendRef.current) {
      currentTurn.current = null; inFlightRef.current = false; setSubmitting(false); setTurn(null); setNotice("Stopped before sending.");
      return;
    }
    void cloakIpc.stopChatTurn(id).catch(fail);
  };

  const handleSubmit = (e?: FormEvent) => { e?.preventDefault(); void ask(input, attached?.text ?? null); };
  const applyPreset = async (prefix: string) => { const clip = attached === null && clipboardAvailable ? await attachClipboard() : (attached?.text ?? null); setInput(prefix); await ask(prefix, clip); };
  const answerText = !reply || reply.stopped ? answer : reply.blocked || reply.failure ? "" : reply.reply;
  const copyAnswer = async () => { if (!answerText.trim()) return; try { await navigator.clipboard.writeText(answerText.trim()); await dismiss(); } catch (e) { fail(e); } };
  const openInChat = async () => { if (!prompt) return; const text = prompt; await dismiss(); await cloakIpc.openChatWithDraft(text); };
  const clipboardHasSecrets = Boolean(attached?.secretKinds.length);
  const routeBtns: Array<{ id: DoorRoute; label: string; title?: string; Icon: typeof Laptop; show: boolean }> = [{ id: "local", label: "Local", Icon: Laptop, show: true }, { id: "near", label: "NEAR AI", title: "Send scrubbed prompt to NEAR TEE", Icon: Cloud, show: readyClouds.near }, { id: "surplus", label: "Surplus", title: "Send scrubbed prompt to Surplus Intelligence (discounted ZDR)", Icon: Sparkles, show: readyClouds.surplus }];

  return (
    <div className="flex h-full w-full flex-col overflow-hidden rounded-[12px] bg-card border border-strong shadow-[var(--shadow-float)]">
      <div data-tauri-drag-region className="flex items-center justify-between gap-2 px-4 py-2.5 select-none bg-mica border-b border-hairline">
        <div data-tauri-drag-region className="flex items-center gap-2 min-w-0"><CloakTileLogo size={22} /><span className="text-[13px] font-semibold tracking-tight">Cloak Quick Bar</span>{state?.quickBarShortcut && <kbd className="font-mono-cloak rounded bg-card border border-hairline px-1.5 py-0.5 text-[10.5px] text-muted">{state.quickBarShortcut}</kbd>}</div>
        <div className="flex min-h-9 shrink-0 items-center gap-1.5">
          {(readyClouds.near || readyClouds.surplus) && (
            <div role="group" aria-label="Quick Bar route" title="Switch between local answers on this PC and Private Cloud." className="inline-flex rounded-[6px] bg-card border border-hairline p-0.5">
              {routeBtns.filter((b) => b.show).map(({ id, label, title, Icon }) => <button key={id} type="button" aria-pressed={route === id} title={title} onClick={() => void selectRoute(id).catch(fail)} className={`inline-flex items-center gap-1 rounded-[5px] px-2 py-1 text-[11.5px] font-medium cursor-pointer ${route === id ? "bg-cta text-cta-text shadow-[0_1px_2px_rgba(0,0,0,0.12)]" : "text-sec hover:bg-hover hover:text-ink"}`}><Icon aria-hidden="true" className="h-3 w-3" />{label}</button>)}
            </div>
          )}
          <button type="button" onClick={() => void dismiss()} aria-label="Close Quick Bar" className="cloak-icon-btn inline-flex h-7 w-7 items-center justify-center rounded-[6px] cursor-pointer text-sec bg-hover"><X aria-hidden="true" className="h-4 w-4" /></button>
        </div>
      </div>

      <form onSubmit={handleSubmit} className="p-3.5 space-y-2.5">
        <label htmlFor="quickbar-prompt" className="sr-only">Question</label>
        <textarea id="quickbar-prompt" ref={promptInputRef} autoFocus rows={3} value={input} onChange={(e) => setInput(e.target.value)} onKeyDown={(e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); handleSubmit(); } }} placeholder={dictating ? "Listening offline on this PC…" : transcribing ? "Transcribing on this PC…" : "Ask Cloak anything privately…"} className="cloak-input w-full resize-none" />
        <div className="flex flex-wrap min-h-7 min-w-0 items-center gap-1.5 py-0.5">
          <Chip label={attached ? `Clipboard (${plural(attached.length, "char", "chars")})` : "Attach Clipboard"} icon={attached ? <ClipboardCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /> : <ClipboardPaste aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />} tone={attached ? (clipboardHasSecrets ? "amber" : "green") : "neutral"} pressed={attached !== null} shrinks onClick={() => { if (attached) setAttached(null); else attachClipboard().catch(fail); }} />
          {folderCount > 0 && <Chip label={searchFolders ? `Folders ON (${formatInt(folderCount)})` : "Search Folders"} icon={searchFolders ? <FolderCheck aria-hidden="true" className="h-3.5 w-3.5 shrink-0" /> : <Folder aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />} tone={searchFolders ? "green" : "neutral"} pressed={searchFolders} onClick={() => setSearchFolders((on) => !on)} />}
          {(attached !== null || clipboardAvailable) && <>{PRESETS.map(({ title, prefix, Icon }) => <Chip key={title} label={title} icon={<Icon aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />} tone="neutral" disabled={submitting || turn !== null} onClick={() => void applyPreset(prefix).catch(fail)} />)}<Chip label="Scrub Secrets" icon={<Eraser aria-hidden="true" className="h-3.5 w-3.5 shrink-0" />} tone={clipboardHasSecrets ? "amber" : "neutral"} describedBy={clipboardHasSecrets ? "quickbar-clipboard-secrets" : undefined} onClick={() => void scrubClipboard().catch(fail)} /></>}
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2">
          <div className="flex items-center gap-2 min-w-0">
            {preview?.secretCount ? <StatusPill tone="red" icon={<ShieldAlert aria-hidden="true" className="h-3 w-3" />}>{plural(preview.secretCount, "secret", "secrets")}: {preview.secretKinds.join(", ")}</StatusPill> : preview?.entityCount ? <StatusPill tone="amber">{plural(preview.entityCount, "personal detail", "personal details")}</StatusPill> : <span className="inline-flex items-center gap-1 text-[11.5px] text-muted"><ShieldCheck aria-hidden="true" className="h-3.5 w-3.5 text-ok" />0ms local secret scan active</span>}
          </div>
          <div className="flex items-center gap-2">
            <button type="button" disabled={submitting || turn !== null || transcribing} aria-pressed={dictating} aria-label={dictating ? "Stop dictating" : "Dictate offline"} title={dictating ? "Stop dictating" : "Dictate offline on this PC"} onClick={() => void toggleDictation()} className={`cloak-btn-secondary inline-flex items-center gap-1 ${dictating ? "cloak-tone-err text-err" : ""}`}>{dictating ? <Square aria-hidden="true" className="h-3.5 w-3.5" /> : <Mic aria-hidden="true" className="h-3.5 w-3.5" />}{dictating ? "Stop" : transcribing ? "…" : "Voice"}</button>
            <button type="button" disabled={!prompt} onClick={() => void openInChat().catch(fail)} title="Open this text in a new chat" className="cloak-btn-secondary inline-flex items-center gap-1.5"><MessageSquare aria-hidden="true" className="h-3.5 w-3.5" />Open in Chat</button>
            {submitting || turn ? <button type="button" onClick={stopActiveTurn} className="cloak-btn-primary inline-flex items-center gap-1.5"><CircleStop aria-hidden="true" className="h-3.5 w-3.5" />Stop</button> : <button type="submit" disabled={!prompt} className="cloak-btn-primary inline-flex items-center gap-1.5"><Send aria-hidden="true" className="h-3.5 w-3.5" />Ask</button>}
          </div>
        </div>
      </form>

      <div className="flex-1 overflow-y-auto px-4 py-3 text-[12.5px] bg-subtle border-t border-hairline">
        {error !== null && <p role="alert" className="mb-2 text-err">{error}</p>}
        <div role="status">
          {attached && clipboardHasSecrets && <p id="quickbar-clipboard-secrets" className="mb-2 flex items-start gap-1.5 text-[11.5px] text-warn"><ShieldAlert aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0" />Clipboard contains {attached.secretKinds.join(", ")}. Click Scrub Secrets before sharing externally.</p>}
          {notice && <p className="mb-2 flex items-start gap-1.5 text-[11.5px] text-sec"><CircleCheck aria-hidden="true" className="mt-px h-3.5 w-3.5 shrink-0 text-ok" />{notice}</p>}
        </div>
        {turn ? <div className="space-y-1.5"><div className="flex items-center justify-between gap-2"><span className="min-w-0 truncate text-[11.5px] font-semibold" title={turn.model}>{turn.model}</span><StatusPill tone="neutral">Answering</StatusPill></div>{answer && <AnswerText text={answer} />}</div>
          : reply ? <div className="space-y-1.5"><div className="flex items-center justify-between gap-2"><span className="min-w-0 truncate text-[11.5px] font-semibold" title={reply.model}>{reply.model}</span><StatusPill tone={reply.blocked ? "red" : reply.failure ? "amber" : "green"}>{reply.blocked ? "Blocked" : reply.stopped ? "Stopped" : reply.failure ? "Not answered" : reply.route === "local" ? "On-device" : "Scrubbed"}</StatusPill></div>{reply.stopped ? (answer ? <AnswerText text={answer} /> : <p className="text-sec">{reply.reply || "Nothing left this PC."}</p>) : <div role={reply.failure ? "alert" : undefined} className={reply.failure ? "text-err" : "text-ink"}><AnswerText text={reply.reply} /></div>}</div>
          : error === null ? <p className="text-muted">Press <kbd className="font-mono-cloak">Esc</kbd> to hide.</p> : null}
        {answerText.trim() && (
          <div className="mt-2.5 flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5 text-[11px] tabular-nums text-muted">{reply?.tokens && <span>{reply.tokens.input.toLocaleString()} in · {reply.tokens.output.toLocaleString()} out</span>}{reply && reply.costMicroUsd > 0 && <span className="text-sec">· {formatMicroUsd(reply.costMicroUsd)}</span>}{reply?.surplusReceipt?.discountPct != null && reply.surplusReceipt.discountPct > 0 && <span className="text-ok">· {Math.round(reply.surplusReceipt.discountPct)}% saved</span>}</div>
            <button type="button" onClick={() => void copyAnswer()} className="cloak-btn-secondary inline-flex items-center gap-1.5"><Copy aria-hidden="true" className="h-3.5 w-3.5" />Copy Answer</button>
          </div>
        )}
      </div>
    </div>
  );
}
