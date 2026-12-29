"""Exercise the actual installers against a local release, without a GitHub login."""
import functools
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import subprocess
import tempfile
import threading

with tempfile.TemporaryDirectory() as root:
    folder = Path(root)
    handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory=root)
    with http.server.ThreadingHTTPServer(('127.0.0.1', 0), handler) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        env = dict(os.environ, HOME=root, CLABBY_INSTALL_DIR=str(folder / 'bin'),
                   CLABBY_RELEASE_URL=f'http://127.0.0.1:{server.server_port}',
                   GH_CONFIG_DIR=str(folder / 'gh'))
        for key in ('GH_TOKEN', 'GITHUB_TOKEN'):
            env.pop(key, None)
        if os.name == 'nt':
            command = ['powershell.exe', '-NoProfile', '-ExecutionPolicy', 'Bypass',
                       '-File', 'scripts/install.ps1']
            asset = 'clabby-windows-x64.exe'
            target = folder / 'bin/clabby.exe'
        else:
            command = ['sh', 'scripts/install.sh']
            asset = 'clabby-macos-arm64' if platform.system() == 'Darwin' else 'clabby-linux-x64'
            target = folder / 'bin/clabby'
        data = b'first release'
        (folder / asset).write_bytes(data)
        (folder / 'release.json').write_text(json.dumps(dict(version='0.4.0', commit='a'*40,
            sha256={asset: hashlib.sha256(data).hexdigest()}), indent=2))
        subprocess.run(command, env=env, check=True)
        assert target.read_bytes() == data
        target.write_bytes(b'old install')
        subprocess.run(command, env=env, check=True)
        assert target.read_bytes() == data
        (folder / asset).write_bytes(b'corrupt')
        assert subprocess.run(command, env=env).returncode != 0
        assert target.read_bytes() == data
        server.shutdown()
