import { useRef, useState } from "react";
import { Settings } from "lucide-react";
import { StatusPill } from "../components/Controls";
import { AlertBanner, SectionCard, SubtlePanel } from "../components/primitives";
import { useCopyText, useQuoteCountdown } from "../lib/hooks";
import { brief, cents, compare, gpus, initialDraft, quoteFormat, readDraft, requestIssue, tabs, usd, validHours, type Draft, type Quote } from "../lib/arkhai";
import { SECURITY_PROFILE_META, type AppStateSnapshot } from "../types/cloak";

interface Props {
  state: AppStateSnapshot;
  chatAvailable: boolean;
  openChat: (brief: string) => void;
  onAnnounce: (text: string) => void;
}

export function ArkhaiView(props: Props) {
  const { securityProfile, activeProjectId } = props.state;
  const storageKey = "cloak.arkhai.v1." + securityProfile + "." + (activeProjectId ?? "global");
  return <Planner key={storageKey} storageKey={storageKey} {...props} />;
}

function QuoteSummary({ quote }: { quote: Quote }) {
  return (
    <div className="min-w-0 space-y-1">
      {quote.id > 0 && <p dir="ltr" className="font-medium">Row {quote.id}{quote.reference && <> · <bdi>{quote.reference}</bdi></>}</p>}
      {quote.total !== undefined && <><p dir="ltr" className="font-semibold tabular-nums">{usd(quote.total)} total</p>
        <p dir="ltr" className="text-sec tabular-nums">{quote.detail}</p></>}
      {quote.reason && <p dir="auto" className="text-sec">Excluded · {quote.reason}</p>}
    </div>
  );
}

const fields = "grid gap-3 grid-cols-[repeat(auto-fit,minmax(min(100%,9rem),1fr))]";
const label = "flex min-w-0 flex-col gap-1 font-medium";
const row = "flex flex-wrap items-center justify-between gap-2";
const unknowns = "Availability, delivery, preemption and settlement are unverified.";

