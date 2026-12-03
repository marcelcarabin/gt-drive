#!/usr/bin/env python3
"""Pack a release build into a folder that can be published as a Claude artifact.

    trunk build --release --dist dist-rel --public-url ./
    python3 tools/pack_artifact.py dist-rel dist-artifact

- Leaves out assets/local (third-party test model, splash renders: never published); the page
  sets window.gtiDefaults = { model: 'none' }, so the game keeps its code-built car.
- The artifact host caps a file at 32 MiB, so the wasm goes out gzipped as engine-gz.wasm and the page
  inflates it with DecompressionStream before handing the bytes to wasm-bindgen.
- Paths are relative (--public-url ./): the artifact is served under its own prefix.
"""
import gzip, re, shutil, sys
from pathlib import Path

src, out = Path(sys.argv[1]), Path(sys.argv[2])
if out.exists():
    shutil.rmtree(out)
out.mkdir(parents=True)
wasm = next(src.glob('*_bg.wasm'))
js = next(p for p in src.glob('gti-drive-*.js'))
shutil.copy(js, out / js.name)
if (src / 'snippets').exists():
    shutil.copytree(src / 'snippets', out / 'snippets')
(out / 'engine-gz.wasm').write_bytes(gzip.compress(wasm.read_bytes(), 9))

html = (src / 'index.html').read_text()
# No local assets in this build.
html = html.replace('<head>', "<head>\n    <script>window.gtiDefaults = { model: 'none' };</script>", 1)
# The wasm preload (with its integrity hash) points at a file this build does not ship.
html = re.sub(r'<link rel="preload" href="[^"]*_bg\.wasm"[^>]*>', '', html)
# No subresource integrity: a host that re-encodes a file (compression, a byte-order mark) would
# make the browser refuse the script with no visible error.
html = re.sub(r' integrity="[^"]*"', '', html)
loader = """(async () => {
  const st = (s) => { if (window.gtiLoad) { window.gtiLoad.stage = s; window.gtiLoad.onchange(); } };
  st('Downloading the engine…');
  const res = await fetch('./engine-gz.wasm');
  if (!res.ok) throw new Error(`engine download failed: HTTP ${res.status}`);
  let buf = new Uint8Array(await res.arrayBuffer());
  // The host may already have inflated it (Content-Encoding); only inflate gzip bytes.
  st('Unpacking the engine…');
  if (buf[0] === 0x1f && buf[1] === 0x8b) buf = new Uint8Array(await new Response(new Blob([buf]).stream().pipeThrough(new DecompressionStream('gzip'))).arrayBuffer());
  st('Starting the engine…');
  return buf;
})()"""
html, n = re.subn(r"module_or_path: '[^']*_bg\.wasm'", 'module_or_path: await ' + loader, html)
assert n == 1, 'wasm init line not found'
(out / 'index.html').write_text(html)
for p in sorted(out.rglob('*')):
    if p.is_file():
        print(f'{p.relative_to(out)}  {p.stat().st_size / 1e6:.2f} MB')
