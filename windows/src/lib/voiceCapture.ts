/** Convert WebView2's recorded audio into the 16 kHz PCM accepted by Windows Speech. */
export async function recordVoice(onAudio: (wav: Uint8Array) => void, onEnd: (error?: string) => void) {
  const stream = await navigator.mediaDevices.getUserMedia({audio: true});
  let recorder: MediaRecorder;
  try { recorder = new MediaRecorder(stream); } catch (e) { stream.getTracks().forEach(track => track.stop()); throw e; }
  let discard = false;
  const chunks: Blob[] = [];
  recorder.ondataavailable = event => { if (event.data.size) chunks.push(event.data); };
  const stop = (keep: boolean) => {
    if (!keep) discard = true;
    if (recorder.state !== "inactive") recorder.stop();
    stream.getTracks().forEach(track => track.stop());
  };
  const maxDuration = window.setTimeout(() => stop(true), 5 * 60_000);
  recorder.onerror = () => { stop(false); onEnd("The microphone stopped. Try again or import a WAV."); };
  recorder.onstop = async () => {
    clearTimeout(maxDuration);
    if (discard) { onEnd(); return; }
    try {
      const decoder = new OfflineAudioContext(1, 1, 16000);
      const input = await decoder.decodeAudioData(await new Blob(chunks, {type:recorder.mimeType}).arrayBuffer());
      const offline = new OfflineAudioContext(1, Math.max(1,Math.ceil(input.duration * 16000)), 16000);
      const source = offline.createBufferSource();
      source.buffer = input; source.connect(offline.destination); source.start();
      const samples = (await offline.startRendering()).getChannelData(0);
      const wav = new Uint8Array(44 + samples.length * 2);
      const view = new DataView(wav.buffer);
      const tag = (offset: number, s: string) => wav.set(new TextEncoder().encode(s), offset);
      tag(0,"RIFF"); view.setUint32(4,wav.length - 8,true); tag(8,"WAVE"); tag(12,"fmt ");
      view.setUint32(16,16,true); view.setUint16(20,1,true); view.setUint16(22,1,true);
      view.setUint32(24,16000,true); view.setUint32(28,32000,true); view.setUint16(32,2,true);
      view.setUint16(34,16,true); tag(36,"data"); view.setUint32(40,samples.length*2,true);
      samples.forEach((value,i)=>view.setInt16(44+i*2,Math.round(Math.min(1,Math.max(-1,value))*32767),true));
      if (!discard) onAudio(wav);
    } catch { onEnd("The recording could not be decoded. Try again or import a PCM WAV."); }
  };
  recorder.start();
  return stop;
}
