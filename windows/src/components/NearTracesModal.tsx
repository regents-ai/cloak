import { useCallback, useEffect, useMemo, useState } from "react";
import { Check, Copy, Download, FolderOpen, Trash2 } from "lucide-react";
import type { NearTraceTurnInput, NearTracesSnapshotDto } from "../types/cloak";
import type { Chat } from "../lib/chatHistory";
import { chatTitle } from "../lib/chatHistory";
import { cloakIpc, plural } from "../lib/ipc";
import { Modal, SegmentedControl, StatusPill, Switch } from "./Controls";

/**
 * Answered turns of a saved NEAR chat, each with the message exactly as NEAR received it,
 * never the words as typed (`NearTraceExporter.swift`, `turn.sent`).
 */
export function extractNearTraceTurns(chat: Chat): NearTraceTurnInput[] {
  if (!chat.stored) return [];
  const turns: NearTraceTurnInput[] = [];
  for (let i = 0; i < chat.messages.length; i++) {
    const msg = chat.messages[i];
    const reply = chat.messages[i + 1];
    const sent = reply?.sentRequest?.message ?? "";
    if (
      msg.role === "user" &&
      reply?.role === "assistant" &&
      !reply.blocked &&
      !reply.failure &&
      sent.trim() !== "" &&
      reply.text.trim() !== ""
    ) {
      turns.push({ sent, answer: reply.text });
    }
  }
  return turns;
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

interface NearTracesModalProps {
  open: boolean;
  chats: Chat[];
  onOpenChat?: (chatId: string) => void;
  onAnnounce: (msg: string) => void;
  onClose: () => void;
}

export function NearTracesModal({
  open,
  chats,
  onOpenChat,
  onAnnounce,
  onClose,
}: NearTracesModalProps) {
  const [tab, setTab] = useState<"traces" | "insights">("traces");
  const [snapshot, setSnapshot] = useState<NearTracesSnapshotDto | null>(null);
  const [busy, setBusy] = useState(false);
  const [copiedPath, setCopiedPath] = useState(false);
  const [confirmDisable, setConfirmDisable] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    try {
      setSnapshot(await cloakIpc.listNearTraces());
    } catch (err) {
      setError(String(err));
    }
  }, []);

  useEffect(() => {
    if (open) {
      setError(null);
      setConfirmDisable(false);
      void load();
    }
  }, [open, load]);

  const nearChats = useMemo(
    () => chats.filter((c) => !c.unreadable && c.messages[0]?.route === "near"),
    [chats]
  );

  const exportedById = useMemo(() => {
    const map = new Map<string, NearTracesSnapshotDto["exported"][number]>();
    snapshot?.exported.forEach((f) => map.set(f.chatId.toLowerCase(), f));
    return map;
  }, [snapshot]);

  const insights = useMemo(() => {
    let calls = 0;
    let inputTokens = 0;
    let outputTokens = 0;
    const models = new Set<string>();
    const sessions = nearChats.slice(0, 12).map((chat) => {
      let turns = 0;
      let inTok = 0;
      let outTok = 0;
      for (const m of chat.messages) {
        if (m.role === "assistant" && !m.blocked && !m.failure) {
          turns++;
          calls++;
          if (m.model) models.add(m.model);
          if (m.tokens) {
            inTok += m.tokens.input;
            outTok += m.tokens.output;
            inputTokens += m.tokens.input;
            outputTokens += m.tokens.output;
          }
        }
      }
      return {
        id: chat.id,
        title: chatTitle(chat),
        model: chat.messages[0]?.model ?? "NEAR",
        turns,
        inTok,
        outTok,
        exported: exportedById.has(chat.id.toLowerCase()),
      };
    });
    return {
      calls,
      inputTokens,
      outputTokens,
      modelCount: models.size,
      topModel: [...models][0] ?? "None",
      sessions,
    };
  }, [nearChats, exportedById]);

  const readyToExport = useMemo(
    () =>
      nearChats.filter(
        (c) => !exportedById.has(c.id.toLowerCase()) && extractNearTraceTurns(c).length > 0
      ),
    [nearChats, exportedById]
  );

  const handleToggleShare = async (next: boolean) => {
    if (!next && (snapshot?.exported.length ?? 0) > 0) {
      setConfirmDisable(true);
      return;
    }
    setBusy(true);
    setError(null);
    try {
      setSnapshot(await cloakIpc.setNearShareTraces(next, false));
      onAnnounce(next ? "NEAR trace export enabled" : "NEAR trace export turned off");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const confirmTurnOff = async (deleteFiles: boolean) => {
    setBusy(true);
    setError(null);
    try {
      setSnapshot(await cloakIpc.setNearShareTraces(false, deleteFiles));
      setConfirmDisable(false);
      onAnnounce(deleteFiles ? "Turned off and removed exported traces" : "Turned off trace export");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleExportOne = async (chat: Chat) => {
    const turns = extractNearTraceTurns(chat);
    setBusy(true);
    setError(null);
    try {
      const next = await cloakIpc.exportNearTrace(
        chat.id,
        chat.messages[0]?.model ?? "",
        chat.created,
        turns
      );
      setSnapshot(next);
      onAnnounce(`Exported NEAR trace for "${chatTitle(chat)}"`);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleExportAll = async () => {
    setBusy(true);
    setError(null);
    let count = 0;
    try {
      let latest = snapshot;
      for (const chat of readyToExport) {
        const turns = extractNearTraceTurns(chat);
        if (turns.length === 0) continue;
        latest = await cloakIpc.exportNearTrace(
          chat.id,
          chat.messages[0]?.model ?? "",
          chat.created,
          turns
        );
        count++;
      }
      if (latest) setSnapshot(latest);
      onAnnounce(`Exported ${count} NEAR trace${count === 1 ? "" : "s"}`);
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const handleRemoveOne = async (chatId: string) => {
    setBusy(true);
    setError(null);
    try {
      setSnapshot(await cloakIpc.removeNearTrace(chatId));
      onAnnounce("Removed exported trace");
    } catch (err) {
      setError(String(err));
    } finally {
      setBusy(false);
    }
  };

  const copyFolder = async () => {
    if (!snapshot?.tracesDir) return;
    try {
      await navigator.clipboard.writeText(snapshot.tracesDir);
      setCopiedPath(true);
      window.setTimeout(() => setCopiedPath(false), 1500);
    } catch {
      onAnnounce("Couldn't copy folder path");
    }
  };

  return (
    <Modal
      open={open}
      title="NEAR Traces & Usage"
      subtitle="Opt-in local trace files and NEAR session usage on this PC."
      onClose={onClose}
      maxWidth="max-w-2xl"
    >
      <div className="space-y-4 pt-3">
        <SegmentedControl<"traces" | "insights">
          ariaLabel="NEAR Traces view"
          value={tab}
          onChange={setTab}
          options={[
            { value: "traces", label: "Traces" },
            { value: "insights", label: "Usage" },
          ]}
        />

        {tab === "traces" ? (
          <div className="space-y-3.5">
            <div
              className="flex items-center justify-between gap-3 rounded-[8px] p-3.5"
              style={{
                background: "var(--bg-card-subtle)",
                border: "1px solid var(--border-hairline)",
              }}
            >
              <div>
                <p className="text-[13px] font-medium">Share NEAR traces</p>
                <p className="text-[11.5px]" style={{ color: "var(--text-secondary)" }}>
                  Off by default. Only chats you export are written to this folder on this PC.
                </p>
              </div>
              <Switch
                label="Share NEAR traces"
                disabled={busy}
                checked={Boolean(snapshot?.shareTraces)}
                onChange={(v) => void handleToggleShare(v)}
              />
            </div>

            {confirmDisable && (
              <div
                className="rounded-[8px] p-3 space-y-2 text-[12px]"
                style={{
                  background: "var(--status-amber-bg)",
                  border: "1px solid var(--status-amber-border)",
                }}
              >
                <p className="font-medium">
                  Remove {plural(snapshot?.exported.length ?? 0, "exported trace file", "exported trace files")} from this PC too?
                </p>
                <div className="flex flex-wrap gap-2">
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void confirmTurnOff(true)}
                    className="cloak-btn-danger"
                  >
                    Turn Off &amp; Remove
                  </button>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => void confirmTurnOff(false)}
                    className="cloak-btn-secondary"
                  >
                    Turn Off &amp; Keep Files
                  </button>
                  <button
                    type="button"
                    disabled={busy}
                    onClick={() => setConfirmDisable(false)}
                    className="cloak-btn-secondary"
                  >
                    Cancel
                  </button>
                </div>
              </div>
            )}

            {snapshot && (
              <div
                className="flex flex-wrap items-center justify-between gap-2 rounded-[8px] px-3 py-2 text-[11.5px]"
                style={{
                  background: "var(--bg-card-subtle)",
                  border: "1px solid var(--border-hairline)",
                }}
              >
                <code className="font-mono-cloak min-w-0 flex-1 truncate" style={{ color: "var(--text-secondary)" }}>
                  {snapshot.tracesDir}
                </code>
                <div className="flex shrink-0 items-center gap-1.5">
                  <button type="button" onClick={() => void copyFolder()} className="cloak-btn-secondary inline-flex items-center gap-1">
                    {copiedPath ? <Check aria-hidden="true" className="h-3 w-3" /> : <Copy aria-hidden="true" className="h-3 w-3" />}
                    {copiedPath ? "Copied" : "Copy"}
                  </button>
                  <button
                    type="button"
                    onClick={() => void cloakIpc.openNearTracesFolder().catch((e) => setError(String(e)))}
                    className="cloak-btn-secondary inline-flex items-center gap-1"
                  >
                    <FolderOpen aria-hidden="true" className="h-3 w-3" />
                    Open
                  </button>
                </div>
              </div>
            )}

            <div className="flex items-center justify-between gap-2">
              <p className="text-[12.5px] font-semibold">
                NEAR chats ({nearChats.length}) · {snapshot?.exported.length ?? 0} exported
              </p>
              {readyToExport.length > 0 && (
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleExportAll()}
                  className="cloak-btn-secondary inline-flex items-center gap-1"
                >
                  <Download aria-hidden="true" className="h-3.5 w-3.5" />
                  Export All ({readyToExport.length})
                </button>
              )}
            </div>

            {nearChats.length === 0 ? (
              <p className="text-[12.5px]" style={{ color: "var(--text-secondary)" }}>
                No NEAR chats in this session yet.
              </p>
            ) : (
              <div
                className="max-h-[260px] divide-y overflow-y-auto rounded-[8px]"
                style={{
                  border: "1px solid var(--border-hairline)",
                  background: "var(--bg-card-subtle)",
                }}
              >
                {nearChats.map((chat) => {
                  const turns = extractNearTraceTurns(chat);
                  const exported = exportedById.get(chat.id.toLowerCase());
                  return (
                    <div
                      key={chat.id}
                      className="flex flex-wrap items-center justify-between gap-2 px-3 py-2"
                      style={{ borderColor: "var(--border-hairline)" }}
                    >
                      <div className="min-w-0 flex-1">
                        <div className="flex items-center gap-2">
                          <span className="truncate text-[12.5px] font-medium">{chatTitle(chat)}</span>
                          <StatusPill tone={exported ? "green" : "neutral"}>
                            {exported ? "Exported" : "Not exported"}
                          </StatusPill>
                        </div>
                        <p className="text-[11px] tabular-nums" style={{ color: "var(--text-muted)" }}>
                          {turns.length} turn{turns.length === 1 ? "" : "s"}
                          {exported ? ` · ${formatBytes(exported.bytes)}` : ""}
                        </p>
                      </div>
                      <div className="flex shrink-0 items-center gap-1.5">
                        <button
                          type="button"
                          disabled={busy || turns.length === 0}
                          onClick={() => void handleExportOne(chat)}
                          className="cloak-btn-secondary"
                        >
                          {exported ? "Update" : "Export"}
                        </button>
                        {exported && (
                          <button
                            type="button"
                            disabled={busy}
                            aria-label="Remove exported trace"
                            onClick={() => void handleRemoveOne(chat.id)}
                            className="cloak-btn-secondary inline-flex items-center justify-center px-2"
                          >
                            <Trash2 aria-hidden="true" className="h-3.5 w-3.5" />
                          </button>
                        )}
                      </div>
                    </div>
                  );
                })}
              </div>
            )}
          </div>
        ) : (
          <div className="space-y-3.5">
            <div className="grid gap-2.5 sm:grid-cols-3 tabular-nums">
              <StatTile label="Calls" value={String(insights.calls)} />
              <StatTile label="Route" value="NEAR TEE" />
              <StatTile label="Traces Exported" value={String(snapshot?.exported.length ?? 0)} />
              <StatTile label="Input Tokens" value={insights.inputTokens.toLocaleString()} />
              <StatTile label="Output Tokens" value={insights.outputTokens.toLocaleString()} />
              <StatTile label="Top Model" value={insights.topModel.split("/").pop() ?? "None"} />
            </div>

            <div className="space-y-1.5">
              <p className="text-[12.5px] font-semibold">Recent NEAR sessions</p>
              {insights.sessions.length === 0 ? (
                <p className="text-[12px]" style={{ color: "var(--text-secondary)" }}>
                  No NEAR sessions yet.
                </p>
              ) : (
                <div
                  className="max-h-[240px] divide-y overflow-y-auto rounded-[8px]"
                  style={{
                    border: "1px solid var(--border-hairline)",
                    background: "var(--bg-card-subtle)",
                  }}
                >
                  {insights.sessions.map((s) => (
                    <button
                      key={s.id}
                      type="button"
                      disabled={!onOpenChat}
                      onClick={() => {
                        onOpenChat?.(s.id);
                        onClose();
                      }}
                      className="flex w-full items-center justify-between gap-2 px-3 py-2 text-left transition-colors hover:bg-[var(--bg-hover)] disabled:cursor-default"
                      style={{ borderColor: "var(--border-hairline)" }}
                    >
                      <div className="min-w-0 flex-1">
                        <p className="truncate text-[12.5px] font-medium">{s.title}</p>
                        <p className="truncate text-[11px] tabular-nums" style={{ color: "var(--text-muted)" }}>
                          {s.model.split("/").pop()} · {s.turns} turn{s.turns === 1 ? "" : "s"} · {s.inTok.toLocaleString()} in / {s.outTok.toLocaleString()} out
                        </p>
                      </div>
                      {s.exported && <StatusPill tone="green">Trace</StatusPill>}
                    </button>
                  ))}
                </div>
              )}
            </div>
          </div>
        )}

        {error && (
          <p role="alert" className="text-[12px]" style={{ color: "var(--status-red)" }}>
            {error}
          </p>
        )}

        <div className="flex justify-end pt-1">
          <button type="button" onClick={onClose} className="cloak-btn-primary">
            Done
          </button>
        </div>
      </div>
    </Modal>
  );
}

function StatTile({ label, value }: { label: string; value: string }) {
  return (
    <div
      className="rounded-[8px] px-3 py-2"
      style={{
        background: "var(--bg-card-subtle)",
        border: "1px solid var(--border-hairline)",
      }}
    >
      <p className="text-[11px]" style={{ color: "var(--text-muted)" }}>
        {label}
      </p>
      <p className="mt-0.5 truncate text-[14px] font-semibold">{value}</p>
    </div>
  );
}
