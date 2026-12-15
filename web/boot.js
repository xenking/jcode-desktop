import init, { mount } from './pkg/jcode_desktop_web.js';

const status = document.getElementById('status');
const form = document.getElementById('connect');
const font = new URL('./pkg/IBMPlexSans-Regular.ttf', import.meta.url);

function requestClient(socket) {
    let next = 0;
    const pending = new Map();
    socket.onmessage = ({ data }) => {
        const frame = JSON.parse(data);
        const reply = pending.get(frame.reply_to);
        if (!reply) return;
        pending.delete(frame.reply_to);
        if (frame.v === 1 && frame.ev === reply.expected) reply.resolve(frame);
        else reply.reject(new Error('Unexpected Harness reply'));
    };
    socket.onclose = () => {
        status.textContent = 'Disconnected. Reload to pair again.';
        for (const { reject } of pending.values()) reject(new Error('Disconnected'));
        pending.clear();
    };
    return (req, expected, fields = {}) => new Promise((resolve, reject) => {
        const id = ++next;
        const timer = setTimeout(() => {
            pending.delete(id);
            reject(new Error('Harness timed out'));
        }, 15000);
        pending.set(id, {
            expected,
            resolve: value => { clearTimeout(timer); resolve(value); },
            reject: error => { clearTimeout(timer); reject(error); },
        });
        socket.send(JSON.stringify({ v: 1, id, req, ...fields }));
    });
}

async function ticketSocket(token) {
    const response = await fetch('/harness/v1/ticket', {
        method: 'POST',
        headers: { Authorization: 'Bearer ' + token },
        cache: 'no-store',
        credentials: 'omit',
        redirect: 'error',
    });
    if (!response.ok) throw new Error('Device or origin denied');
    const { ticket } = await response.json();
    if (!/^[0-9a-f]{64}$/.test(ticket)) throw new Error('Invalid ticket');
    const url = new URL('/harness/v1', location.origin);
    url.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const socket = new WebSocket(url, ['jcode-harness-v1', 'jcode-ticket.' + ticket]);
    await new Promise((resolve, reject) => {
        const timeout = setTimeout(() => { socket.close(); reject(new Error('Timeout')); }, 10000);
        socket.onopen = () => { clearTimeout(timeout); resolve(); };
        socket.onerror = () => { clearTimeout(timeout); reject(new Error('Connection failed')); };
    });
    if (socket.protocol !== 'jcode-harness-v1') {
        socket.close();
        throw new Error('Unexpected protocol');
    }
    return socket;
}

if (!window.isSecureContext) {
    status.textContent = 'Use HTTPS or loopback for browser access.';
} else {
    const button = form.querySelector('button');
    const input = form.querySelector('input');
    form.onsubmit = async event => {
        event.preventDefault();
        button.disabled = true;
        status.textContent = 'Connecting…';
        let socket;
        try {
            const connecting = ticketSocket(input.value);
            input.value = '';
            socket = await connecting;
            const request = requestClient(socket);
            const hello = await request('hello', 'hello_ok', {
                min_version: 1, max_version: 1, client: 'jcode-desktop-web',
            });
            if (hello.version !== 1) throw new Error('Unsupported protocol');
            const [catalog, fontBytes] = await Promise.all([
                request('list_sessions', 'sessions', { limit: 100 }),
                fetch(font).then(r => {
                    if (!r.ok) throw new Error('Font unavailable');
                    return r.arrayBuffer();
                }),
                init(),
            ]);
            mount(JSON.stringify(catalog), new Uint8Array(fontBytes), async session_id => {
                status.textContent = 'Opening…';
                try {
                    const frame = await request('attach_session', 'attached', { session_id });
                    if (frame.session.session_id !== session_id) throw new Error('Wrong session');
                    status.textContent = 'Attached · ' + (frame.session.title || session_id);
                } catch {
                    status.textContent = 'Could not attach to the selected session.';
                }
            });
            form.remove();
            status.textContent = 'Connected';
        } catch {
            if (socket) {
                socket.onclose = null;
                socket.close();
            }
            status.textContent = 'Check the paired device, gateway origin and browser graphics support.';
            button.disabled = false;
        }
    };
    button.disabled = false;
}
