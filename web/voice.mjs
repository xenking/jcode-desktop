const RATE = 16000;
const MAX_SECONDS = 300;

export function encodeWav(samples) {
    if (!samples.length || samples.length > RATE * MAX_SECONDS) throw Error('Recording length');
    const data = new Uint8Array(44 + samples.length * 2);
    const view = new DataView(data.buffer);
    const tag = (offset, name) => data.set(new TextEncoder().encode(name), offset);
    tag(0, 'RIFF');
    view.setUint32(4, data.length - 8, true);
    tag(8, 'WAVEfmt ');
    view.setUint32(16, 16, true);
    view.setUint16(20, 1, true);
    view.setUint16(22, 1, true);
    view.setUint32(24, RATE, true);
    view.setUint32(28, RATE * 2, true);
    view.setUint16(32, 2, true);
    view.setUint16(34, 16, true);
    tag(36, 'data');
    view.setUint32(40, data.length - 44, true);
    for (let i = 0; i < samples.length; i++) {
        const value = Math.max(-1, Math.min(1, samples[i]));
        view.setInt16(44 + 2 * i, Math.round(value * (value < 0 ? 32768 : 32767)), true);
    }
    // Encode whole groups of three bytes except for the final chunk.
    const chunks = [];
    for (let i = 0; i < data.length; i += 24576) {
        chunks.push(btoa(String.fromCharCode(...data.subarray(i, i + 24576))));
    }
    return chunks.join('');
}

async function recordingWav(parts) {
    const bytes = await new Blob(parts).arrayBuffer();
    const decoder = new OfflineAudioContext(1, 1, RATE);
    const audio = await decoder.decodeAudioData(bytes);
    if (audio.numberOfChannels === 1) return encodeWav(audio.getChannelData(0));
    const mix = new OfflineAudioContext(1, audio.length, RATE);
    const source = mix.createBufferSource();
    source.buffer = audio;
    source.connect(mix.destination);
    source.start();
    return encodeWav((await mix.startRendering()).getChannelData(0));
}

export class Dictation {
    #active;
    #transcribe;
    #notify;

    constructor(transcribe, notify) {
        this.#transcribe = transcribe;
        this.#notify = notify;
    }

    async start() {
        if (this.#active) return;
        const clip = { parts: [] };
        this.#active = clip;
        clip.hidden = () => {
            if (document.hidden && !clip.submitted) this.#fail(clip, 'hidden');
        };
        document.addEventListener('visibilitychange', clip.hidden);
        try {
            const stream = await navigator.mediaDevices.getUserMedia({ audio: { channelCount: 1 } });
            if (this.#active !== clip) {
                stream.getTracks().forEach(track => track.stop());
                return;
            }
            clip.stream = stream;
            const recorder = new MediaRecorder(stream);
            clip.recorder = recorder;
            recorder.ondataavailable = event => clip.parts.push(event.data);
            recorder.onerror = () => this.#fail(clip, 'capture_failed');
            recorder.onstop = () => this.#finish(clip);
            stream.getTracks().forEach(track => track.addEventListener('ended', () => {
                if (!clip.submitted) this.#fail(clip, 'capture_failed');
            }));
            recorder.start();
            clip.timer = setTimeout(() => this.#fail(clip, 'limit'), MAX_SECONDS * 1000);
            this.#notify('recording');
        } catch (error) {
            this.#fail(clip, error.name === 'NotAllowedError' ? 'denied' : 'capture_failed');
        }
    }

    stop() {
        const clip = this.#active;
        if (!clip || clip.recorder?.state !== 'recording') return false;
        clip.submitted = true;
        clip.recorder.stop();
        this.#release(clip);
        return true;
    }

    cancel() {
        const clip = this.#active;
        this.#active = null;
        if (!clip) return;
        if (clip.recorder?.state === 'recording') clip.recorder.stop();
        this.#release(clip);
        clip.parts.length = 0;
    }

    #release(clip) {
        document.removeEventListener('visibilitychange', clip.hidden);
        clearTimeout(clip.timer);
        clip.stream?.getTracks().forEach(track => track.stop());
    }

    #fail(clip, reason) {
        if (this.#active !== clip) return;
        this.cancel();
        this.#notify(reason);
    }

    async #finish(clip) {
        if (this.#active !== clip) return;
        if (!clip.submitted) return this.#fail(clip, 'capture_failed');
        try {
            const wav = await recordingWav(clip.parts);
            clip.parts.length = 0;
            if (this.#active !== clip) return;
            const { text } = await this.#transcribe(wav);
            if (this.#active !== clip) return;
            this.#active = null;
            this.#notify(text?.trim() ? 'transcript' : 'empty', text);
        } catch (error) {
            this.#fail(clip, error.code === 'transcription_not_configured' ? 'unconfigured' : 'failed');
        }
    }
}
