import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Dictation, encodeWav } from './voice.mjs';

test('recordings are bounded, mono 16 kHz PCM16 even across base64 chunk boundaries', () => {
    const samples = new Float32Array(24578);
    samples.set([-2, 0, 1]);
    samples[samples.length - 1] = -0.5;
    const bytes = Buffer.from(encodeWav(samples), 'base64');
    assert.equal(bytes.toString('ascii', 0, 4), 'RIFF');
    assert.equal(bytes.toString('ascii', 8, 16), 'WAVEfmt ');
    assert.equal(bytes.readUInt32LE(4), bytes.length - 8);
    assert.equal(bytes.readUInt16LE(20), 1);
    assert.equal(bytes.readUInt16LE(22), 1);
    assert.equal(bytes.readUInt32LE(24), 16000);
    assert.equal(bytes.readUInt16LE(34), 16);
    assert.equal(bytes.readUInt32LE(40), samples.length * 2);
    assert.equal(bytes.readInt16LE(44), -32768);
    assert.equal(bytes.readInt16LE(46), 0);
    assert.equal(bytes.readInt16LE(48), 32767);
    assert.equal(bytes.readInt16LE(bytes.length - 2), -16384);
    assert.throws(() => encodeWav(new Float32Array()));
    assert.throws(() => encodeWav({ length: 16000 * 300 + 1 }));
});

test('a delayed permission grant cannot capture or upload after cancel', async t => {
    const pending = Promise.withResolvers();
    const target = new EventTarget();
    const restore = (key, value) => {
        const old = Object.getOwnPropertyDescriptor(globalThis, key);
        Object.defineProperty(globalThis, key, { configurable: true, value });
        t.after(() => {
            if (old) Object.defineProperty(globalThis, key, old);
            else delete globalThis[key];
        });
    };
    restore('navigator', { mediaDevices: { getUserMedia: () => pending.promise } });
    restore('document', target);
    let stops = 0;
    const events = [];
    const dictation = new Dictation(() => events.push('upload'), state => events.push(state));
    const starting = dictation.start();
    dictation.cancel();
    pending.resolve({ getTracks: () => [{ stop: () => stops++ }] });
    await starting;
    assert.equal(stops, 1);
    assert.deepEqual(events, []);
});
