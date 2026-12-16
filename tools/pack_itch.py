#!/usr/bin/env python3
"""Make a trunk build fit to publish on itch.io: python3 tools/pack_itch.py dist-itch

- Removes assets/local (third-party test model and the splash renders made from it: never
  published) and trunk's leftovers.
- Sets window.gtiDefaults = { model: 'none' } in the page, so the game keeps its code-built car,
  the loading screen draws its own car and the credits leave the model out.
"""
import pathlib, shutil, sys

dist = pathlib.Path(sys.argv[1])
for name in ('assets/local', '.stage', '.trunk-lock'):
    p = dist / name
    if p.is_dir():
        shutil.rmtree(p)
    elif p.exists():
        p.unlink()
page = dist / 'index.html'
html = page.read_text()
tag = "<script>window.gtiDefaults = { model: 'none' };</script>"
if tag not in html:
    assert '<head>' in html
    html = html.replace('<head>', '<head>\n    ' + tag, 1)
    page.write_text(html)
left = [str(p) for p in dist.rglob('*') if p.suffix in ('.glb', '.gltf') or 'splash-' in p.name]
assert not left, left
print('packed', dist, sum(p.stat().st_size for p in dist.rglob('*') if p.is_file()) // 1024, 'KiB')
