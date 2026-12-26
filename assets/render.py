"""Renders logo.svg to logo.png and app.ico, and doodles.svg to doodles.png, with Microsoft
Edge: python assets/render.py"""
import pathlib, struct, subprocess, tempfile
from concurrent.futures import ThreadPoolExecutor

here = pathlib.Path(__file__).resolve().parent
edge = r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"
logo, doodles = ((here / f).read_text("utf-8") for f in ("logo.svg", "doodles.svg"))
sizes = [16, 20, 24, 32, 48, 64, 128, 256]
DOODLES = 360
images = {}
with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
    tmp = pathlib.Path(tmp)

    def render(s):
        svg = doodles if s == DOODLES else logo
        page, png = tmp / f"{s}.html", tmp / f"{s}.png"
        sized = svg.replace("<svg ", f'<svg width="{s}" height="{s}" style="display:block" ', 1)
        page.write_text(f"<body style='margin:0;overflow:hidden'>{sized}", "utf-8")
        subprocess.run([edge, "--headless=new", "--disable-gpu", "--no-first-run",
            f"--user-data-dir={tmp}/profile{s}", "--default-background-color=00000000",
            "--force-device-scale-factor=1", f"--window-size={s},{s}",
            f"--screenshot={png}", page.as_uri()], check=True, capture_output=True, timeout=60)
        images[s] = png.read_bytes()
        assert struct.unpack(">II", images[s][16:24]) == (s, s), s

    with ThreadPoolExecutor(4) as pool:
        list(pool.map(render, [*sizes, DOODLES]))
(here / "logo.png").write_bytes(images[256])
(here / "doodles.png").write_bytes(images[DOODLES])
offset, head, body = 6 + 16 * len(sizes), struct.pack("<HHH", 0, 1, len(sizes)), b""
for s in sizes:
    data = images[s]
    head += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(data), offset + len(body))
    body += data
(here / "app.ico").write_bytes(head + body)
