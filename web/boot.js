import init, { mount } from './pkg/jcode_desktop_web.js';
import { Harness } from './harness.mjs';

const status = document.getElementById('status');
const form = document.getElementById('connect');
const font = new URL('./pkg/IBMPlexSans-Regular.ttf', import.meta.url);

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
            const client = new Harness(socket, label => { status.textContent = label; });
            const request = client.request.bind(client);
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
            await new Promise((resolve, reject) => {
                mount(JSON.stringify(catalog), new Uint8Array(fontBytes),
                    (name, value) => client.command(name, value), receive => {
                        if (!receive) return reject(new Error('Graphics initialization failed'));
                        client.bind(frame => receive(JSON.stringify(frame)), hello.capabilities);
                        resolve();
                    });
            });
            form.remove();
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
