#!/usr/bin/env python3
"""Build the standalone GPUI client for remote sessions and its static resources."""
import argparse
import hashlib
import json
import os
import platform
import tarfile
import tempfile
from pathlib import Path
import shutil
import subprocess


ROOT = Path(__file__).resolve().parents[1]
WEB = ROOT / 'web'
TARGET = ROOT / 'target' / 'web'
WASM = 'wasm32-unknown-unknown'


def bindgen(version):
    installed = shutil.which('wasm-bindgen')
    if installed and subprocess.check_output([installed, '--version'], text=True).strip() == f'wasm-bindgen {version}':
        return installed
    if (platform.system(), platform.machine(), version) != ('Darwin', 'arm64', '0.2.130'):
        raise SystemExit(f'Install wasm-bindgen-cli {version} to build the browser client')
    name = f'wasm-bindgen-{version}-aarch64-apple-darwin'
    expected = 'b90ddb9357f584b1af897d58ad77e4cce2b48fc17e2a967bc249a87f72809444'
    cache = Path(os.environ.get('CARGO_TARGET_DIR', TARGET)).resolve() / 'web-tools'
    cache.mkdir(parents=True, exist_ok=True)
    archive = cache / f'{name}.tar.gz'
    if not archive.exists() or hashlib.sha256(archive.read_bytes()).hexdigest() != expected:
        url = f'https://github.com/wasm-bindgen/wasm-bindgen/releases/download/{version}/{name}.tar.gz'
        with tempfile.NamedTemporaryFile(dir=cache) as tmp:
            subprocess.run(['curl', '-fsSL', '--retry', '3', '--max-time', '120', '-o', tmp.name, url], check=True)
            if hashlib.sha256(Path(tmp.name).read_bytes()).hexdigest() != expected:
                raise SystemExit('Unexpected wasm-bindgen archive checksum')
            shutil.copyfile(tmp.name, archive)
    tool = cache / name
    with tarfile.open(archive, 'r:gz') as package:
        with package.extractfile(f'{name}/wasm-bindgen') as source, tool.open('wb') as dest:
            shutil.copyfileobj(source, dest)
    tool.chmod(0o700)
    return tool


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--install', type=Path, help='stage only browser runtime assets into a fresh directory')
    args = parser.parse_args()
    destination = args.install.resolve() if args.install else TARGET
    if args.install and destination.exists():
        raise SystemExit(f'Web staging directory already exists: {destination}')
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--format-version', '1', '--locked', '--filter-platform', WASM],
        cwd=WEB,
    ))
    packages = {package['name']: package for package in metadata['packages']}
    version = packages['wasm-bindgen']['version']
    tool = bindgen(version)
    font_dir = Path(packages['gpui']['manifest_path']).parents[2] / 'assets/fonts/ibm-plex-sans'
    target = Path(os.environ.get('CARGO_TARGET_DIR', TARGET)).resolve() if args.install else TARGET
    profile = 'release' if args.install else 'debug'
    build = ['cargo' if os.environ.get('JCODE_BUILD_LEASE_FD') else 'justrust', 'build',
             '--locked', '--target', WASM, '--target-dir', target]
    if args.install:
        build.append('--release')
    subprocess.run(build, cwd=WEB, check=True)
    package = destination / 'pkg'
    package.mkdir(parents=True, exist_ok=True)
    subprocess.run([tool, '--target', 'web', '--no-typescript', '--out-dir', package,
                    target / WASM / profile / 'jcode_desktop_web.wasm'], check=True)
    for filename in ('IBMPlexSans-Regular.ttf', 'license.txt'):
        shutil.copyfile(font_dir / filename, package / filename)
    for filename in ('Lilex-Regular.ttf', 'OFL.txt'):
        shutil.copyfile(font_dir.parent / 'lilex' / filename, package / filename)
    for filename in ('index.html', 'boot.js', 'harness.mjs', 'terminal.mjs', 'voice.mjs'):
        shutil.copyfile(WEB / filename, destination / filename)
    print(f'Built {destination / "index.html"}')


if __name__ == '__main__':
    main()
