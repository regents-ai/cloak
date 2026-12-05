import { useSyncExternalStore } from "react";
import { cloakIpc } from "./ipc";
import { spokenText } from "./voiceText";

// One reader for the whole app: one reply is read at a time, and a voice that
// arrives after Stop or after another reply was chosen is dropped.
let reading: string | null = null;
let generation = 0;
let audio: AudioContext | null = null;
const listeners = new Set<() => void>();

function show(next: string | null) {
  reading = next;
  listeners.forEach((listener) => listener());
}

export function stopReading() {
  generation += 1;
  void audio?.close();
  audio = null;
  if (reading !== null) show(null);
}

/** Reads the reply `id` aloud with Windows' own voice, stopping any other. */
export async function readAloud(id: string, markdown: string): Promise<void> {
  stopReading();
  const spoken = spokenText(markdown);
  if (spoken === "") return;
  const mine = generation;
  show(id);
  try {
    const wav = await cloakIpc.synthesizeSpeech(spoken);
    if (mine !== generation) return;
    const context = new AudioContext();
    audio = context;
    const voice = await context.decodeAudioData(wav);
    if (mine !== generation) return;
    const player = context.createBufferSource();
    player.buffer = voice;
    player.connect(context.destination);
    player.onended = () => {
      if (mine === generation) stopReading();
    };
    await context.resume();
    if (mine !== generation) return;
    player.start();
  } catch (err) {
    if (mine !== generation) return;
    stopReading();
    throw err;
  }
}

/** Stops the reply `id` if it is being read, otherwise reads it. */
export function toggleReading(id: string, markdown: string): Promise<void> {
  if (reading !== id) return readAloud(id, markdown);
  stopReading();
  return Promise.resolve();
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** The reply being read, if any. */
export function useReading(): string | null {
  return useSyncExternalStore(subscribe, () => reading);
}
