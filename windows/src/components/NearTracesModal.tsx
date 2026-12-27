import { useEffect, useMemo, useRef, useState } from "react";
import { Download, FolderOpen, Trash2 } from "lucide-react";
import type { NearTracesSnapshotDto } from "../types/cloak";
import { chatTitle, extractNearTraceTurns, type Chat } from "../lib/chatHistory";
import { formatBytes, formatInt } from "../lib/format";
import { useAsyncAction } from "../lib/hooks";
import { cloakIpc, plural } from "../lib/ipc";
import { Modal, SegmentedControl, StatusPill } from "./Controls";
import { OutsideLink } from "./Feedback";
import {
  AlertBanner,
  CopyableField,
  InlineConfirmButton,
  ItemRow,
  MetricStrip,
  PaginatedList,
  StatusNote,
  SubtlePanel,
  ToggleRow,
} from "./primitives";

export function NearTracesModal({ open, chats, onOpenChat, onAnnounce, onClose }: { open: boolean; chats: Chat[]; onOpenChat?: (chatId: string) => void; onAnnounce: (msg: string) => void; onClose: () => void }) {
  const [tab, setTab] = useState<"traces" | "insights">("traces"), [snapshot, setSnapshot] = useState<NearTracesSnapshotDto | null>(null), [confirmDisable, setConfirmDisable] = useState(false);
  const [exportProg, setExportProg] = useState<{ done: number; total: number } | null>(null);
  const cancelExportRef = useRef(false);
  const act = useAsyncAction(async (fn: () => Promise<NearTracesSnapshotDto | null>, msg?: string) => { const n = await fn(); if (n) setSnapshot(n); if (msg) onAnnounce(msg); });
  useEffect(() => { if (open) { cancelExportRef.current = false; setExportProg(null); setConfirmDisable(false); void act.run(() => cloakIpc.listNearTraces()); } else { cancelExportRef.current = true; } }, [open, act.run]);

  const nearChats = useMemo(() => chats.filter((c) => !c.unreadable && c.messages[0]?.route === "near"), [chats]);
  const exportedById = useMemo(() => new Map((snapshot?.exported ?? []).map((f) => [f.chatId.toLowerCase(), f])), [snapshot]);
  const insights = useMemo(() => {
    let calls = 0, inputTokens = 0, outputTokens = 0; const models = new Set<string>();
    const sessions = nearChats.slice(0, 12).map((chat) => {
      let turns = 0, inTok = 0, outTok = 0;
      for (const m of chat.messages) {
        if (m.role !== "assistant" || m.blocked || m.failure) continue;
        turns++; calls++; if (m.model) models.add(m.model);
        if (m.tokens) { inTok += m.tokens.input; outTok += m.tokens.output; inputTokens += m.tokens.input; outputTokens += m.tokens.output; }
      }
      return { id: chat.id, title: chatTitle(chat), model: chat.messages[0]?.model ?? "NEAR", turns, inTok, outTok, exported: exportedById.has(chat.id.toLowerCase()) };
    });
    return { calls, inputTokens, outputTokens, topModel: [...models][0] ?? "None", sessions };
  }, [nearChats, exportedById]);

  const ready = useMemo(() => nearChats.filter((c) => !exportedById.has(c.id.toLowerCase()) && extractNearTraceTurns(c).length > 0), [nearChats, exportedById]);
  const confirmTurnOff = (del: boolean) => { cancelExportRef.current = true; void act.run(async () => { const n = await cloakIpc.setNearShareTraces(false, del); setConfirmDisable(false); return n; }, del ? "Turned off and removed exported traces" : "Turned off trace export"); };
  const exportAll = () => void act.run(async () => {
    cancelExportRef.current = false;
    let latest = snapshot, count = 0;
    const total = ready.length;
    setExportProg({ done: 0, total });
    try {
      for (let i = 0; i < ready.length; i++) {
        if (cancelExportRef.current) break;
        const c = ready[i], t = extractNearTraceTurns(c);
        if (t.length) {
          latest = await cloakIpc.exportNearTrace(c.id, c.messages[0]?.model ?? "", c.created, t);
          if (latest) setSnapshot(latest);
          count++;
        }
        setExportProg({ done: i + 1, total });
      }
      onAnnounce(cancelExportRef.current ? `Cancelled after exporting ${plural(count, "NEAR trace", "NEAR traces")}` : `Exported ${plural(count, "NEAR trace", "NEAR traces")}`);
      return latest;
    } finally { setExportProg(null); }
  });

  return (
    <Modal open={open} title="NEAR Traces & Usage" subtitle="Opt-in local trace files and NEAR session usage on this PC." onClose={onClose} maxWidth="max-w-2xl" footer={<div className="flex justify-end"><button type="button" onClick={onClose} className="cloak-btn-primary">Done</button></div>}>
      <div className="space-y-4">
        <SegmentedControl<"traces" | "insights"> ariaLabel="NEAR Traces view" value={tab} onChange={setTab} options={[{ value: "traces", label: "Traces" }, { value: "insights", label: "Usage" }]} />
        {tab === "traces" ? (
          <div className="space-y-3.5">
            <SubtlePanel className="p-3.5">
              <ToggleRow title="Share NEAR traces" description="Off by default. Only chats you export are written to this folder on this PC." disabled={act.busy} checked={Boolean(snapshot?.shareTraces)}
                onChange={(next) => !next && (snapshot?.exported.length ?? 0) > 0 ? setConfirmDisable(true) : void act.run(() => cloakIpc.setNearShareTraces(next, false), next ? "NEAR trace export enabled" : "NEAR trace export turned off")} />
            </SubtlePanel>
            {confirmDisable && (
              <AlertBanner tone="warn" title={`Remove ${plural(snapshot?.exported.length ?? 0, "exported trace file", "exported trace files")} from this PC too?`}>
                <div className="flex flex-wrap gap-2 pt-1"><button type="button" disabled={act.busy} onClick={() => confirmTurnOff(true)} className="cloak-btn-danger">Turn Off &amp; Remove</button><button type="button" disabled={act.busy} onClick={() => confirmTurnOff(false)} className="cloak-btn-secondary">Turn Off &amp; Keep Files</button><button type="button" disabled={act.busy} onClick={() => setConfirmDisable(false)} className="cloak-btn-secondary">Cancel</button></div>
              </AlertBanner>
            )}
            {snapshot && <CopyableField value={snapshot.tracesDir} onAnnounce={onAnnounce} extra={<button type="button" onClick={() => void cloakIpc.openNearTracesFolder().catch((e) => act.setError(String(e)))} className="cloak-btn-secondary inline-flex items-center gap-1"><FolderOpen aria-hidden="true" className="h-3 w-3" />Open</button>} />}
            <div className="flex flex-wrap items-center justify-between gap-2">
              <p className="text-[12.5px] font-semibold">NEAR chats ({formatInt(nearChats.length)}) · {formatInt(snapshot?.exported.length ?? 0)} exported</p>
              <div className="flex items-center gap-2">
                {exportProg && (
                  <>
                    <span className="text-[11.5px] tabular-nums text-sec">Exporting {formatInt(exportProg.done)} / {formatInt(exportProg.total)}…</span>
                    <button type="button" onClick={() => { cancelExportRef.current = true; }} className="cloak-btn-secondary">Cancel</button>
                  </>
                )}
                {!exportProg && ready.length > 0 && <button type="button" disabled={act.busy} onClick={exportAll} className="cloak-btn-secondary inline-flex items-center gap-1"><Download aria-hidden="true" className="h-3.5 w-3.5" />Export All ({formatInt(ready.length)})</button>}
              </div>
            </div>
            <div className="flex flex-wrap items-center gap-3 text-[11.5px] text-sec">
              <OutsideLink variant="inline" href="https://github.com/TraceCommons/trace-commons" label="Trace Commons" className="font-medium text-ink" />
              <OutsideLink variant="inline" href="https://gateway.near.ai" label="NEAR AI Gateway" className="font-medium text-ink" />
            </div>
            <PaginatedList
              items={nearChats}
              resetKey={open}
              as="div"
              className="max-h-[260px] divide-y divide-hairline overflow-y-auto rounded-[8px] border border-hairline bg-subtle"
              empty={<p className="text-[12.5px] text-sec">No NEAR chats in this session yet.</p>}
              renderItem={(chat) => {
                const turns = extractNearTraceTurns(chat), exported = exportedById.get(chat.id.toLowerCase()), title = chatTitle(chat);
                return (
                  <ItemRow
                    key={chat.id} className="px-3 py-2" primary={title}
                    badge={<StatusPill tone={exported ? "green" : "neutral"}>{exported ? "Exported" : "Not exported"}</StatusPill>}
                    secondary={
                      <span className="tabular-nums text-muted">
                        {plural(turns.length, "turn", "turns")}
                        {exported ? ` · ${formatBytes(exported.bytes)}` : ""}
                      </span>
                    }
                    actions={<>
                      <button
                        type="button"
                        disabled={act.busy || !turns.length}
                        className="cloak-btn-secondary"
                        onClick={() =>
                          void act.run(
                            () =>
                              cloakIpc.exportNearTrace(
                                chat.id,
                                chat.messages[0]?.model ?? "",
                                chat.created,
                                turns
                              ),
                            `Exported NEAR trace for "${title}"`
                          )
                        }
                      >
                        {exported ? "Update" : "Export"}
                      </button>
                      {exported && (
                        <InlineConfirmButton
                          label={<Trash2 aria-hidden="true" className="h-3.5 w-3.5" />}
                          confirmLabel="Remove"
                          busy={act.busy}
                          className="cloak-btn-secondary inline-flex items-center justify-center px-2"
                          onConfirm={() =>
                            act.run(
                              () => cloakIpc.removeNearTrace(chat.id),
                              "Removed exported trace"
                            )
                          }
                        />
                      )}
                    </>}
                  />
                );
              }}
            />
          </div>
        ) : (
          <div className="space-y-3.5">
            <MetricStrip cols="grid-cols-2 sm:grid-cols-3" items={[{ label: "Calls", value: formatInt(insights.calls) }, { label: "Route", value: "NEAR TEE" }, { label: "Traces Exported", value: formatInt(snapshot?.exported.length ?? 0) }, { label: "Input Tokens", value: formatInt(insights.inputTokens) }, { label: "Output Tokens", value: formatInt(insights.outputTokens) }, { label: "Top Model", value: insights.topModel.split("/").pop() ?? "None" }]} />
            <div className="space-y-1.5">
              <p className="text-[12.5px] font-semibold">Recent NEAR sessions</p>
              {!insights.sessions.length ? <p className="text-[12px] text-sec">No NEAR sessions yet.</p> : (
                <div className="max-h-[240px] divide-y divide-hairline overflow-y-auto rounded-[8px] border border-hairline bg-subtle">
                  {insights.sessions.map((s) => (
                    <button key={s.id} type="button" disabled={!onOpenChat} onClick={() => { onOpenChat?.(s.id); onClose(); }} className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left transition-colors hover:bg-hover disabled:cursor-default">
                      <div className="min-w-0 flex-1"><p className="truncate text-[12.5px] font-medium" title={s.title}>{s.title}</p><p className="truncate text-[11px] tabular-nums text-muted">{s.model.split("/").pop()} · {plural(s.turns, "turn", "turns")} · {formatInt(s.inTok)} in / {formatInt(s.outTok)} out</p></div>
                      {s.exported && <StatusPill tone="green">Trace</StatusPill>}
                    </button>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}
        <StatusNote error={act.error} />
      </div>
    </Modal>
  );
}
