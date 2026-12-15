#!/usr/bin/env python3
"""Check browser Harness access on a private daemon, using only a local SSE fixture for model output."""

import argparse
from contextlib import contextmanager
import json
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from threading import Event, Thread
import os
from pathlib import Path
import re
import secrets
import sys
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
        const session_id = attached.session.session_id;
        const allowed = hello.capabilities.includes('browser_terminal_v1');
        if (terminal !== allowed) throw Error('wrong terminal capability');
        const open = {op:'open', cols:80, rows:24};
        const tty = (id, operation, expected='terminal', target=session_id) =>
            send(id, {req:'terminal', session_id:target, operation}, expected);
        await tty(200, open, 'error', 'not-attached');
        if (!allowed) {
            await tty(201, open, 'error');
        } else {
            const {result} = await tty(201, open);
            const id = result.id;
            if (result.type !== 'opened' || !id) throw Error('no PTY');
            await tty(202, open, 'error');
            await tty(203, {op:'resize', id, cols:91, rows:21});
            const command = "stty size > remote-size.txt; printf 'hello-%s\\n' terminal\n";
            const written = await tty(204, {op:'input', id, data:btoa(command)});
            if (written.result.bytes !== command.length) throw Error('PTY input');
            let output = '';
            for (let n=0; n<50 && !output.includes('hello-terminal'); ++n) {
                await new Promise(r => setTimeout(r, 30));
                output += atob((await tty(210+n, {op:'read', id})).result.data);
            }
            if (!output.includes('hello-terminal')) throw Error('PTY output');
            await tty(261, {op:'close', id});
            await tty(262, {op:'read', id}, 'error');
            if (!seed) {
                const second = await tty(263, open);
                const secondId = second.result.id;
                await tty(264, {op:'input', id: secondId, data:btoa('echo $$ > disconnect.pid\n')});
                await new Promise(r => setTimeout(r, 350));
            }
        }
        if (seed) {
            if (scrollback) {
                for (let n = 0; n < 128; n++) {
                    const content = n === 0 ? 'First message · 你好 · Привет · 🍋' : 'Older message ' + n;
                    await send(10 + n, {req:'send_message', session_id, content, no_reply:true}, 'ok');
                }
            }
            await send(4, {req:'send_message', session_id, content:'Browser session proof', no_reply:true}, 'ok');
            await send(5, {req:'rename_session', session_id, title:'Browser session proof'}, 'ok');
            const list = await send(6, {req:'list_sessions'}, 'sessions');
            if (!list.sessions.some(row => row.session_id === session_id)) throw Error('not listed');
            const folder = await send(7, {req:'list_directory', session_id, path:'notes'}, 'directory_entries');
            if (folder.entries.some(e => e.path === 'notes/outside')) throw Error('unexpected symlink');
            const preview = await send(8, {req:'read_file', session_id, path:'notes/README.md'}, 'file_content');
            if (!preview.content.includes('Remote project notes · Привет!')) throw Error('wrong file');
            await send(9, {req:'read_file', session_id, path:'notes/binary.bin'}, 'error');
        }
        return {paired:true, direct:'denied', ticket:issued.status, replay:'denied',
            version:hello.version, attached:!!attached.session.session_id, terminal:allowed};
    } finally { socket.close(); }
})()
"""


def launch_page(command, root, env, browser, origin):
    http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
    for path, headers in [('/pkg/', {}), ('/pkg/../devices.json', {}), ('/index.html?x=1', {}),
                          ('/boot.js', {'Host': 'wrong.invalid'}), ('/', {'Origin': 'https://wrong.invalid'})]:
        try:
            with http.open(urllib.request.Request(origin + path, headers=headers), timeout=3):
                raise RuntimeError('gateway served an unapproved path or origin')
        except urllib.error.HTTPError as denied:
            if denied.code != 404:
                raise
    # Use a fresh blank tab and let the real CLI choose the URL. The adapter
    # navigates via stdin so the one-shot fragment never appears in test logs.
    executable = root / 'chrome-agent'
    channel = root / 'open.sock'
    executable.write_text(f"""#!{sys.executable}
import socket, sys
with socket.socket(socket.AF_UNIX) as peer:
    peer.connect({str(channel)!r})
    peer.sendall(sys.argv[1].encode())
