"""Makes test pictures with an IPTC headline (title) and caption (description)."""
import struct, sys
from pathlib import Path
from PIL import Image, ImageDraw

out = Path(sys.argv[1])
out.mkdir(parents=True, exist_ok=True)
LONG = "A long caption that needs several lines to show in full. " * 25
for n, (color, title) in enumerate(
    [("#7fb069", "First picture, June 1951"), ("#d9c5b2", LONG), ("#5b8e7d", None)], 1
):
    im = Image.new("RGB", (1600, 1200), color)
    ImageDraw.Draw(im).ellipse((500, 300, 1100, 900), fill="white")
    path = out / f"{n}.jpg"
    im.save(path)
    if title:
        rec = b""
        for field, text in (105, title), (120, "The description. " + title):
            text = text.encode()
            rec += bytes([0x1C, 2, field]) + struct.pack(">H", len(text)) + text
        rec += b"\0" * (len(rec) % 2)
        body = b"Photoshop 3.0\0" + b"8BIM\x04\x04\0\0" + struct.pack(">I", len(rec)) + rec
        jpg = path.read_bytes()
        path.write_bytes(jpg[:2] + b"\xff\xed" + struct.pack(">H", len(body) + 2) + body + jpg[2:])
(out / "4 broken.jpg").write_bytes(b"\xff\xd8 not really a picture")
