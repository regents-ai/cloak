import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { cloakIpc } from "./ipc";
import { mergeDictation } from "./voiceText";

export async function encodeAudioBytesToWav(rawBytes: ArrayBuffer): Promise<Uint8Array> {
  const input = await new OfflineAudioContext(1, 1, 16000).decodeAudioData(rawBytes.slice(0));
  const offline = new OfflineAudioContext(1, Math.max(1, Math.ceil(input.duration * 16000)), 16000);
  const src = offline.createBufferSource();
  src.buffer = input; src.connect(offline.destination); src.start();
  const samples = (await offline.startRendering()).getChannelData(0);
  const wav = new Uint8Array(44 + samples.length * 2), view = new DataView(wav.buffer), enc = new TextEncoder();
  wav.set(enc.encode("RIFF"), 0); view.setUint32(4, wav.length - 8, true);
  wav.set(enc.encode("WAVEfmt "), 8); view.setUint32(16, 16, true); view.setUint16(20, 1, true);
  view.setUint16(22, 1, true); view.setUint32(24, 16000, true); view.setUint32(28, 32000, true);
  view.setUint16(32, 2, true); view.setUint16(34, 16, true);
  wav.set(enc.encode("data"), 36); view.setUint32(40, samples.length * 2, true);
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
  let recorder: MediaRecorder;
  try { recorder = new MediaRecorder(stream); } catch (e) { stream.getTracks().forEach((t) => t.stop()); throw e; }
  let discard = false;
  const chunks: Blob[] = [];
  recorder.ondataavailable = (ev) => {
    if (ev.data.size) chunks.push(ev.data);
    if (recorder.state === "recording") onPart?.(new Blob(chunks, { type: recorder.mimeType }));
  };
  const stop = (keep: boolean) => {
    if (!keep) discard = true;
    if (recorder.state !== "inactive") recorder.stop();
    stream.getTracks().forEach((t) => t.stop());
  };
  const maxDuration = window.setTimeout(() => stop(true), 300_000);
  recorder.onerror = () => { stop(false); onEnd("The microphone stopped. Try again or import an audio file."); };
  recorder.onstop = async () => {
    clearTimeout(maxDuration);
    if (discard) { onEnd(); return; }
    try {
      const wav = await encodeAudioBytesToWav(await new Blob(chunks, { type: recorder.mimeType }).arrayBuffer());
      if (!discard) onAudio(wav);
    } catch { onEnd("Cloak couldn't read the recording. Try again or import a WAV file."); }
  };
  recorder.start(2_000);
  return stop;
}

export interface DictationHandlers {
  onStart?: () => void; draft: () => string; onDraft: (text: string, done: boolean) => void;
  onNoSpeech: () => void; onError: (message: string) => void;
}

const afterWords = (text: string, count: number) => (text.trim().match(/\S+\s*/gu) ?? []).slice(count).join("");

export function useDictation(handlers: DictationHandlers) {
  const [dictating, setDictating] = useState(false);
  const [transcribing, setTranscribing] = useState(false);
  const stopRef = useRef<((keep: boolean) => void) | null>(null);
  const session = useRef(0), reading = useRef<Promise<void> | null>(null), latest = useRef(handlers);
  useLayoutEffect(() => { latest.current = handlers; });

  const cancel = useCallback(() => {
    session.current += 1; stopRef.current?.(false); stopRef.current = null;
    setDictating(false); setTranscribing(false);
  }, []);

  const toggle = useCallback(async () => {
    if (stopRef.current) { stopRef.current(true); stopRef.current = null; setDictating(false); return; }
    const mine = ++session.current, current = () => session.current === mine;
    const reads = <T,>(work: Promise<T>) => { const end = () => { reading.current = null; }; reading.current = work.then(end, end); return work; };
    let prefix = latest.current.draft(), emitted = prefix, heard = "", skip = 0;
    const show = (text: string, done: boolean) => {
      const live = latest.current.draft();
      if (live !== emitted) { prefix = live; skip = heard.match(/\S+/gu)?.length ?? 0; }
      heard = text; emitted = mergeDictation(prefix, afterWords(text, skip)); latest.current.onDraft(emitted, done);
    };
    latest.current.onStart?.();
    try {
      const stop = await recordVoice(
        async (wav) => {
          if (!current()) return;
          stopRef.current = null; setDictating(false); setTranscribing(true);
          await reading.current;
          if (!current()) return;
          try {
            const text = await reads(cloakIpc.transcribeVoiceWav(wav));
            if (!current()) return;
            if (text.trim()) show(text, true); else latest.current.onNoSpeech();
          } catch (err) { if (current()) latest.current.onError(String(err)); }
          finally { if (current()) setTranscribing(false); }
        },
        (err) => {
          if (!current()) return;
          session.current += 1; stopRef.current = null; setDictating(false);
          if (err) latest.current.onError(err);
        },
        (recorded) => {
          if (!current() || reading.current) return;
          void reads(recorded.arrayBuffer().then(encodeAudioBytesToWav).then((w) => cloakIpc.transcribeVoiceWav(w))
            .then((t) => { if (current() && t.trim()) show(t, false); }).catch(() => {}));
        },
      );
      if (!current()) { stop(false); return; }
      stopRef.current = stop; setDictating(true);
    } catch (err) { if (current()) latest.current.onError(String(err)); }
  }, []);

  useEffect(() => cancel, [cancel]);
  return { dictating, transcribing, toggle, cancel };
}
