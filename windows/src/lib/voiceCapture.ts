import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { cloakIpc } from "./ipc";

/** Encode an arbitrary audio or video buffer to 16 kHz mono 16-bit PCM WAV for Windows Speech. */
export async function encodeAudioBytesToWav(rawBytes: ArrayBuffer): Promise<Uint8Array> {
  const decoder = new OfflineAudioContext(1, 1, 16000);
  const input = await decoder.decodeAudioData(rawBytes.slice(0));
  const offline = new OfflineAudioContext(1, Math.max(1, Math.ceil(input.duration * 16000)), 16000);
  const source = offline.createBufferSource();
  source.buffer = input;
  source.connect(offline.destination);
  source.start();
  const samples = (await offline.startRendering()).getChannelData(0);
  const wav = new Uint8Array(44 + samples.length * 2);
  const view = new DataView(wav.buffer);
  const tag = (offset: number, s: string) => wav.set(new TextEncoder().encode(s), offset);
  tag(0, "RIFF");
  view.setUint32(4, wav.length - 8, true);
  tag(8, "WAVE");
  tag(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, 16000, true);
  view.setUint32(28, 32000, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  tag(36, "data");
  view.setUint32(40, samples.length * 2, true);
  samples.forEach((value, i) =>
    view.setInt16(44 + i * 2, Math.round(Math.min(1, Math.max(-1, value)) * 32767), true)
  );
  return wav;
}

/** Decode any browser-supported audio/video file (MP3, M4A, WAV, OGG, WebM, MP4) into 16 kHz PCM WAV. */
export async function decodeAudioFileToWav(file: File): Promise<Uint8Array> {
  const buffer = await file.arrayBuffer();
  // Fast path: already a RIFF/WAVE file under 32 MB — still normalize to 16 kHz mono PCM for SAPI reliability.
  try {
    return await encodeAudioBytesToWav(buffer);
  } catch {
    const header = new TextDecoder().decode(new Uint8Array(buffer, 0, Math.min(12, buffer.byteLength)));
    if (header.startsWith("RIFF") && header.includes("WAVE")) {
      return new Uint8Array(buffer);
    }
    throw new Error("Could not decode that audio or video file on this PC. Try WAV, MP3, M4A, or WebM.");
  }
}

/** Convert WebView2's recorded audio into the 16 kHz PCM accepted by Windows Speech. */
export async function recordVoice(onAudio: (wav: Uint8Array) => void, onEnd: (error?: string) => void) {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  let recorder: MediaRecorder;
  try {
    recorder = new MediaRecorder(stream);
  } catch (e) {
    stream.getTracks().forEach((track) => track.stop());
    throw e;
  }
  let discard = false;
  const chunks: Blob[] = [];
  recorder.ondataavailable = (event) => {
    if (event.data.size) chunks.push(event.data);
  };
  const stop = (keep: boolean) => {
    if (!keep) discard = true;
    if (recorder.state !== "inactive") recorder.stop();
    stream.getTracks().forEach((track) => track.stop());
  };
  const maxDuration = window.setTimeout(() => stop(true), 5 * 60_000);
  recorder.onerror = () => {
    stop(false);
    onEnd("The microphone stopped. Try again or import an audio file.");
  };
  recorder.onstop = async () => {
    clearTimeout(maxDuration);
    if (discard) {
      onEnd();
      return;
    }
    try {
      const wav = await encodeAudioBytesToWav(await new Blob(chunks, { type: recorder.mimeType }).arrayBuffer());
      if (!discard) onAudio(wav);
    } catch {
      onEnd("The recording could not be decoded. Try again or import a PCM WAV.");
    }
  };
  recorder.start();
  return stop;
}

export interface DictationHandlers {
  /** Recording starts. */
  onStart?: () => void;
  /** Windows Speech heard these words. */
  onText: (text: string) => void;
  onNoSpeech: () => void;
  onError: (message: string) => void;
}

/**
 * Offline dictation for a message box (`LocalVoice.swift`): records on this PC and transcribes
 * with Windows Speech. Cancelling, or the box going away, stops the microphone, drops the
 * recording, and drops a transcript still on its way, even one started a moment before.
 */
export function useDictation(handlers: DictationHandlers) {
  const [dictating, setDictating] = useState(false);
  const [transcribing, setTranscribing] = useState(false);
  const stopRef = useRef<((keep: boolean) => void) | null>(null);
  const session = useRef(0);
  const latest = useRef(handlers);
  useLayoutEffect(() => {
    latest.current = handlers;
  });

  const cancel = useCallback(() => {
    session.current += 1;
    stopRef.current?.(false);
    stopRef.current = null;
    setDictating(false);
    setTranscribing(false);
  }, []);

  const toggle = useCallback(async () => {
    if (stopRef.current) {
      stopRef.current(true);
      stopRef.current = null;
      setDictating(false);
      return;
    }
    const mine = ++session.current;
    const current = () => session.current === mine;
    latest.current.onStart?.();
    try {
      const stop = await recordVoice(
        (wav) => {
          if (!current()) return;
          stopRef.current = null;
          setDictating(false);
          setTranscribing(true);
          cloakIpc
            .transcribeVoiceWav(wav)
            .then(
              (text) => {
                if (!current()) return;
                if (text.trim()) latest.current.onText(text);
                else latest.current.onNoSpeech();
              },
              (err) => {
                if (current()) latest.current.onError(String(err));
              },
            )
            .finally(() => {
              if (current()) setTranscribing(false);
            });
        },
        (err) => {
          if (!current()) return;
          stopRef.current = null;
          setDictating(false);
          if (err) latest.current.onError(err);
        },
      );
      if (!current()) {
        stop(false);
        return;
      }
      stopRef.current = stop;
      setDictating(true);
    } catch (err) {
      if (current()) latest.current.onError(String(err));
    }
  }, []);

  useEffect(() => cancel, [cancel]);

  return { dictating, transcribing, toggle, cancel };
}
