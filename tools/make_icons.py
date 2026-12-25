"""Makes assets/icon.png and assets/icon.ico from the drawings in assets/logo.

    python tools/make_icons.py    (needs Pillow, and Edge or Chrome to draw)
"""
import pathlib, shutil, subprocess, tempfile
from PIL import Image

root = pathlib.Path(__file__).resolve().parent.parent
logo = root / "assets" / "logo"
places = [r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
          r"C:\Program Files\Google\Chrome\Application\chrome.exe"]
browser = next((p for p in places if pathlib.Path(p).exists()), None) or shutil.which("chromium")


def draw(svg: pathlib.Path) -> Image.Image:
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        d = pathlib.Path(d)
        page, out = d / "p.html", d / "o.png"
        page.write_text('<body style="margin:0;background:transparent">'
                        + svg.read_text("utf8").replace("<svg ", '<svg width="1024" height="1024" ', 1), "utf8")
        subprocess.run([browser, "--headless", "--disable-gpu", f"--user-data-dir={d / 'profile'}",
                        "--default-background-color=00000000", "--window-size=1024,1024",
                        f"--screenshot={out}", page.as_uri()], check=True, capture_output=True, timeout=60)
        return Image.open(out).convert("RGBA").copy()


big, small = draw(logo / "stork-market.svg"), draw(logo / "stork-market-small.svg")
of = lambda n: (small if n <= 24 else big).resize((n, n), Image.LANCZOS)
for n in (16, 24, 32, 48, 64, 128, 256, 512, 1024):
    of(n).save(logo / f"stork-market-{n}.png")
of(256).save(root / "assets" / "icon.png")
sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
of(256).save(root / "assets" / "icon.ico", sizes=[(n, n) for n in sizes], append_images=[of(n) for n in sizes[:-1]])
print("corner alpha", big.getpixel((2, 2))[3], "sizes", sorted(Image.open(root / "assets" / "icon.ico").info["sizes"]))
