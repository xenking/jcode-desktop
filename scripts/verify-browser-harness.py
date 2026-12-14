#!/usr/bin/env python3
"""Check browser Harness access on a private daemon, without contacting a provider."""

import argparse
import json
import os
from pathlib import Path
import re
import secrets
import socket
import subprocess
import tempfile
import time
import urllib.request


PROBE = r"""
(async () => {
    const connect = (protocols) => new Promise((resolve, reject) => {
        const socket = new WebSocket(`ws://${location.host}/harness/v1`, protocols);
        const timer = setTimeout(() => { socket.close(); reject(Error('socket timeout')); }, 5000);
        socket.onopen = () => { clearTimeout(timer); resolve(socket); };
        socket.onerror = () => { clearTimeout(timer); resolve(null); };
    });
    if (location.origin !== expectedOrigin) throw Error('unexpected test origin');
    const health = await (await fetch('/health')).json();
    if (!health.harness_v1) throw Error('Harness disabled');
    if (await connect([])) throw Error('unauthenticated browser connected');
    const paired = await fetch('/pair', {
        method: 'POST', headers: {'Content-Type':'application/json'},
        body: JSON.stringify({code: invite, scope:'harness', device_name:'Chrome test', device_id:'isolated-chrome'})
    });
    if (!paired.ok) throw Error('pairing failed');
    const {token} = await paired.json();
    const issued = await fetch('/harness/v1/ticket', {
        method:'POST', headers:{Authorization:`Bearer ${token}`}, cache:'no-store'
    });
    if (!issued.ok) return {paired:true, direct:'denied', ticket:issued.status};
    const {ticket} = await issued.json();
    const protocols = ['jcode-harness-v1', `jcode-ticket.${ticket}`];
    const socket = await connect(protocols);
    if (socket?.protocol !== protocols[0]) throw Error('ticket upgrade failed');
    try {
        if (await connect(protocols)) throw Error('replayed ticket accepted');
        const send = (id, frame, expected) => new Promise((resolve, reject) => {
            const timer = setTimeout(() => reject(Error('no reply for '+frame.req)), 5000);
            socket.onmessage = event => {
                const reply = JSON.parse(event.data);
                if (reply.reply_to !== id) return;
                clearTimeout(timer);
                if (reply.v === 1 && reply.ev === expected) resolve(reply);
                else reject(Error('wrong reply to '+frame.req));
            };
            socket.send(JSON.stringify({v:1, id, ...frame}));
        });
        const hello = await send(1, {req:'hello', min_version:1, max_version:1, client:'browser-test'}, 'hello_ok');
        await send(2, {req:'ping'}, 'pong');
        const attached = await send(3, {req:'create_session', working_dir:privateRoot}, 'attached');
        return {paired:true, direct:'denied', ticket:issued.status, replay:'denied',
            version:hello.version, attached:!!attached.session.session_id};
    } finally { socket.close(); }
})()
"""


def probe(binary, root):
    home, data = root / 'home', root / 'data'
    home.mkdir()
    data.mkdir()
    with socket.socket() as reservation:
        reservation.bind(('127.0.0.1', 0))
        port = reservation.getsockname()[1]
        origin = f'http://127.0.0.1:{port}'
        (data / 'config.toml').write_text(
            "[gateway]\nharness_enabled = true\nbind_addr = '127.0.0.1'\n"
            f"port = {port}\nharness_browser_origin = '{origin}'\n"
        )
        env = dict(PATH='/usr/bin:/bin', HOME=home, JCODE_HOME=data, TMPDIR=root,
                   JCODE_RUNTIME_DIR=root, JCODE_TEST_SESSION='1', JCODE_NO_MENUBAR='1',
                   JCODE_TELEMETRY='off', JCODE_GATEWAY_ENABLED='1',
                   OPENAI_COMPAT_API_KEY='synthetic-gateway-key',
                   JCODE_OPENAI_COMPAT_API_BASE='http://127.0.0.1:1/v1',
                   JCODE_OPENAI_COMPAT_DEFAULT_MODEL='fake-model')
        command = [binary, '--no-update', '--no-selfdev', '--socket', root / 'app.sock']
        pair = subprocess.run([*command, 'pair', '--harness'], env=env, cwd=root,
                              capture_output=True, text=True, timeout=20, check=True)
        invite = re.search(r'Desktop pairing code: (\S+)', pair.stderr)
        if not invite:
            raise RuntimeError('no Harness invite from isolated CLI')
    browser = ['agent-browser', '--cdp', '9333', '--session', 'gateway-' + secrets.token_hex(6), '--pin-tab']
    daemon = subprocess.Popen([*command, '--provider', 'openai-compatible', '--model', 'fake-model', 'serve'],
                              env=env, cwd=root, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    try:
        http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        deadline = time.monotonic() + 20
        while True:
            if daemon.poll() is not None or time.monotonic() > deadline:
                raise RuntimeError('private gateway did not start')
            try:
                with http.open(origin + '/health', timeout=1) as reply:
                    health = json.load(reply)
                    if health['harness_v1'] and (root / 'app.sock').is_socket():
                        break
            except OSError:
                pass
            time.sleep(0.1)
        subprocess.run([*browser, 'tab', 'new', '--label', 'gateway', origin + '/health'],
                       check=True, stdout=subprocess.DEVNULL, timeout=15)
        try:
            script = (f'const expectedOrigin={json.dumps(origin)}, privateRoot={json.dumps(str(root))}, '
                      f'invite={json.dumps(invite.group(1))};\n' + PROBE)
            result = subprocess.run([*browser, 'eval', '--stdin'], input=script, text=True,
                                    capture_output=True, timeout=30)
            if result.returncode:
                raise RuntimeError('browser probe failed without disclosing credentials')
            return json.loads(result.stdout)
        finally:
            subprocess.run([*browser, 'tab', 'close', 'gateway'], stdout=subprocess.DEVNULL, timeout=10)
    finally:
        if daemon.poll() is None:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path, help='path to the jcode binary to verify')
    args = parser.parse_args()
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix='jw-', dir=os.environ.get('JCODE_SCRATCH_DIR')) as directory:
        proof = probe(args.binary.resolve(strict=True), Path(directory))
    print(json.dumps(proof, sort_keys=True))
    if not (proof.get('attached') and proof.get('version') == 1 and proof.get('replay') == 'denied'):
        raise SystemExit(1)
