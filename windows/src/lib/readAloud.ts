import { useSyncExternalStore } from "react";
import { cloakIpc } from "./ipc";
import { spokenText } from "./voiceText";

let reading: string | null = null, generation = 0, audio: AudioContext | null = null;
const listeners = new Set<() => void>();
const show = (next: string | null) => { reading = next; listeners.forEach((l) => l()); };

export function stopReading() {
  generation += 1; void audio?.close(); audio = null;
  if (reading !== null) show(null);
}
export async function readAloud(id: string, markdown: string): Promise<void> {
  stopReading();
  const spoken = spokenText(markdown);
  if (!spoken) return;
  const mine = generation; show(id);
  try {
    const wav = await cloakIpc.synthesizeSpeech(spoken);
    if (mine !== generation) return;
    const ctx = (audio = new AudioContext()), voice = await ctx.decodeAudioData(wav);
    if (mine !== generation) return;
    const player = ctx.createBufferSource();
    player.buffer = voice; player.connect(ctx.destination);
    player.onended = () => { if (mine === generation) stopReading(); };
    await ctx.resume();
    if (mine === generation) player.start();
  } catch (err) { if (mine === generation) { stopReading(); throw err; } }
}
export const toggleReading = (id: string, markdown: string): Promise<void> => (reading !== id ? readAloud(id, markdown) : (stopReading(), Promise.resolve()));
export const useReading = (): string | null => useSyncExternalStore((l) => { listeners.add(l); return () => { listeners.delete(l); }; }, () => reading);
