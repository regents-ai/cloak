import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";

export type Recipe = {title: string; phrases: string[]};
type Preview = {id: string; message: string; model: string; tor: boolean; requireSignature: boolean};

export function RecipeDraftView({onSaved}: {onSaved: (recipe: Recipe) => Promise<void>}) {
  const [brief, setBrief] = useState("");
  const [preview, setPreview] = useState<Preview | null>(null);
  const [draft, setDraft] = useState<Recipe | null>(null);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState("");
  async function run(job: () => Promise<void>) {
    setBusy(true); setMessage("");
    try { await job(); }
    catch (error) { setMessage(String(error)); }
    finally { setBusy(false); }
  }
  return <details className="cloak-card space-y-3 p-5">
    <summary className="cursor-pointer font-semibold">Draft a recipe with NEAR</summary>
    <label className="block space-y-1"><span>Recipe brief</span>
      <textarea className="cloak-input" value={brief} disabled={busy} maxLength={2000}
        onChange={e => { setBrief(e.target.value); setPreview(null); setDraft(null); setMessage(""); }} />
    </label>
    <button className="cloak-btn-secondary" disabled={busy || !brief.trim()} onClick={() => run(async () => {
      setDraft(null); setPreview(null);
      setPreview(await invoke<Preview>("recipe_review", {brief}));
    })}>Review outgoing message</button>
    {preview && <section aria-label="Outgoing recipe request" className="space-y-2">
      <p>NEAR · {preview.model} · {preview.tor ? "Through Tor" : "Direct connection"}{preview.requireSignature ? " · Signature required" : ""}</p>
      <pre className="whitespace-pre-wrap break-words text-sm">{preview.message}</pre>
      <button className="cloak-btn-primary" disabled={busy} onClick={() => run(async () => {
        setPreview(null);
        setDraft(await invoke<Recipe>("recipe_send", {id:preview.id, brief}));
      })}>Send reviewed message</button>
    </section>}
    {draft && <section aria-label="Review recipe" className="space-y-2">
      <label className="block"><span>Recipe title</span><input className="cloak-input" value={draft.title} maxLength={80}
        onChange={e=>setDraft({...draft,title:e.target.value})}/></label>
      <label className="block"><span>Search phrases, one per line</span><textarea className="cloak-input"
        value={draft.phrases.join("\n")} onChange={e=>setDraft({...draft,phrases:e.target.value.split("\n")})}/></label>
      <button className="cloak-btn-primary" disabled={busy} onClick={()=>run(async()=>{
        await invoke("recipe_save",{recipe:draft});
        await onSaved(draft); setDraft(null); setMessage("Recipe saved on this PC.");
      })}>Save recipe</button>
    </section>}
    <p aria-live="polite">{busy ? "Working…" : message}</p>
  </details>;
}
