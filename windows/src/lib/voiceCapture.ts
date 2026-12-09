import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { cloakIpc } from "./ipc";
import { mergeDictation } from "./voiceText";

async function encodeAudioBytesToWav(rawBytes: ArrayBuffer): Promise<Uint8Array> {
  const input = await new OfflineAudioContext(1, 1, 16000).decodeAudioData(rawBytes.slice(0));
  const offline = new OfflineAudioContext(1, Math.max(1, Math.ceil(input.duration * 16000)), 16000), src = offline.createBufferSource();
  src.buffer = input; src.connect(offline.destination); src.start();
  const samples = (await offline.startRendering()).getChannelData(0), wav = new Uint8Array(44 + samples.length * 2), view = new DataView(wav.buffer), enc = new TextEncoder();
  wav.set(enc.encode("RIFF"), 0); wav.set(enc.encode("WAVEfmt "), 8); wav.set(enc.encode("data"), 36);
  for (const [off, val, b] of [[4, wav.length - 8, 32], [16, 16, 32], [20, 1, 16], [22, 1, 16], [24, 16000, 32], [28, 32000, 32], [32, 2, 16], [34, 16, 16], [40, samples.length * 2, 32]] as const)
    if (b === 32) view.setUint32(off, val, true); else view.setUint16(off, val, true);
  samples.forEach((v, i) => view.setInt16(44 + i * 2, Math.round(Math.min(1, Math.max(-1, v)) * 32767), true));
  return wav;
}

export async function decodeAudioFileToWav(file: File): Promise<Uint8Array> {
  const buf = await file.arrayBuffer();
  try { return await encodeAudioBytesToWav(buf); } catch {
    const hdr = new TextDecoder().decode(new Uint8Array(buf, 0, Math.min(12, buf.byteLength)));
    if (hdr.startsWith("RIFF") && hdr.includes("WAVE")) return new Uint8Array(buf);
    throw new Error("Cloak couldn't read that audio or video file. Try WAV, MP3, M4A, or WebM.");
  }
}

export async function recordVoice(onAudio: (wav: Uint8Array) => void, onEnd: (error?: string) => void, onPart?: (recorded: Blob) => void) {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  let recorder: MediaRecorder, discard = false, maxDuration = 0;
  try { recorder = new MediaRecorder(stream); } catch (e) { stream.getTracks().forEach((t) => t.stop()); throw e; }
  const chunks: Blob[] = [];
  const stop = (keep: boolean) => { clearTimeout(maxDuration); if (!keep) discard = true; if (recorder.state !== "inactive") recorder.stop(); stream.getTracks().forEach((t) => t.stop()); };
  recorder.ondataavailable = (ev) => { if (ev.data.size) chunks.push(ev.data); if (recorder.state === "recording") onPart?.(new Blob(chunks, { type: recorder.mimeType })); };
  recorder.onerror = () => { stop(false); onEnd("The microphone stopped. Try again or import an audio file."); };
  recorder.onstop = async () => {
    clearTimeout(maxDuration);
    if (discard) { onEnd(); return; }
    try { const wav = await encodeAudioBytesToWav(await new Blob(chunks, { type: recorder.mimeType }).arrayBuffer()); if (!discard) onAudio(wav); }
    catch { onEnd("Cloak couldn't read the recording. Try again or import a WAV file."); }
  };
  maxDuration = window.setTimeout(() => stop(true), 300_000);
  recorder.start(2_000);
  return stop;
}

export interface DictationHandlers { onStart?: () => void; draft: () => string; onDraft: (text: string, done: boolean) => void; onNoSpeech: () => void; onError: (message: string) => void; }
export function useDictation(handlers: DictationHandlers) {
  const [dictating, setDictating] = useState(false), [transcribing, setTranscribing] = useState(false);
  const stopRef = useRef<((keep: boolean) => void) | null>(null), txRef = useRef(false), startingRef = useRef(false), stoppingRef = useRef(false), session = useRef(0), reading = useRef<Promise<void> | null>(null), latest = useRef(handlers);
  useLayoutEffect(() => { latest.current = handlers; });
  const setTx = (v: boolean) => { txRef.current = v; setTranscribing(v); };
  const cancel = useCallback(() => { session.current += 1; startingRef.current = false; stoppingRef.current = false; stopRef.current?.(false); stopRef.current = null; setDictating(false); setTx(false); }, []);

  const toggle = useCallback(async () => {
    if (txRef.current || startingRef.current) return;
    if (stopRef.current) { stoppingRef.current = true; setTx(true); stopRef.current(true); stopRef.current = null; setDictating(false); return; }
    const mine = ++session.current, cur = () => session.current === mine;
    const reads = <T,>(w: Promise<T>) => { const end = () => { reading.current = null; }; reading.current = w.then(end, end); return w; };
    let prefix = latest.current.draft(), emitted = prefix, heard = "", skip = 0;
    const show = (text: string, done: boolean) => {
      const live = latest.current.draft();
      if (live !== emitted) { prefix = live; skip = heard.match(/\S+/gu)?.length ?? 0; }
      heard = text; emitted = mergeDictation(prefix, (text.trim().match(/\S+\s*/gu) ?? []).slice(skip).join("")); latest.current.onDraft(emitted, done);
    };
    startingRef.current = true; stoppingRef.current = false;
    latest.current.onStart?.();
    try {
      const stop = await recordVoice(
        async (wav) => {
          if (!cur()) return;
          stoppingRef.current = true; stopRef.current = null; setDictating(false); setTx(true); await reading.current;
          if (!cur()) return;
          try { const t = await reads(cloakIpc.transcribeVoiceWav(wav)); if (cur()) { if (t.trim()) show(t, true); else latest.current.onNoSpeech(); } }
          catch (err) { if (cur()) latest.current.onError(String(err)); } finally { if (cur()) setTx(false); }
        },
        (err) => { if (!cur()) return; session.current += 1; stoppingRef.current = false; stopRef.current = null; setDictating(false); setTx(false); if (err) latest.current.onError(err); },
        (rec) => { if (cur() && !stoppingRef.current && !reading.current) void reads(rec.arrayBuffer().then(encodeAudioBytesToWav).then((w) => cloakIpc.transcribeVoiceWav(w)).then((t) => { if (cur() && !stoppingRef.current && t.trim()) show(t, false); }).catch(() => {})); },
      );
      if (!cur()) { stop(false); return; }
      stopRef.current = stop; setDictating(true);
    } catch (err) { if (cur()) latest.current.onError(String(err)); }
    finally { startingRef.current = false; }
  }, []);
  useEffect(() => cancel, [cancel]);
  return { dictating, transcribing, toggle, cancel };
}
