import assert from 'node:assert/strict';
import { test } from 'node:test';
import { Harness, historyPage } from './harness.mjs';

const session_id = 'selected';
const message = content => ({ role: 'user', content });
const record = content => JSON.stringify({ message: message(content) });
const fragment = (index, text, start = 0) => ({ index, text, start, total: start + Buffer.byteLength(text) });

test('finish the split row by byte offset and preserve older rows for the next request', async () => {
    const full = record('你好 🍋');
    const cut = full.indexOf('🍋');
    const prefix = full.slice(0, cut);
    const newest = fragment(2, record('newest'));
    const head = { ...fragment(1, prefix), total: Buffer.byteLength(full) };
    const tail = fragment(1, full.slice(cut), Buffer.byteLength(prefix));
    const page = await historyPage(async (req, expected, fields) => {
        assert.equal(req, 'get_history_page');
        assert.equal(expected, 'history_page');
        assert.equal(fields.session_id, session_id);
        if (fields.before === null) return { session_id, fragments: [newest, tail], before: 'split' };
        assert.equal(fields.before, 'split');
        return { session_id, fragments: [head], before: 'older' };
    }, session_id);
    assert.deepEqual(page.messages, [message('你好 🍋'), message('newest')]);
    assert.equal(page.before, 'older');
});

test('reject wrong session, missing bytes, truncated row and stale cursor', async () => {
    const row = fragment(0, record('test'));
    for (const invalid of [
        { session_id: 'another', fragments: [row] },
        { session_id, fragments: [{ ...row, total: row.total + 1 }] },
        { session_id, fragments: [fragment(0, 'tail', 2)] },
        { session_id, fragments: [row], before: 'old' },
    ]) {
        await assert.rejects(historyPage(async () => invalid, session_id, 'old'));
    }
});

test('buffer only selected events during attach and never replay an uncertain message', async () => {
    const writes = [];
    const delivered = [];
    const socket = { readyState: 1, send: data => writes.push(JSON.parse(data)) };
    const harness = new Harness(socket, () => {});
    const receive = (ev, fields = {}) => socket.onmessage({
        data: JSON.stringify({ v: 1, ev, session_id, ...fields }),
    });
    harness.bind(frame => delivered.push(frame.ev));
    assert.ok(harness.command('open', session_id));
    await Promise.resolve();
    receive('attached', { reply_to: writes.at(-1).id, session: { session_id } });
    await Promise.resolve();
    receive('text_delta', { session_id: 'another' });
    receive('peer_user_message', { content: 'peer' });
    receive('history', { reply_to: writes.at(-1).id, messages: [] });
    await Promise.resolve();
    assert.deepEqual(delivered, ['selected', 'history', 'peer_user_message']);
    assert.ok(harness.command('send', 'one prompt'));
    receive('ok', { reply_to: writes.at(-1).id });
    assert.equal(harness.command('send', 'one prompt'), false);
    socket.readyState = 3;
    socket.onclose();
    assert.equal(harness.command('send', 'one prompt'), false);
    assert.equal(delivered.at(-1), 'disconnected');
    assert.equal(writes.filter(frame => frame.req === 'send_message').length, 1);
});

test('ask selection is explicit, local to the session and bound to the displayed revision', async () => {
    const writes = [];
    const cards = [];
    const socket = { readyState: 1, send: data => writes.push(JSON.parse(data)) };
    const harness = new Harness(socket, () => {});
    const receive = (ev, fields = {}) => socket.onmessage({
        data: JSON.stringify({ v: 1, ev, session_id, ...fields }),
    });
    harness.bind(frame => cards.push(frame));
    harness.command('open', session_id);
    await Promise.resolve();
    const questions = [{ question: 'Colour?', options: [{label: 'Blue'}, {label: 'Orange'}] }];
    const request_id = 'ask-1';
    const request = { request_id, tool_call_id: 'ask-tool', questions };
    receive('ask_request', request);
    receive('attached', { reply_to: writes.at(-1).id, session: {session_id} });
    await Promise.resolve();
    receive('history', { reply_to: writes.at(-1).id, messages: [] });
    await Promise.resolve();
    const submit = (revision, choices) => harness.command('answer', JSON.stringify({request_id, revision, choices}));
    assert.equal(cards.at(-1).ev, 'ask_request');
    assert.equal(submit(0, [[]]), false);
    assert.equal(submit(0, [[0,1]]), false);
    assert.equal(submit(0, [[1]]), true);
    const first = writes.at(-1);
    assert.equal(first.req, 'ask_response');
    assert.deepEqual(first.response, {revision: 0, answers: [{selected:['Orange']}]});
    assert.equal(submit(0, [[1]]), false);
    receive('ask_request', {...request, revision: 1});
    receive('ok', {reply_to: first.id});
    await Promise.resolve();
    assert.equal(cards.at(-1).revision, 1);
    assert.equal(submit(0, [[1]]), false);
    receive('ask_closed', {request_id, session_id:'other'});
    assert.equal(submit(1, null), true);
    assert.deepEqual(writes.at(-1).response, {revision: 1});
    receive('client_ask_resolved', {request_id});
    receive('ok', {reply_to: writes.at(-1).id});
    await Promise.resolve();
    assert.equal(cards.at(-1).ev, 'ask_closed');
    assert.equal(submit(1, [[0]]), false);
    for (const variant of [{kind:'premium_spawn'}, {kind:'unknown'}, {body:{}},
        {questions: [{...questions[0], approval: {}}]}]) {
        receive('ask_request', {...request, ...variant});
        assert.equal(cards.at(-1).supported, false);
        assert.equal(submit(0, [[0]]), false);
        receive('ask_closed', {request_id});
    }
    assert.equal(writes.filter(w => w.req === 'ask_response').length, 2);
});
