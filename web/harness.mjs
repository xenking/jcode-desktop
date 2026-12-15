import { Dictation } from './voice.mjs';
import { TerminalLink } from './terminal.mjs';

// Fragments arrive newest first. Finish a split UTF-8 row before exposing the cursor.
export async function historyPage(request, session_id, before = null) {
    const messages = [];
    const encoder = new TextEncoder();
    const seen = new Set();
    let partial;
    do {
        seen.add(before);
        const frame = await request('get_history_page', 'history_page', {
            session_id, before, limit: 128, compact_error_runs: true,
        });
        if (frame.session_id !== session_id || !Array.isArray(frame.fragments)) throw Error('Wrong history');
        if (!frame.fragments.length && frame.before != null) throw Error('Empty page with cursor');
        for (const { index, start, total, text } of frame.fragments) {
            if (![index, start, total].every(v => Number.isSafeInteger(v) && v >= 0) ||
                typeof text !== 'string' || text.length === 0) throw Error('Invalid history fragment');
            partial ??= { index, total, next: total, pieces: [] };
            if (partial.index !== index || partial.total !== total ||
                start + encoder.encode(text).length !== partial.next) throw Error('Incomplete history');
            partial.pieces.push(text);
            partial.next = start;
            if (start === 0) {
                const { message } = JSON.parse(partial.pieces.reverse().join(''));
                if (typeof message?.role !== 'string' || typeof message.content !== 'string') {
                    throw Error('Invalid message');
                }
                messages.push(message);
                partial = null;
            }
        }
        before = frame.before ?? null;
        if (before !== null && (typeof before !== 'string' || !before || seen.has(before))) {
            throw Error('Invalid history cursor');
        }
        if (partial && before === null) throw Error('Truncated history');
    } while (partial);
    return { ev: 'history', session_id, messages: messages.reverse(), before };
}

export class Harness {
    #next = 0;
    #pending = new Map();
    #session = null;
    #page;
    #files;
    #terminal;
    #canOpenTerminal = false;
    #dictation;
    #asks = new Map();
    #sending = null;
    #loading = null;
    #receive;
    #bounded = false;
    #socket;
    #status;
    #detach = Promise.resolve();