function Planner({ state, storageKey, chatAvailable, openChat, onAnnounce }: Props & { storageKey: string }) {
  const [saved, setSaved] = useState(() => {
    try { return { draft: readDraft(storageKey), error: "", unreadable: false }; }
    catch { return { draft: initialDraft, unreadable: true, error: "Cloak couldn’t load this draft. Clear it in Settings to start again." }; }
  });
  const [settings, setSettings] = useState(false), [confirming, setConfirming] = useState(false);
  const activeTab = useRef<HTMLButtonElement>(null);
  const [pasteRejected, setPasteRejected] = useState(false);
  const [notice, setNotice] = useState("");
  const { copy } = useCopyText(onAnnounce);
  const { draft, error } = saved;
  const project = state.projectProfiles.find((p) => p.id === state.activeProjectId);
  const issue = requestIssue(draft);
  const quotes = compare(draft, Date.now());
  const selected = quotes.find((q) => q.id === draft.review);
  const text = brief(draft, quotes);
  const rate = cents(draft.floor);
  const nextExpiry = Math.min(...quotes.map((q) => q.expiry ?? Infinity));
  useQuoteCountdown(!settings && draft.tab !== "Sell" && Number.isFinite(nextExpiry) ? nextExpiry / 1000 : null);

  function save(next: Draft, clear = false) {
    try {
      if (clear) localStorage.removeItem(storageKey);
      else localStorage.setItem(storageKey, JSON.stringify(next));
      setSaved({ draft: next, error: "", unreadable: false });
      return true;
    } catch {
      if (clear) setSaved({ ...saved, error: "Couldn’t clear this draft. Check your storage and try again." });
      else setSaved({ draft: next, unreadable: false, error: "Cloak couldn’t save this change. It may be lost when you leave." });
      return false;
    }
  }

  function edit(patch: Partial<Draft>) {
    if (patch.quotes !== undefined && new TextEncoder().encode(patch.quotes).length > 4096) {
      setPasteRejected(true);
      return;
    }
    if (patch.quotes !== undefined) setPasteRejected(false);
    else if (Object.values(patch).some((v) => typeof v === "string" && new TextEncoder().encode(v).length > 16)) {
      setNotice("Entry rejected. Use up to 16 characters per number. Use digits 0–9 and a period for decimals.");
      return;
    }
    const reset = draft.review !== null && draft.tab === "Market";
    setNotice(reset ? "Terms changed. Choose a quote again to review it." : "");
    save({ ...draft, ...patch, review: reset ? null : draft.review });
  }

  function show(tab: Draft["tab"], review = draft.review) {
    setNotice("");
    setPasteRejected(false);
    save({ ...draft, tab, review });
    if (tab !== draft.tab) requestAnimationFrame(() => activeTab.current?.focus());
    onAnnounce("Arkhai SCM · " + tab);
  }

  function handoff(toChat: boolean) {
    if (text !== brief(draft, compare(draft, Date.now()))) {
      setNotice("A quote expired. Check the updated brief.");
      return;
    }
    if (toChat) openChat(text);
    else void copy(text, "review brief");
  }

  function numberField(key: "count" | "hours" | "ceiling" | "floor" | "sellHours", title: string, placeholder = "") {
    return <label className={label}>{title}
      <input className="cloak-input min-w-0 tabular-nums" dir="ltr" placeholder={placeholder}
        inputMode={key === "ceiling" || key === "floor" ? "decimal" : "numeric"}
        value={draft[key]} onChange={(event) => edit({ [key]: event.target.value })} />
    </label>;
  }

  const market = <button className="cloak-btn-secondary" onClick={() => show("Market")}>Open Market</button>;
  const prepare = <button className="cloak-btn-secondary" onClick={() => show("Agents & activity")}>Prepare review brief</button>;
  return (
    <div className="min-w-0 space-y-3 text-[13px] [overflow-wrap:anywhere]">
      <div className={row}>
        <div className="flex min-w-0 flex-wrap items-center gap-2">
          <h2 className="text-[15px] font-semibold">Arkhai SCM</h2>
          <StatusPill tone="neutral">Local draft</StatusPill>
          <span className="text-sec">{SECURITY_PROFILE_META[state.securityProfile].title}{state.offlineSessionEnforced && " · Offline"}</span>
        </div>
        <button className="cloak-btn-secondary inline-flex items-center gap-1.5" aria-expanded={settings}
          onClick={() => { setSettings(!settings); setConfirming(false); setPasteRejected(false); setNotice(""); }}>
          <Settings aria-hidden="true" size={14} />{settings ? "Done" : "Settings"}
        </button>
      </div>
      {error && <AlertBanner tone="err" title={error} />}
      {notice && <AlertBanner role="status" title={notice} />}
      {settings ? (
        <SectionCard title="Draft storage">
          <p dir="auto">Requests, quotes, reviews and seller estimates stay on this device for <bdi className="font-medium">{project?.name || "No project"}</bdi> in this privacy mode. Enter public terms only.</p>
          <p dir="auto" className="text-sec">No SCM adapter, trusted registry, buyer identity or storefront is connected. Connected Apps have no SCM permissions.</p>
          {draft === initialDraft && !error ? <p dir="auto" className="text-sec">No draft saved in this mode.</p>
            : confirming ? <SubtlePanel className="space-y-2">
            <p dir="auto">Clear this project’s draft in this mode? Copies in Chat and on the clipboard stay separate.</p>
            <div className="flex flex-wrap gap-2">
              <button className="cloak-btn-secondary" onClick={() => setConfirming(false)}>Cancel</button>
              <button className="cloak-btn-danger" onClick={() => {
                if (save(initialDraft, true)) {
                  setConfirming(false); setSettings(false); onAnnounce("Local draft cleared.");
                }
              }}>Clear local draft</button>
            </div>
          </SubtlePanel> : <button className="cloak-btn-danger" onClick={() => setConfirming(true)}>Clear local draft…</button>}
        </SectionCard>
      ) : saved.unreadable ? null : <>
        <div role="group" aria-label="Arkhai SCM sections" className="flex w-fit max-w-full flex-wrap gap-1 rounded-lg border border-hairline bg-subtle p-1">
          {tabs.map((tab) => <button key={tab} ref={draft.tab === tab ? activeTab : null} aria-pressed={draft.tab === tab} onClick={() => show(tab)}
            className={"rounded-md px-3 py-1.5 font-medium transition-none " + (tab === draft.tab ? "bg-cta text-cta-text" : "text-sec hover:bg-hover hover:text-ink")}>{tab}</button>)}
        </div>
        {draft.tab === "Market" && <>
          <SectionCard title="Fixed-term VM" subtitle="One VM · No renewal · Total includes fees">
            <div className={fields}>
              <label className={label}>GPU
                <select className="cloak-input min-w-0" value={draft.gpu} onChange={(e) => edit({ gpu: e.target.value as Draft["gpu"] })}>
                  {gpus.map((gpu) => <option key={gpu}>{gpu}</option>)}
                </select>
              </label>
              {numberField("count", "GPU count", "1")}
              {numberField("hours", "Hours", "2")}
              {numberField("ceiling", "Total limit (USD)", "8.00")}
            </div>
            {issue ? <p dir="auto" role="status" className="text-sec">{issue}</p> : prepare}
          </SectionCard>
          <SectionCard title="Public quotes" subtitle="No registry connected. Paste up to three fixed-term quotes, one per line. Use ? for unknown terms.">
            <label className="block space-y-2">
              <span dir="ltr" className="block font-mono-cloak text-[12px]">{quoteFormat}</span>
              <textarea aria-label="Public VM quotes" className="cloak-input block w-full resize-y font-mono-cloak" dir="ltr" rows={3}
                spellCheck={false} value={draft.quotes} onChange={(e) => edit({ quotes: e.target.value })} />
            </label>
            {pasteRejected && <AlertBanner tone="err" title="Paste rejected">
              <p dir="auto">Use at most 4,096 bytes. The previous draft remains unchanged.</p>
            </AlertBanner>}
            <p dir="auto" className="text-sec">Use USD per whole VM, total fees for the term and a UTC expiry in YYYY-MM-DDTHH:mmZ format. Edits clear your review.</p>
          </SectionCard>
          {quotes.length > 0 && <SectionCard title="Comparison" subtitle={"Sorted by total including fees. " + unknowns}>
            <ul className="divide-y divide-hairline" aria-live="polite">
              {quotes.map((quote) => <li key={quote.id} className={row + " py-3"}>
                <QuoteSummary quote={quote} />
                {!quote.reason && <button className="cloak-btn-secondary" aria-label={"Review quote " + quote.id} onClick={() => {
                  if (quote.expiry! <= Date.now()) setNotice("Quote expired. Get a fresh quote.");
                  else show("My deals", quote.id);
                }}>{draft.review === quote.id ? "Open review" : "Review quote"}</button>}
              </li>)}
            </ul>
          </SectionCard>}
        </>}
        {draft.tab === "My deals" && <SectionCard title="Local review">
          {selected ? <>
            <QuoteSummary quote={selected} />
            {!selected.reason && <p dir="ltr">{draft.count} × {draft.gpu} · {draft.hours} h · {usd(cents(draft.ceiling)!)} limit · No renewal</p>}
            <p dir="auto" className="text-sec">{unknowns}</p>
          </> : <p dir="auto">Choose a matching quote in Market to review its terms here.</p>}
          <div className="flex flex-wrap gap-2">
            {selected && !selected.reason && prepare}
            {selected && <button className="cloak-btn-secondary" onClick={() => show("My deals", null)}>Clear review</button>}
            {market}
          </div>
          <p dir="auto" className="text-sec">A review starts no negotiation, creates no agreement and authorizes no funding or access. Cloak has no delivery, usage or billing records.</p>
        </SectionCard>}
        {draft.tab === "Sell" && <SectionCard title="Seller estimate" subtitle="No storefront connected. This estimate reserves no capacity and publishes no listing.">
          <div className={fields}>
            {numberField("floor", "VM hourly floor (USD)")}
            {numberField("sellHours", "Hours")}
          </div>
          <p dir="auto" role="status" className="font-medium tabular-nums">{rate && validHours(draft.sellHours)
            ? usd(rate * Number(draft.sellHours)) + " gross before fees"
            : "Enter a positive hourly price with up to two decimals and 1–9,999 whole hours."}</p>
        </SectionCard>}
        {draft.tab === "Agents & activity" && <SectionCard title="Review brief">
          {selected && <p dir="auto" role="status" className="font-medium">{selected.reason
            ? "Row " + selected.id + " excluded from this brief. " + selected.reason
            : "Row " + selected.id + " under review · No agreement or payment"}</p>}
          {text ? <>
            <SubtlePanel className="select-text whitespace-pre-wrap"><p dir="ltr">{text}</p></SubtlePanel>
            <p dir="auto" className="text-sec">Only matching terms enter the brief. Seller references stay here. Nothing is sent and no access is granted. Leaving Chat discards unsent edits. Copy them first.</p>
            <div className="flex flex-wrap gap-2">
              <button className="cloak-btn-primary" disabled={!chatAvailable} onClick={() => handoff(true)}>Draft in Local Chat</button>
              <button className="cloak-btn-secondary" onClick={() => handoff(false)}>Copy brief</button>
              {market}
            </div>
            {!chatAvailable && <p dir="auto">Local Chat is busy. Copy the brief or try again when Chat is ready.</p>}
            <p dir="auto" className="text-sec">Paste public quote lines back into Market for comparison.</p>
          </> : <><p dir="auto">Complete the request in Market before preparing a brief.</p>{market}</>}
        </SectionCard>}
      </>}
    </div>
  );
}
