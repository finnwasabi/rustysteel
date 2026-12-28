"""Draws docs/images/banner.jpg and social-preview.jpg from the icon, the typeface and one picture. Needs Pillow and Microsoft Edge."""
import base64, io, os, subprocess, tempfile
from pathlib import Path
from PIL import Image, ImageOps

ROOT = Path(__file__).resolve().parent.parent
EDGE = Path(os.environ["ProgramFiles(x86)"], "Microsoft/Edge/Application/msedge.exe")
INK, DIM = "#fff", "#b1b1b1"


def data(kind, raw):
    return f"data:{kind};base64,{base64.b64encode(raw).decode()}"


def poster(name, size, tile, picture, fade, words):
    """`tile`: x, y, size of the icon. `picture`: x, y, height. `fade`: from where to where the picture comes out of the black."""
    w, h = size
    art = io.BytesIO()
    # The ground of the picture is nearly black. On pure black its edge would show.
    grey = ImageOps.grayscale(Image.open(ROOT / "design/art/fader.jpg")).point(lambda v: max(0, round((v - 10) * 255 / 245)))
    grey.save(art, "png")
    text = "".join(
        f'<text x="{x}" y="{y}" fill="{fill}" style="font-size:{px}px;font-stretch:{stretch}%;font-weight:{weight}">{s}</text>'
        for s, x, y, px, fill, stretch, weight in words
    )
    x, y, height = picture
    tx, ty, side = tile
    page = f"""<!DOCTYPE html><meta charset="utf-8"><style>
@font-face {{ font-family: Archivo; src: url({data("font/woff2", (ROOT / "apps/rustysteel-ui/web/fonts/archivo-latin.woff2").read_bytes())}); font-weight: 400 700; font-stretch: 100% 125%; }}
body {{ margin: 0; background: #000; }} svg {{ display: block; font-family: Archivo; }}</style>
<svg width="{w}" height="{h}" viewBox="0 0 {w} {h}">
<linearGradient id="g" gradientUnits="userSpaceOnUse" x1="{fade[0]}" x2="{fade[1]}"><stop stop-color="#000"/><stop offset="1" stop-color="#fff"/></linearGradient>
<mask id="m"><rect width="{w}" height="{h}" fill="url(#g)"/></mask>
<image href="{data("image/png", art.getvalue())}" x="{x}" y="{y}" height="{height}" mask="url(#m)"/>
<image href="{data("image/svg+xml", (ROOT / "assets/icon.svg").read_bytes())}" x="{tx}" y="{ty}" width="{side}" height="{side}"/>{text}</svg>"""
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as d:
        (Path(d) / "p.html").write_text(page, encoding="utf-8")
        subprocess.run([EDGE, "--headless=new", "--disable-gpu", "--hide-scrollbars", f"--user-data-dir={d}/profile", f"--window-size={w},{h}",
                        "--virtual-time-budget=3000", f"--screenshot={d}/p.png", (Path(d) / "p.html").as_uri()], check=True, capture_output=True, timeout=60)
        Image.open(Path(d) / "p.png").convert("RGB").save(ROOT / "docs/images" / name, quality=92, subsampling=0)


poster("banner.jpg", (1600, 420), (68, 62, 74), (980, -30, 480), (960, 1180),
       [("RustySteel", 160, 113, 38, INK, 125, 700), ("Game sound and clips,", 72, 226, 66, INK, 112, 700), ("made light.", 72, 298, 66, INK, 112, 700),
        ("The mixer, the microphone and the instant", 74, 346, 23, DIM, 100, 400), ("replay of your games, in one small app.", 74, 376, 23, DIM, 100, 400)])
poster("social-preview.jpg", (1280, 640), (64, 64, 84), (560, 0, 640), (560, 800),
       [("RustySteel", 170, 122, 46, INK, 125, 700), ("Game sound", 64, 276, 86, INK, 112, 700), ("and clips,", 64, 364, 86, INK, 112, 700),
        ("made light.", 64, 452, 86, INK, 112, 700), ("Mixer, microphone and instant replay", 66, 516, 29, DIM, 100, 400), ("for Windows. Free and open source.", 66, 556, 29, DIM, 100, 400)])