    constructor(socket, status) {
        this.#socket = socket;
        this.#status = status;
        socket.onmessage = ({ data }) => {
            try {
                const frame = JSON.parse(data);
                if (frame.v !== 1 || typeof frame.ev !== 'string') throw Error();
                this.#dispatch(frame);
            } catch {
                socket.close(4002, 'Invalid Harness frame');
            }
        };
        socket.onclose = () => {
            if (this.#receive) this.#status('Disconnected');
            this.#asks.clear();
            this.#session = null;
            this.#page = null;
            this.#files = null;
            this.#dictation?.cancel();
            this.#terminal?.close();
            this.#terminal = null;
            this.#loading = null;
            this.#receive?.({ ev: 'disconnected' });
            this.#clearSend();
            for (const { reject } of this.#pending.values()) reject(new Error('Disconnected'));
            this.#pending.clear();
        };
    }

    rotate() {
        this.#receive = null;
        this.#asks.clear();
        this.#session = null;
        this.#page = null;
        this.#files = null;
        this.#dictation?.cancel();
        this.#terminal?.close();
        this.#terminal = null;
        this.#socket.close(1000);
    }

    #dispatch(frame) {
        const id = frame.reply_to;
        if (id != null) {
            const reply = this.#pending.get(id);
            if (reply) {
                this.#pending.delete(id);
                if (frame.ev === reply.expected) reply.resolve(frame);
                else reply.reject(Object.assign(new Error('Unexpected Harness reply'), { code: frame.code }));
            } else if (this.#sending?.id === id && frame.ev === 'error') {
                this.#clearSend();
                this.#receive({ ev: 'request_failed' });
                this.#status('Send failed');
            }
            return;
        }
        if (!this.#session || frame.session_id !== this.#session) return;
        if (this.#loading) {
            this.#loading.push(frame);
            return;
        }
        this.#deliver(frame);
    }

    #clearSend() {
        if (this.#sending) clearTimeout(this.#sending.timer);
        this.#sending = null;
    }

    #deliver(frame) {
        if (frame.ev === 'ask_request') {
            const { request_id, revision = 0, kind = 'question', questions } = frame;
            if (!request_id || !Number.isSafeInteger(revision) || revision < 0) return;
            const current = this.#asks.get(request_id);
            if (current && current.revision >= revision) return;
            const supported = kind === 'question' && frame.body == null && Array.isArray(questions) &&
                questions.length > 0 && questions.length <= 4 && questions.every(q =>
                    q.approval == null && Array.isArray(q.options) && q.options.length >= 2 &&
                    q.options.length <= 6 && q.options.every(o => typeof o.label === 'string' && o.label.trim()));
            this.#asks.set(request_id, { revision, frame, supported, pending: false });
            this.#receive({ ...frame, revision, supported, questions: supported ? questions : [] });
            return;
        }
        if (frame.ev === 'ask_closed' || frame.ev === 'client_ask_resolved') {
            this.#removeAsk(frame.request_id);
            return;
        }
        if ((frame.ev === 'ask_settled' || frame.ev === 'tool_done') && (frame.tool_call_id || frame.call_id)) {
            for (const [id, ask] of this.#asks) {
                if (ask.frame.tool_call_id === (frame.tool_call_id || frame.call_id)) this.#removeAsk(id);
            }
        }
        if (frame.ev === 'message_accepted') {
            this.#clearSend();
            this.#status('Generating…');
        } else if (frame.ev === 'turn_done') {
            this.#clearSend();
            this.#status(frame.success === false ? 'Stopped' : 'Ready');
        } else if (frame.ev === 'text_delta') {
            this.#status('Streaming…');
        }
        if (['tool_start', 'tool_input_delta', 'tool_exec', 'tool_output_delta', 'tool_done'].includes(frame.ev)) {
            const { ev: kind, session_id, call_id, ...fields } = frame;
            this.#receive({ ev: 'tool', session_id, call_id, update: { ...fields, kind: kind.slice('tool_'.length) } });
        } else {
            this.#receive(frame);
        }
    }

    #removeAsk(request_id) {
        if (this.#asks.delete(request_id)) {
            this.#receive({ ev: 'ask_closed', session_id: this.#session, request_id });
        }
    }

    #answer({ request_id, revision, choices }) {
        const ask = this.#asks.get(request_id);
        if (!ask?.supported || ask.pending || ask.revision !== revision) return false;
        const response = { revision };
        if (choices !== null) {
            if (!Array.isArray(choices) || choices.length !== ask.frame.questions.length) return false;
            response.answers = [];
            for (const [index, selected] of choices.entries()) {
                const q = ask.frame.questions[index];
                if (!Array.isArray(selected) || !selected.length || (!q.multi_select && selected.length !== 1) ||
                    selected.some(i => !Number.isInteger(i) || !q.options[i])) return false;
                response.answers.push({ selected: selected.map(i => q.options[i].label) });
            }
        }
        ask.pending = true;
        const session_id = this.#session;
        this.request('ask_response', 'ok', { session_id, request_id, response }).then(
            () => { if (this.#asks.get(request_id) === ask) this.#removeAsk(request_id); },
            error => {
                if (this.#asks.get(request_id) !== ask) return;
                if (error.code === 'ask_not_pending') return this.#removeAsk(request_id);
                ask.pending = false;
                this.#receive({ ev: 'ask_failed', session_id, request_id });
            },
        );
        return true;
    }

    #write(id, req, fields) {
        if (this.#socket.readyState !== 1) throw Error('Not connected');
        this.#socket.send(JSON.stringify({ ...fields, v: 1, id, req }));
    }

    request(req, expected, fields = {}, timeout = 15000) {
        return new Promise((resolve, reject) => {
            const id = ++this.#next;
            const timer = setTimeout(() => {
                this.#pending.delete(id);
                reject(new Error('Harness timed out'));
            }, timeout);
            this.#pending.set(id, {
                expected,
                resolve: value => { clearTimeout(timer); resolve(value); },
                reject: error => { clearTimeout(timer); reject(error); },
            });
            try {
                this.#write(id, req, fields);
            } catch (error) {
                this.#pending.get(id).reject(error);
                this.#pending.delete(id);
            }
        });
    }