""")
    executable.chmod(0o700)
    subprocess.run([*browser, 'open', 'about:blank'], capture_output=True, check=True, timeout=15)
    with socket.socket(socket.AF_UNIX) as receiver:
        receiver.bind(str(channel))
        receiver.listen(1)
        receiver.settimeout(10)
        launched = subprocess.run([*command, 'web', '--browser', executable], env=env, cwd=root,
                                  capture_output=True, text=True, timeout=20)
        if launched.returncode or re.search(r'[0-9a-f]{32}|#pair=', launched.stdout + launched.stderr):
            raise RuntimeError('jcode web failed or printed a credential')
        peer, _ = receiver.accept()
        with peer:
            peer.settimeout(5)
            url = peer.recv(4096).decode()
    if not re.fullmatch(re.escape(origin) + r'/#pair=[a-f0-9]{32}', url):
        raise RuntimeError('launcher did not open the expected loopback origin')
    result = subprocess.run([*browser, 'eval', '--stdin'], input='location.assign(' + json.dumps(url) + ')',
                            text=True, capture_output=True, timeout=15)
    if result.returncode:
        raise RuntimeError('browser navigation failed')
    subprocess.run([*browser, 'wait', '--fn',
                    f"location.href === '{origin}/' && !!document.querySelector('#status')"],
                   check=True, timeout=20, stdout=subprocess.DEVNULL)


class TestProvider(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        body = json.dumps({"data": [{"id": "fake-model", "object": "model"}]}).encode()
        self.send_response(200)
        self.send_header('Content-Length', str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_POST(self):
        try:
            self.stream_reply()
        except (BrokenPipeError, ConnectionResetError):
            self.close_connection = True

    def stream_reply(self):
        request = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        messages = json.dumps(request.get('messages'))
        asking = 'Independent draft' in messages
        if 'Browser composer check' not in messages and not asking:
            self.send_error(400)
            return
        resumed = 'Unsent draft' in messages
        # The daemon can also issue a tool-free title request after a turn.
        if resumed and request.get('tools'):
            prompts = [json.dumps(m['content']) for m in request['messages'] if m['role'] == 'user']
            self.server.resumed_prompts.append([
                sum(key in prompt for prompt in prompts)
                for key in ('Browser composer check', 'Next message', 'Unsent draft')
            ])
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        use_tool = request.get('tools') and 'Next message' not in messages and 'tool_calls' not in messages
        if asking and use_tool:
            call = {'index': 0, 'id': 'ask-browser', 'type': 'function', 'function': {
                'name': 'ask', 'arguments': json.dumps({'questions': [{
                    'question': 'Which colour for the sample?',
                    'options': [{'label': 'Blue'}, {'label': 'Orange'}],
                }]}),
            }}
            self.server.question_sent = True
            deltas = [{'role': 'assistant', 'tool_calls': [call]}, {}]
        elif use_tool:
            call = {'index': 0, 'id': 'read-browser', 'type': 'function', 'function': {
                'name': 'read', 'arguments': json.dumps({'file_path': 'browser-proof.txt', 'intent': 'Read browser proof'}),
            }}
            deltas = [{'role': 'assistant', 'tool_calls': [call]}, {}]
        else:
            if request.get('tools') and asking:
                self.server.question_answered = any(
                    m['role'] == 'tool' and 'Orange' in json.dumps(m['content']) for m in request['messages']
                )
            elif request.get('tools') and not resumed and 'Next message' not in messages:
                self.server.read_ok = 'Text from the remote workspace' in messages
            deltas = [{'role': 'assistant', 'content': 'Private stream'}, {'content': ' complete'}, {}]
        for delta in deltas:
            choice = {'index': 0, 'delta': delta}
            if not delta:
                choice['finish_reason'] = 'tool_calls' if use_tool else 'stop'
            chunk = {'object': 'chat.completion.chunk', 'model': 'fake-model',
                     'id': 'browser-fixture', 'choices': [choice]}
            self.wfile.write(b'data: ' + json.dumps(chunk).encode() + b'\n\n')
            self.wfile.flush()
            if 'role' in delta:
                if 'Next message' in messages and not resumed:
                    self.server.resume.wait(timeout=20)
                    self.close_connection = True
                    return
                time.sleep(0.5)
        self.wfile.write(b'data: [DONE]\n\n')


def check_shell_closed(pid_path):
    pid = int(pid_path.read_text())
    if pid <= 1:
        raise RuntimeError('invalid fixture shell PID')
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        try:
            os.kill(pid, 0)
        except ProcessLookupError:
            return
        time.sleep(0.05)
    raise RuntimeError('terminal process outlived its owning connection')


@contextmanager
def voice_server(enabled):
    if not enabled:
        yield None
        return

    from websockets.sync.server import serve
    from websockets.exceptions import ConnectionClosed
    clips = []

    def recognize(ws):
        try:
            config = json.loads(ws.recv(timeout=5))
            if (config['sample_rate'], config['num_channels'], config['audio_format']) != (16000, 1, 'pcm_s16le'):
                raise RuntimeError('unexpected audio format')
            audio = bytearray()
            for message in ws:
                if isinstance(message, bytes):
                    audio.extend(message)
                elif message == '':
                    if not any(audio) or len(audio) < 3200:
                        raise RuntimeError('no synthetic audio received')
                    clips.append(len(audio))
                    ws.send(json.dumps({'tokens': [{'text': 'dictated locally', 'is_final': True}]}))
                    ws.send(json.dumps({'tokens': [], 'finished': True}))
                    return
        except ConnectionClosed:
            return

    with serve(recognize, '127.0.0.1', 0) as endpoint:
        Thread(target=endpoint.serve_forever, daemon=True).start()
        try:
            yield endpoint.socket.getsockname()[1]
            if len(clips) != 1:
                raise RuntimeError(f'expected exactly one submitted recording, got {len(clips)}')
        finally:
            endpoint.shutdown()


def drive_voice(run, click, screenshot):
    # Only the microphone is substituted. Chrome records and decodes a real MediaStream.
    installed = run('eval', r"""(() => {
        const context = new AudioContext();
        const tone = context.createOscillator();
        const destination = context.createMediaStreamDestination();
        tone.connect(destination);
        tone.start();
        window.voiceTracks = [];
        let denied = true;
        navigator.mediaDevices.getUserMedia = async () => {
            if (denied) {
                denied = false;
                throw new DOMException('Denied', 'NotAllowedError');
            }
            await context.resume();
            const stream = destination.stream.clone();
            window.voiceTracks.push(stream.getAudioTracks()[0]);
            return stream;
        };
        return navigator.mediaDevices.getUserMedia.toString().includes('voiceTracks');
    })()""")
    if installed != 'true':
        raise RuntimeError('refusing to access a physical microphone')
    width, height = json.loads(run('eval', '[innerWidth, innerHeight]'))
    click(width - 120, height - 34)
    run('wait', '350')
    run('screenshot', str(screenshot.with_name('voice-denied.png')))
    click(width - 120, height - 34)
    run('wait', '--fn', "window.voiceTracks.length === 1")
    run('wait', '400')
    run('screenshot', str(screenshot.with_name('voice-recording.png')))
    click(width - 250, height - 34)
    run('wait', '--fn', "window.voiceTracks[0].readyState === 'ended'")
    run('wait', '--fn', "document.activeElement.value === 'Independent draft'")
    click(width - 120, height - 34)
    run('wait', '--fn', "window.voiceTracks.length === 2")
    run('wait', '750')
    click(width - 120, height - 34)
    run('wait', '--fn', "window.voiceTracks[1].readyState === 'ended' && document.activeElement.value === 'Independent draft dictated locally'")
    run('wait', '250')
    run('screenshot', str(screenshot.with_name('voice-transcript.png')))
    run('keyboard', 'inserttext', '!')
    run('wait', '--fn', "document.activeElement.value === 'Independent draft dictated locally!'")
    click(width - 120, height - 34)
    run('wait', '--fn', "window.voiceTracks.length === 3")
    click(248 + 47, 26)
    run('wait', '--fn', "window.voiceTracks[2].readyState === 'ended'")
    run('wait', '200')
    click(92, 98)
    run('wait', '--fn', "document.activeElement.value === 'Independent draft dictated locally!'")


def drive_catalog(browser, screenshot, scrollback, daemon, restart, terminal_project, voice):
    def run(*args):
        return subprocess.check_output([*browser, *args], text=True, timeout=15).strip()

    def click(x, y):
        run('mouse', 'move', str(x), str(y))
        run('mouse', 'down')
        run('mouse', 'up')

    run('wait', '--fn', "document.querySelector('canvas') && document.querySelector('#status').textContent === 'Connected'")
    run('wait', '700')
    run('screenshot', str(screenshot))
    click(92, 98)
    run('wait', '--fn', "document.querySelector('#status').textContent === 'Attached · Browser session proof'")
    run('wait', '300')
    run('screenshot', str(screenshot.with_name('history.png')))
    if scrollback:
        click(248 + 190, 26)
        run('wait', '600')
        run('screenshot', str(screenshot.with_name('earlier.png')))
    click(248 + 123, 26)
    run('wait', '350')
    run('screenshot', str(screenshot.with_name('files.png')))
    click(248 + 90, 102)
    run('wait', '350')
    run('screenshot', str(screenshot.with_name('folder.png')))
    click(248 + 90, 109)
    run('wait', '350')
    run('screenshot', str(screenshot.with_name('preview.png')))
    click(248 + 30, 63)
    run('wait', '300')
    click(248 + 75, 130)
    run('wait', '300')
    run('screenshot', str(screenshot.with_name('binary.png')))
    click(248 + 123, 26)
    run('wait', '200')
    if terminal_project:
        click(248 + 187, 26)
        run('wait', '650')
        run('screenshot', str(screenshot.with_name('terminal-open.png')))
        run('keyboard', 'inserttext', 'echo Browser-PTY; echo $$ > explicit.pid; stty size > ui-size.txt')
        run('press', 'Enter')
        run('wait', '800')
        run('screenshot', str(screenshot.with_name('terminal.png')))
        rows, cols = map(int, (terminal_project / 'ui-size.txt').read_text().split())
        if rows <= 2 or cols <= 2:
            raise RuntimeError('unexpected browser terminal dimensions')
        click(248 + 128, 26)
        run('wait', '300')
        check_shell_closed(terminal_project / 'explicit.pid')
    run('keyboard', 'inserttext', 'Browser composer check')
    run('wait', '200')
    run('screenshot', str(screenshot.with_name('draft.png')))
    run('wait', '--fn', "document.activeElement.value === 'Browser composer check'")
    run('press', 'Enter')
    run('wait', '--fn', "document.querySelector('#status').textContent === 'Ready' && document.activeElement.value === ''")
    run('wait', '300')
    run('screenshot', str(screenshot.with_name('reply.png')))
    width, height = json.loads(run('eval', '[innerWidth, innerHeight]'))
    click(248 + 68, height - 150)
    run('wait', '250')
    run('screenshot', str(screenshot.with_name('tool.png')))
    click(248 + 62, height - 35)
    run('keyboard', 'inserttext', 'Next message')
    run('wait', '--fn', "document.activeElement.value === 'Next message'")
    click(248 + 47, 26)
    run('wait', '--fn', "document.querySelector('#status').textContent === 'Connected'")
    run('wait', '200')
    click(92, 98)
    run('wait', '--fn', "document.querySelector('#status').textContent.startsWith('Attached') && document.activeElement.value === 'Next message'")
    run('screenshot', str(screenshot.with_name('reopen.png')))
    run('press', 'Enter')
    run('wait', '--fn', "document.querySelector('#status').textContent === 'Streaming…'")
    click(width - 45, height - 34)
    run('wait', '--fn', "['Ready', 'Stopped'].includes(document.querySelector('#status').textContent) && document.activeElement.value === ''")
    run('wait', '300')
    run('screenshot', str(screenshot.with_name('stop.png')))
    run('keyboard', 'inserttext', 'Unsent draft')
    run('wait', '--fn', "document.activeElement.value === 'Unsent draft'")
    daemon.terminate()
    run('wait', '--fn', "document.querySelector('#status').textContent.startsWith('Disconnected') && document.activeElement.value === 'Unsent draft'")
    run('wait', '300')
    run('screenshot', str(screenshot.with_name('disconnect.png')))
    daemon.wait(timeout=10)
    restart()
    run('wait', '--fn', "document.querySelector('#status').textContent.startsWith('Attached') && document.activeElement.value === 'Unsent draft'")
    run('wait', '250')
    run('screenshot', str(screenshot.with_name('restored.png')))
    run('press', 'Enter')
    run('wait', '--fn', "document.querySelector('#status').textContent === 'Ready' && document.activeElement.value === ''")
    run('wait', '250')
    run('screenshot', str(screenshot.with_name('resumed.png')))
    click(224, 63)
    run('wait', '--fn', "document.querySelector('#status').textContent.startsWith('Attached') && !document.querySelector('#status').textContent.endsWith('Browser session proof')")
    run('wait', '300')
    run('keyboard', 'inserttext', 'Independent draft')
    run('wait', '--fn', "document.activeElement.value === 'Independent draft'")
    run('screenshot', str(screenshot.with_name('workspace.png')))
    click(93, 132)
    run('wait', '--fn', "document.querySelector('#status').textContent.endsWith('Browser session proof') && document.activeElement.value === ''")
    run('wait', '250')
    click(93, 132)
    run('wait', '--fn', "document.activeElement.value === 'Independent draft'")
    if voice:
        drive_voice(run, click, screenshot)
    run('press', 'Enter')
    run('wait', '1750')
    run('screenshot', str(screenshot.with_name('ask.png')))
    click(248 + 64, height - 139)
    run('wait', '250')
    run('screenshot', str(screenshot.with_name('ask-selected.png')))
    click(248 + 64, height - 94)
    run('wait', '--fn', "document.querySelector('#status').textContent === 'Ready'")
    run('wait', '250')
    run('screenshot', str(screenshot.with_name('ask-complete.png')))
    if terminal_project:
        click(248 + 187, 26)
        run('wait', '550')
        run('keyboard', 'inserttext', 'echo $$ > revoke.pid')
        run('press', 'Enter')
        run('wait', '350')


def probe(binary, root, screenshot, provider_port, scrollback, terminal, voice_port):
    home, data = root / 'home', root / 'data'
    home.mkdir()
    data.mkdir()
    project = root / 'Browser project'
    (project / 'notes').mkdir(parents=True)
    (project / 'browser-proof.txt').write_text('Text from the remote workspace\n')
    (project / 'notes' / 'README.md').write_text('Remote project notes · Привет!\n')
    (project / 'notes' / 'binary.bin').write_bytes(bytes([255, 254]))
    (project / 'notes' / 'outside').symlink_to(home)
    with socket.socket() as reservation:
        reservation.bind(('127.0.0.1', 0))
        port = reservation.getsockname()[1]
        origin = f'http://127.0.0.1:{port}'
        (data / 'config.toml').write_text(
            "[gateway]\nharness_enabled = true\nbind_addr = '127.0.0.1'\n"
            f"port = {port}\nharness_browser_origin = '{origin}'\n"
            + ('harness_browser_terminal = true\n' if terminal else '')
            + (f"[dictation]\nbackend = 'soniox'\nbase_url = 'ws://127.0.0.1:{voice_port}/voice'\n" if voice_port else '')
        )
        env = dict(PATH='/usr/bin:/bin', HOME=home, JCODE_HOME=data, TMPDIR=root,
                   JCODE_RUNTIME_DIR=root, JCODE_TEST_SESSION='1', JCODE_NO_MENUBAR='1',
                   JCODE_TELEMETRY='off', JCODE_GATEWAY_ENABLED='1',
                   OPENAI_COMPAT_API_KEY='synthetic-gateway-key',
                   JCODE_OPENAI_COMPAT_API_BASE=f'http://127.0.0.1:{provider_port}/v1',
                   JCODE_OPENAI_COMPAT_DEFAULT_MODEL='fake-model')
        if voice_port:
            env['SONIOX_API_KEY'] = 'synthetic-local-voice'
        command = [binary, '--no-update', '--no-selfdev', '--socket', root / 'app.sock']

    def issue_invite():
        pair = subprocess.run([*command, 'pair', '--harness'], env=env, cwd=root,
                              capture_output=True, text=True, timeout=20, check=True)
        invite = re.search(r'Desktop pairing code: (\S+)', pair.stderr)
        if not invite:
            raise RuntimeError('no Harness invite from isolated CLI')
        return invite.group(1)

    invite = issue_invite()
    browser = ['agent-browser', '--cdp', '9333', '--session', 'gateway-' + secrets.token_hex(6), '--pin-tab']
    daemon = None

    def restart():
        nonlocal daemon
        daemon = subprocess.Popen([*command, '--provider', 'openai-compatible', '--model', 'fake-model', 'serve'],
                                  env=env, cwd=root, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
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

    try:
        restart()
        subprocess.run([*browser, 'tab', 'new', '--label', 'gateway', origin + '/health'],
                       check=True, stdout=subprocess.DEVNULL, timeout=15)
        try:
            script = (f'const seed={json.dumps(bool(screenshot))}, expectedOrigin={json.dumps(origin)}, privateRoot={json.dumps(str(project))}, '
                      f'terminal={json.dumps(terminal)}, scrollback={json.dumps(scrollback)}, invite={json.dumps(invite)};\n' + PROBE)
            result = subprocess.run([*browser, 'eval', '--stdin'], input=script, text=True,
                                    capture_output=True, timeout=30)
            if result.returncode:
                raise RuntimeError('browser probe failed without disclosing credentials')
            proof = json.loads(result.stdout)
            if terminal and (project / 'remote-size.txt').read_text().strip() != '21 91':
                raise RuntimeError('terminal ran outside the project or did not resize')
            if terminal and not screenshot:
                check_shell_closed(project / 'disconnect.pid')
            if screenshot and proof.get('attached'):
                launch_page(command, root, env, browser, origin)
                drive_catalog(browser, screenshot, scrollback, daemon, restart, project if terminal else None, bool(voice_port))
                # Re-pairing this test device invalidates the original device credential.
                replacement = urllib.request.Request(origin + '/pair', data=json.dumps({
                    'code': issue_invite(), 'scope': 'harness',
                    'device_name': 'Local Desktop Web', 'device_id': 'local-desktop-web',
                }).encode(), headers={'Content-Type': 'application/json'})
                http = urllib.request.build_opener(urllib.request.ProxyHandler({}))
                with http.open(replacement, timeout=5) as reply:
                    if reply.status != 200:
                        raise RuntimeError('fixture re-pair failed')
                subprocess.run([*browser, 'wait', '--fn',
                                "document.querySelector('#status').textContent === 'Access denied'"],
                               check=True, timeout=25, stdout=subprocess.DEVNULL)
                if terminal:
                    check_shell_closed(project / 'revoke.pid')
                proof.update(voice=bool(voice_port), web_command=True, selected_in_gpui=True, turn_completed=True, draft_restored=True,
                             stopped=True, draft_at_disconnect=True, reconnected=True, revoked=True,
                             tool_result=True, workspace_switch=True, files=True, question=True)
            return proof
        finally:
            subprocess.run([*browser, 'tab', 'close', 'gateway'], stdout=subprocess.DEVNULL, timeout=10)
    finally:
        if daemon is not None and daemon.poll() is None:
            daemon.terminate()
            try:
                daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                daemon.kill()
                daemon.wait()


if __name__ == '__main__':
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('binary', type=Path, help='path to the jcode binary to verify')
    parser.add_argument('--catalog', type=Path, help='also exercise the built GPUI catalog and save its screenshot')
    parser.add_argument('--scrollback', action='store_true', help='seed an extra page and capture earlier.png')
    parser.add_argument('--terminal', action='store_true', help='enable and exercise an isolated browser PTY')
    parser.add_argument('--voice', action='store_true', help='exercise synthetic audio against a private mock recognizer')
    args = parser.parse_args()
    if args.voice and not args.catalog:
        parser.error('--voice requires --catalog')
    if args.scrollback and not args.catalog:
        parser.error('--scrollback requires --catalog')
    os.umask(0o077)
    with tempfile.TemporaryDirectory(prefix='jw-', dir=os.environ.get('JCODE_SCRATCH_DIR')) as directory:
        with ThreadingHTTPServer(('127.0.0.1', 0), TestProvider) as provider:
            provider.resume = Event()
            provider.resumed_prompts = []
            provider.read_ok = False
            provider.question_sent = False
            provider.question_answered = False
            Thread(target=provider.serve_forever, daemon=True).start()
            try:
                with voice_server(args.voice) as port:
                    proof = probe(args.binary.resolve(strict=True), Path(directory), args.catalog,
                                  provider.server_port, args.scrollback, args.terminal, port)
                if args.catalog and not (provider.question_sent and provider.question_answered):
                    raise RuntimeError('ask fixture was not answered with Orange')
                if args.catalog and not provider.read_ok:
                    raise RuntimeError('the real read tool did not return the fixture')
                if args.catalog and provider.resumed_prompts != [[1, 1, 1]]:
                    raise RuntimeError(f'expected one of each user prompt, got {provider.resumed_prompts}')
            finally:
                provider.resume.set()
                provider.shutdown()
    print(json.dumps(proof, sort_keys=True))
    if not (proof.get('attached') and proof.get('version') == 1 and proof.get('replay') == 'denied'):
        raise SystemExit(1)
