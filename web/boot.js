import init, { mount } from './pkg/jcode_desktop_web.js';
import { Harness } from './harness.mjs';

const status = document.getElementById('status');
const form = document.getElementById('connect');
const font = new URL('./pkg/IBMPlexSans-Regular.ttf', import.meta.url);

class AccessDenied extends Error {}

async function pairLocal(code) {
    if (!/^([a-f0-9]{32})$/.test(code) ||
        !['127.0.0.1', '[::1]'].includes(location.hostname) || location.protocol !== 'http:') {
        throw new AccessDenied();
    }
    const response = await fetch('/pair', {
        method: 'POST', cache: 'no-store', credentials: 'omit', redirect: 'error',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
            code, scope: 'harness', device_id: 'local-desktop-web', device_name: 'Local Desktop Web',
        }),
    });
    if (!response.ok) throw new AccessDenied();
    const { token } = await response.json();
    if (!/^[0-9a-f]{64}$/.test(token)) throw new AccessDenied();
    return token;
}

async function ticketSocket(token) {
    const response = await fetch('/harness/v1/ticket', {
        method: 'POST',
        signal: AbortSignal.timeout(10000),
        headers: { Authorization: 'Bearer ' + token },
        cache: 'no-store',
        credentials: 'omit',
        redirect: 'error',
    });
    if ([401, 403, 404].includes(response.status)) throw new AccessDenied();
    if (!response.ok) throw new Error('Ticket unavailable');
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

async function connect(token) {
    const socket = await ticketSocket(token);
    const client = new Harness(socket, label => { status.textContent = label; });
    try {
        const hello = await client.request('hello', 'hello_ok', {
            min_version: 1, max_version: 1, client: 'jcode-desktop-web',
            supports_tool_output_delta: true,
        });
        if (hello.version !== 1) throw new AccessDenied();
        const catalog = await client.request('list_sessions', 'sessions', { limit: 100 });
        return { socket, client, catalog, capabilities: hello.capabilities };
    } catch (error) {
        socket.close();
        throw error;
    }
}

async function run(token) {
    // A new socket never inherits request IDs, pending sends or a session attachment.
    let active;
    let receive;
    let delay = 1000;
    let next;
    function command(name, value) {
        if (!active || next) return false;
        if (name === 'new') {
            // A second subscribe on an existing daemon connection can reuse its session.
            // Rotate first. Once dispatched, creation must never be retried on disconnect.
            next = { workingDir: value };
            active.rotate();
            return true;
        }
        return active.command(name, value);
    }
    for (;;) {
        let connection;
        try {
            connection = await connect(token);
            const { socket, client, catalog, capabilities } = connection;
            const closed = new Promise(resolve => socket.addEventListener('close', resolve, { once: true }));
            const restoring = Boolean(receive);
            if (!restoring) {
                const [fontBytes, mono] = await Promise.all([
                    fetch(font).then(r => {
                        if (!r.ok) throw new Error('Font unavailable');
                        return r.arrayBuffer();
                    }),
                    fetch(new URL('./pkg/Lilex-Regular.ttf', import.meta.url)).then(r => {
                        if (!r.ok) throw new Error('Monospace font unavailable');
                        return r.arrayBuffer();
                    }),
                    init(),
                ]);
                receive = await new Promise((resolve, reject) => {
                    mount(JSON.stringify(catalog), new Uint8Array(fontBytes), new Uint8Array(mono),
                        command,
                        callback => callback ? resolve(callback) : reject(new Error('Graphics unavailable')));
                });
                form.remove();
            }
            if (socket.readyState === WebSocket.OPEN) {
                active = client;
                client.bind(frame => receive(JSON.stringify(frame)), capabilities);
                if (next) {
                    const request = next;
                    next = null;
                    client.command('new', request.workingDir);
                } else if (restoring) {
                    receive(JSON.stringify(catalog));
                }
                const started = performance.now();
                const heartbeat = setInterval(() => {
                    client.request('ping', 'pong').catch(() => socket.close(4003, 'No heartbeat'));
                }, 30000);
                try {
                    await closed;
                } finally {
                    clearInterval(heartbeat);
                    active = null;
                }
                if (next) continue;
                if (performance.now() - started > 30000) delay = 1000;
            } else {
                receive(JSON.stringify({ ev: 'disconnected' }));
            }
        } catch (error) {
            active = null;
            connection?.socket.close();
            if (!receive) throw error;
            if (error instanceof AccessDenied) {
                status.textContent = 'Access denied';
                receive(JSON.stringify({ ev: 'access_denied' }));
                return;
            }
        }
        status.textContent = 'Disconnected · retrying';
        await new Promise(resolve => setTimeout(resolve, delay));
        delay = Math.min(delay * 2, 30000);
    }
}

if (!window.isSecureContext) {
    status.textContent = 'Use HTTPS or loopback for browser access.';
} else {
    const button = form.querySelector('button');
    const input = form.querySelector('input');
    async function start(credential) {
        button.disabled = true;
        status.textContent = 'Connecting…';
        try {
            await run(await credential);
        } catch {
            status.textContent = 'Check the paired device, gateway origin and browser graphics support.';
            button.disabled = false;
        }
    }
    form.onsubmit = event => {
        event.preventDefault();
        if (button.disabled) return;
        const token = input.value;
        input.value = '';
        start(token);
    };
    if (location.hash.startsWith('#pair=')) {
        const code = location.hash.slice(6);
        history.replaceState(null, '', location.pathname);
        start(pairLocal(code));
    } else {
        button.disabled = false;
    }
}
