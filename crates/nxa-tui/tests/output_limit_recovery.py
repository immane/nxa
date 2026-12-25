"""Loopback Chat Completions output limits on standalone TUI, stdio and Server.

Run with the path to nxa-tui alongside nxa-headless and nxa-server. Python 3.7+.
"""
import http.client
import http.server
import json
import os
from pathlib import Path
import secrets
import socket
import subprocess
import sys
import tempfile
import threading
import time

from stage3_parity import (Provider, Tui, history_index, last_user_text, prepare_home,
                           stop_target, text_sse, write_config)

TRACE = 'private-fixture-trace'
PARTIAL = 'discarded-fixture-answer'
ANSWER = 'accepted-fixture-answer'


class Limits(Provider):
    def do_POST(self):
        payload = json.loads(self.rfile.read(int(self.headers['Content-Length'])))
        prompt = last_user_text(payload)
        self.requests.append(payload)
        self.send_response(200)
        self.send_header('Content-Type', 'text/event-stream')
        self.end_headers()
        if prompt == 'alpha':
            delta = {'reasoning_content': TRACE.ljust(55221, 'r')}
        elif len(self.requests) == 1:
            delta = {'content': PARTIAL}
        else:
            self.wfile.write(text_sse(ANSWER))
            return
        event = {'choices': [{'index': 0, 'delta': delta, 'finish_reason': 'length'}],
                 'usage': {'prompt_tokens': 1534, 'completion_tokens': 16384}}
        self.wfile.write(('data: ' + json.dumps(event) + '\n\ndata: [DONE]\n\n').encode())


def check_tui(binary, mode, home, workspace, config, prompt):
    tui = Tui(binary, mode, home, workspace, config)
    try:
        tui.wait(lambda: tui.contains('composer (fixed)') and tui.contains('m1 @ p'), 'ready', 30)
        tui.submit(prompt)
        outcome = 'LimitReached' if prompt == 'alpha' else 'Completed'
        tui.wait(lambda: 'finished: ' + outcome in tui.row(-1), outcome, 30)
        screen = ' '.join(''.join(row).strip() for row in tui.screen.cells)
        assert 'output limit' in screen, screen
        if prompt == 'alpha':
            assert 'reasoning' in screen and 'switch models' in screen, screen
        else:
            assert ANSWER in screen and 'retry planned' in screen, screen
        tui.quit()
    finally:
        tui.close()


def check_server(binary, home, workspace, config, prompt):
    token = secrets.token_hex(32)
    with socket.socket() as sock:
        sock.bind(('127.0.0.1', 0))
        port = sock.getsockname()[1]
    env = dict(HOME=str(home), XDG_CONFIG_HOME=str(home / 'config'), PATH=os.environ['PATH'],
               TEST_PROVIDER_KEY='synthetic', TEST_SERVER_TOKEN=token)
    with (home / 'server.log').open('wb') as log:
        proc = subprocess.Popen([
            binary.with_name('nxa-server'), '--port', str(port), '--config', config,
            '--auth-token-env', 'TEST_SERVER_TOKEN', '--session-store', history_index(home).parent,
        ], cwd=workspace, env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log,
            start_new_session=True)

    def request(path, body=None):
        conn = http.client.HTTPConnection('127.0.0.1', port, timeout=30)
        try:
            conn.request('GET' if body is None else 'POST', path,
                         None if body is None else json.dumps(body),
                         {'Authorization': 'Bearer ' + token, 'Content-Type': 'application/json'})
            response = conn.getresponse()
            assert response.status in (200, 201), (path, response.status, response.read())
            if not path.endswith('/events'):
                return json.loads(response.read())
            events = []
            for line in response:
                if line.startswith(b'data:'):
                    events.append(json.loads(line[5:]))
                    if events[-1]['terminal']:
                        return events
            raise AssertionError('missing terminal event')
        finally:
            conn.close()

    try:
        deadline = time.monotonic() + 30
        while True:
            try:
                request('/health')
                break
            except ConnectionRefusedError:
                assert proc.poll() is None and time.monotonic() < deadline, (home / 'server.log').read_text()
                time.sleep(0.05)
        session = '/sessions/' + request('/sessions', {'provider': 'p', 'model': 'm1'})['session']
        run = request(session + '/runs', {'input': prompt})['run']
        events = request(session + '/runs/' + run + '/events')
        [notice] = [e['detail'] for e in events if e['kind'] == 'model-response-discarded']
        terminal = events[-1]['detail']
        retry = prompt == 'beta'
        assert notice['output_limit'] == ('text' if retry else 'reasoning') and notice['retry'] is retry
        expected = 'completed' if retry else 'limit-reached'
        assert terminal['outcome'] == expected, terminal
        assert request(session + '/snapshot?run=' + run)['outcome'] == expected
        history = json.dumps(request(session + '/history')['items'])
        assert PARTIAL not in history and TRACE not in history
        if retry:
            assert ANSWER in history
        else:
            assert 'during reasoning' in terminal['error']['message']
    finally:
        stop_target(proc)


def check(binary, mode, root, prompt):
    home, workspace = prepare_home(root, mode + '-' + prompt)
    config = write_config(home)
    doc = json.loads(config.read_text())
    doc['models'][0].update(context_window_tokens=1000000)
    config.write_text(json.dumps(doc))
    Limits.requests = []
    if mode == 'server':
        check_server(binary, home, workspace, config, prompt)
    else:
        check_tui(binary, mode, home, workspace, config, prompt)
    assert len(Limits.requests) == (1 if prompt == 'alpha' else 2), len(Limits.requests)
    for request in Limits.requests:
        assert request['max_tokens'] == 65536 and 'reasoning_effort' not in request
    if prompt == 'beta':
        retry = json.dumps(Limits.requests[1])
        assert 'concise' in retry and PARTIAL not in retry
    store = history_index(home).parent
    assert store.is_dir()
    for path in store.rglob('*'):
        if path.is_file():
            data = path.read_bytes()
            assert TRACE.encode() not in data and PARTIAL.encode() not in data, path
    print(mode, 'reasoning-only: no retry' if prompt == 'alpha' else 'text: one concise retry', 'PASS')


if __name__ == '__main__':
    with tempfile.TemporaryDirectory() as directory, http.server.HTTPServer(('127.0.0.1', 0), Limits) as server:
        Provider.endpoint = 'http://127.0.0.1:%d/v1' % server.server_port
        worker = threading.Thread(target=server.serve_forever, daemon=True)
        worker.start()
        try:
            for backend in ('in-process', 'stdio', 'server'):
                for case in ('alpha', 'beta'):
                    check(Path(sys.argv[1]).resolve(), backend, Path(directory), case)
        finally:
            server.shutdown()
            worker.join()
