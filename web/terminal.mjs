// A terminal belongs to one attachment. Never replay input on a replacement socket.
export class TerminalLink {
    #request;
    #notify;
    #id;
    #closed = false;
    #timer;
    #queued = 0;
    #writes = Promise.resolve();

    constructor(request, notify) {
        this.#request = request;
        this.#notify = notify;
    }

    async open(size) {
        try {
            const { id, type } = await this.#request({ op: 'open', ...size });
            if (!Number.isInteger(id) || type !== 'opened') throw Error();
            this.#id = id;
            if (this.#closed) {
                this.#request({ op: 'close', id }).catch(() => {});
                return;
            }
            this.#notify('terminal_opened');
            this.#read();
        } catch {
            this.#finish('terminal_failed');
        }
    }

    async #read() {
        try {
            const { type, data } = await this.#request({ op: 'read', id: this.#id });
            if (this.#closed) return;
            if (type === 'closed') return this.#finish('terminal_closed');
            if (type !== 'output' || typeof data !== 'string') throw Error();
            if (data) this.#notify('terminal_output', data);
            this.#timer = setTimeout(() => this.#read(), data ? 10 : 100);
        } catch {
            this.#finish('terminal_failed');
        }
    }

    input(data) {
        if (!this.#id || this.#closed || data.length > 90000) return false;
        const bytes = atob(data);
        if (bytes.length + this.#queued > 65536) return false;
        this.#queued += bytes.length;
        this.#writes = this.#writes.then(async () => {
            for (let offset = 0; offset < bytes.length && !this.#closed;) {
                const chunk = bytes.slice(offset, offset + 4096);
                const frame = await this.#request({ op: 'input', id: this.#id, data: btoa(chunk) });
                if (frame.type !== 'written' || !Number.isInteger(frame.bytes) ||
                    frame.bytes <= 0 || frame.bytes > chunk.length) throw Error();
                offset += frame.bytes;
            }
        }).catch(() => this.#finish('terminal_failed')).finally(() => { this.#queued -= bytes.length; });
        return true;
    }

    resize(size) {
        if (!this.#id || this.#closed) return false;
        this.#request({ op: 'resize', id: this.#id, ...size }).catch(() => this.#finish('terminal_failed'));
        return true;
    }

    #finish(event) {
        if (this.#closed) return;
        this.close();
        this.#notify(event);
    }

    close() {
        if (this.#closed) return;
        this.#closed = true;
        clearTimeout(this.#timer);
        if (this.#id) this.#request({ op: 'close', id: this.#id }).catch(() => {});
    }
}
