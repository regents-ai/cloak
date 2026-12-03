import { useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { RagFolderDto } from "../types/cloak";
import { recordVoice } from "../lib/voiceCapture";
import WindowsMediaSearch from "./WindowsMediaSearch";

type Suggestion = { quote: string; text: string; state: "pending" | "saved" | "dismissed" };
type Note = { id: string; transcript: string; created: string; summary: string; suggestions: Suggestion[] };
const languages = ["English","French","Spanish","German","Italian","Portuguese"];

function VoiceInbox() {
  const [notes, setNotes] = useState<Note[]>([]);
  const [transcript, setTranscript] = useState("");
  const [selected, select] = useState("");
  const [edits, edit] = useState<Record<string,string>>({});
  const [original, showOriginal] = useState(false);
  const [busy, setBusy] = useState(false);
  const [recording, setRecording] = useState(false);
  const [error, setError] = useState("");
  const stop = useRef<((keep: boolean)=>void) | null>(null);
  const alive = useRef(true);
  const draftID = useRef(crypto.randomUUID());
  const input = useRef<HTMLInputElement>(null);
  useEffect(() => {
    alive.current = true;
    invoke<Note[]>("list_voice_notes").then(rows => { if (alive.current) { setNotes(rows); select(rows[0]?.id ?? ""); } })
      .catch(e=>{ if (alive.current) setError(String(e)); });
    return () => { alive.current=false; stop.current?.(false); };
  }, []);
  const active = notes.find(n=>n.id === selected);
  async function run(action: ()=>Promise<void>) {
    setBusy(true); setError("");
    try { await action(); } catch(e){ if(alive.current) setError(String(e)); } finally { if(alive.current) setBusy(false); }
  }
  function transcribe(bytes: Uint8Array) {
    if (!alive.current) return;
    setRecording(false); stop.current = null;
    void run(async () => {
      const result = await invoke<string>("transcribe_voice_wav",bytes);
      if(alive.current) setTranscript(result);
    });
  }
  return <section aria-label="Voice Inbox" className="space-y-4">
    <h2 className="text-xl font-semibold">Voice Inbox</h2>
    <div className="flex flex-wrap gap-2">
      <button className="cloak-btn-secondary" disabled={busy || Boolean(transcript.trim())} onClick={()=> {
        if (recording) { stop.current?.(true); return; }
        void run(async()=>{ const stopper = await recordVoice(transcribe, e=>{ if(alive.current) {setRecording(false); if(e) setError(e);} });
          if(!alive.current) {stopper(false);return;} stop.current=stopper;setRecording(true); });
      }}>{recording ? "Finish recording" : "Record voice note"}</button>
      <button className="cloak-btn-secondary" disabled={busy || recording || Boolean(transcript.trim())} onClick={()=>input.current?.click()}>Import WAV</button>
      <input ref={input} type="file" accept=".wav,audio/wav" hidden aria-label="Voice recording" onChange={async e=>{
        const file=e.target.files?.[0]; e.target.value=""; if(!file) return;
        if(file.size>32*1024*1024){setError("Choose a PCM WAV recording under 32 MB.");return;}
        try {transcribe(new Uint8Array(await file.arrayBuffer()));}catch(e){setError(String(e));}
      }}/>
    </div>
    <label className="block space-y-1"><span>Transcript</span><textarea className="cloak-input block w-full" rows={4} value={transcript}
      placeholder="Record, import audio, or paste a transcript" disabled={busy || recording} onChange={e=>setTranscript(e.target.value)}/></label>
    <button className="cloak-btn-primary" disabled={busy || recording || !transcript.trim()} onClick={()=>run(async()=>{
      const note=await invoke<Note>("save_voice_transcript",{id:draftID.current, transcript});
      setNotes(previous=>[note,...previous.filter(n=>n.id!==note.id)]); select(note.id); showOriginal(false); setTranscript(""); draftID.current=crypto.randomUUID();
    })}>Save transcript</button>
    {notes.length>0 && <label className="block space-y-1"><span>Voice note</span><select className="cloak-input w-full" value={selected} onChange={e=>{select(e.target.value);showOriginal(false);}}>{notes.map(n=><option value={n.id} key={n.id}>{new Date(n.created).toLocaleString()} · {n.transcript.slice(0,48)}</option>)}</select></label>}
    {active && <article className="space-y-3">
      <h3 className="font-semibold">Transcript highlights</h3><p className="whitespace-pre-wrap">{active.summary}</p>
      <h3 className="font-semibold">Suggested tasks</h3>
      {!active.suggestions.length && <p>No action items identified.</p>}
      {active.suggestions.map((item,i)=> {
        const key=active.id + "/" + i;
        const review=(state: Suggestion["state"])=>run(async()=>{
          const note=await invoke<Note>("review_voice_suggestion",{id:active.id,index:i,state,text:edits[key]??item.text});
          setNotes(previous=>previous.map(n=>n.id===note.id?note:n));
        });
        return <div className="space-y-2 rounded border p-3" key={key}>
          {item.state==="pending" ? <><label className="block"><span>Suggested task</span><input className="cloak-input w-full" value={edits[key]??item.text} onChange={e=>edit(previous=>({...previous,[key]:e.target.value}))}/></label>
            <div className="flex gap-2"><button className="cloak-btn-primary" disabled={busy || !(edits[key]??item.text).trim()} onClick={()=>review("saved")}>Save task</button>
            <button className="cloak-btn-secondary" disabled={busy} onClick={()=>review("dismissed")}>Dismiss</button></div></> :
            <p><strong>{item.state==="saved" ? "Saved" : "Dismissed"}</strong> · {item.text}</p>}
        </div>;
      })}
      <button className="cloak-btn-secondary" onClick={()=>showOriginal(v=>!v)}>{original ? "Hide original transcript" : "Open original transcript"}</button>
      {original && <section aria-label="Original transcript" className="whitespace-pre-wrap rounded border p-3">{active.transcript}</section>}
    </article>}
    {busy && <p role="status">Working on this device…</p>}{error && <p role="alert">{error}</p>}
  </section>;
}

function Translate() {
  const [from,setFrom]=useState("English"), [to,setTo]=useState("French");
  const [text,edit]=useState(""), [result,show]=useState(""), [error,fail]=useState(""), [busy,wait]=useState(false);
  return <section aria-label="Offline translation" className="space-y-3"><h2 className="text-xl font-semibold">Offline translation</h2>
    <p>Uses the instruction model running in Local Models.</p>
    <div className="flex gap-3">{(["From","To"] as const).map(k=><label key={k}>{k}<select className="cloak-input block" disabled={busy} value={k==="From"?from:to} onChange={e=>{(k==="From"?setFrom:setTo)(e.target.value);show("");fail("");}}>
      {languages.map(l=><option key={l}>{l}</option>)}</select></label>)}</div>
    <label className="block"><span>Text to translate</span><textarea className="cloak-input w-full" rows={4} disabled={busy} value={text} onChange={e=>{edit(e.target.value);show("");fail("");}}/></label>
    <button className="cloak-btn-primary" disabled={busy || !text.trim() || from===to} onClick={async()=>{
      wait(true);show("");fail(""); try{show(await invoke<string>("translate_workspace_text",{text,from,to}));}catch(e){fail(String(e));}finally{wait(false);}
    }}>{busy ? "Translating…" : "Translate offline"}</button>
    {result && <section aria-label="Translation" className="whitespace-pre-wrap rounded border p-3">{result}</section>}{error && <p role="alert">{error}</p>}
  </section>;
}

export default function WindowsWorkspaceTools({folders}: {folders: RagFolderDto[]}) {
  const tabs=["Voice Inbox","Translate","Media Search"] as const;
  const [current,select]=useState<typeof tabs[number]>("Voice Inbox");
  return <div className="mx-auto max-w-[820px] space-y-5 pb-8">
    <h1 className="text-2xl font-semibold">Workspace tools</h1>
    <nav aria-label="Workspace tools" className="flex flex-wrap gap-2">{tabs.map(tab=><button key={tab} className={current===tab?"cloak-btn-primary":"cloak-btn-secondary"} aria-pressed={current===tab} onClick={()=>select(tab)}>{tab}</button>)}</nav>
    {current==="Voice Inbox" ? <VoiceInbox/> : current==="Translate" ? <Translate/> : <WindowsMediaSearch folders={folders}/>}
  </div>;
}
