#!/usr/bin/env python3
"""Build the standalone GPUI client for remote sessions and its static resources."""
import json
from pathlib import Path
import shutil
import subprocess


ROOT = Path(__file__).resolve().parents[1]
WEB = ROOT / 'web'
TARGET = ROOT / 'target' / 'web'
WASM = 'wasm32-unknown-unknown'


def main():
    metadata = json.loads(subprocess.check_output(
        ['cargo', 'metadata', '--format-version', '1', '--locked', '--filter-platform', WASM],
        cwd=WEB,
    ))
    packages = {package['name']: package for package in metadata['packages']}
    version = packages['wasm-bindgen']['version']
    tool = subprocess.check_output(['wasm-bindgen', '--version'], text=True).strip()
    if tool != f'wasm-bindgen {version}':
        raise SystemExit(f'Expected wasm-bindgen {version}, found {tool}')
    font_dir = Path(packages['gpui']['manifest_path']).parents[2] / 'assets/fonts/ibm-plex-sans'
    subprocess.run(['justrust', 'build', '--locked', '--target', WASM, '--target-dir', TARGET],
                   cwd=WEB, check=True)
    package = TARGET / 'pkg'
    subprocess.run(['wasm-bindgen', '--target', 'web', '--out-dir', package,
                    TARGET / WASM / 'debug' / 'jcode_desktop_web.wasm'], check=True)
    for filename in ('IBMPlexSans-Regular.ttf', 'license.txt'):
        shutil.copyfile(font_dir / filename, package / filename)
    for filename in ('index.html', 'boot.js', 'harness.mjs'):
        shutil.copyfile(WEB / filename, TARGET / filename)
    print(f'Built {TARGET / "index.html"}')


if __name__ == '__main__':
    main()