    bind(receive, capabilities = []) {
        this.#bounded = capabilities.includes('bounded_history_v1');
        this.#canOpenTerminal = capabilities.includes('browser_terminal_v1');
        this.#receive = receive;
        if (this.#socket.readyState !== 1) {
            receive({ ev: 'disconnected' });
            return;
        }
        this.#status('Connected');
        if (this.#canOpenTerminal) receive({ ev: 'terminal_available' });
        if (capabilities.includes('transcribe_v1') && globalThis.navigator?.mediaDevices?.getUserMedia &&
            globalThis.MediaRecorder && globalThis.OfflineAudioContext) {
            this.#dictation = new Dictation(
                // Let the daemon enforce its configured timeout (up to ten minutes).
                wav => this.request('transcribe_audio', 'audio_transcript', { wav }, 615000),
                (state, text) => this.#receive?.({ ev: 'voice', session_id: this.#session, state, text }),
            );
            receive({ ev: 'voice_available' });
        }
    }

    command(name, value) {
        if (!this.#receive || this.#socket.readyState !== 1 || this.#loading) return false;
        const session_id = this.#session;
        if (name === 'open' || name === 'new') {
            if (this.#sending) return false;
            if (session_id) this.#leave(session_id);
            if (name === 'new') this.#open(null, value);
            else this.#open(value);
        } else if (name === 'answer' && session_id) {
            return this.#answer(JSON.parse(value));
        } else if (name === 'record' && this.#dictation && session_id) {
            this.#dictation.start();
        } else if (name === 'transcribe' && this.#dictation) {
            return this.#dictation.stop();
        } else if (name === 'discard' && this.#dictation) {
            this.#dictation.cancel();
        } else if (name === 'terminal-open' && session_id && this.#canOpenTerminal && !this.#terminal) {
            const link = new TerminalLink(
                async operation => {
                    const reply = await this.request('terminal', 'terminal', { session_id, operation });
                    if (reply.session_id !== session_id) throw Error('Wrong terminal');
                    return reply.result;
                },
                (ev, data) => {
                    if (this.#terminal !== link || this.#session !== session_id) return;
                    if (ev === 'terminal_closed' || ev === 'terminal_failed') this.#terminal = null;
                    this.#receive({ ev, session_id, data });
                },
            );
            this.#terminal = link;
            link.open(JSON.parse(value));
        } else if (name === 'terminal-close') {
            this.#terminal?.close();
            this.#terminal = null;
        } else if (name === 'terminal-input') {
            return this.#terminal?.input(value) ?? false;
        } else if (name === 'terminal-resize') {
            return this.#terminal?.resize(JSON.parse(value)) ?? false;
        } else if (name === 'close-file') {
            this.#files = null;
        } else if (session_id && (name === 'directory' || name === 'file')) {
            const path = value;
            const files = name === 'directory'
                ? this.request('list_directory', 'directory_entries', { session_id, path })
                : this.request('read_file', 'file_content', { session_id, path, max_bytes: 131072 });
            this.#files = files;
            const failed = { ev: 'file_failed', path };
            files.catch(() => failed).then(frame => {
                if (this.#files !== files || this.#session !== session_id) return;
                this.#files = null;
                const view = frame.session_id === session_id && (frame.path ?? path) === path
                    ? { ...frame, path } : failed;
                this.#receive({ ev: 'files', session_id, view });
            });
        } else if (name === 'refresh') {
            this.request('list_sessions', 'sessions', { limit: 100 }).then(
                frame => this.#receive?.({ ev: 'catalog', sessions: frame.sessions }),
                () => { if (this.#socket.readyState === 1) this.#receive({ ev: 'catalog_failed' }); },
            );
        } else if (name === 'back' && session_id && !this.#sending) {
            this.#leave(session_id);
        } else if (name === 'earlier' && session_id && this.#bounded && !this.#page) {
            const page = historyPage(this.request.bind(this), session_id, value);
            this.#page = page;
            page.then(
                frame => this.#finishPage(page, { ...frame, ev: 'earlier' }),
                () => this.#finishPage(page, { ev: 'page_failed' }),
            );
        } else if (name === 'send' && session_id && !this.#sending && value.trim()) {
            const id = ++this.#next;
            this.#write(id, 'send_message', { session_id, content: value, images: [], attachments: [] });
            // An unknown outcome is not permission to retry the same prompt.
            const timer = setTimeout(() => this.#socket.close(4000, 'No acknowledgement'), 30000);
            this.#sending = { id, timer };
            this.#status('Sending…');
        } else if (name === 'stop' && session_id) {
            this.#status('Stopping…');
            this.request('cancel', 'ok', { session_id }).catch(() => {
                if (this.#session === session_id && this.#socket.readyState === 1) {
                    this.#receive({ ev: 'request_failed' });
                    this.#status('Stop failed');
                }
            });
        } else {
            return false;
        }
        return true;
    }

    #finishPage(page, frame) {
        if (page !== this.#page) return;
        this.#page = null;
        this.#receive(frame);
    }

    #leave(session_id) {
        this.#asks.clear();
        this.#session = null;
        this.#page = null;
        this.#files = null;
        this.#dictation?.cancel();
        this.#terminal?.close();
        this.#terminal = null;
        this.#loading = null;
        this.#status('Connected');
        this.#detach = this.request('detach_session', 'ok', { session_id })
            .catch(() => this.#socket.close(4001, 'Could not detach'));
    }

    async #open(session_id, working_dir) {
        this.#status(session_id ? 'Opening…' : 'Creating…');
        this.#loading = [];
        let attached = false;
        try {
            await this.#detach;
            this.#session = session_id;
            const frame = session_id
                ? await this.request('attach_session', 'attached', { session_id })
                : await this.request('create_session', 'attached', { working_dir: working_dir || null });
            if (!frame.session?.session_id || (session_id && frame.session.session_id !== session_id)) {
                this.#socket.close(4002, 'Wrong session');
                return;
            }
            attached = true;
            session_id = frame.session.session_id;
            this.#session = session_id;
            this.#receive({ ev: 'selected', session: frame.session });
            if (Array.isArray(frame.pending_ask_ids)) {
                // A transfer can deliver a stale question before its authoritative attach snapshot.
                const pending = new Set(frame.pending_ask_ids);
                this.#loading = this.#loading.filter(update =>
                    update.ev !== 'ask_request' || pending.has(update.request_id));
            }
            const history = this.#bounded
                ? await historyPage(this.request.bind(this), session_id)
                : await this.request('get_history', 'history', { session_id });
            if (history.session_id !== session_id || !Array.isArray(history.messages)) throw Error('Wrong history');
            this.#receive(history);
            const buffered = this.#loading;
            this.#loading = null;
            this.#status('Attached · ' + (frame.session.title || 'New session'));
            for (const update of buffered) this.#deliver(update);
        } catch {
            if (attached && this.#socket.readyState === 1) this.#leave(session_id);
            this.#session = null;
            this.#loading = null;
            if (this.#socket.readyState === 1) {
                this.#status('Could not open session');
                this.#receive({ ev: 'open_failed' });
            }
        }
    }
}
