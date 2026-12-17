"""Minimal 3-page PDF: text, Info metadata, outline. No external deps."""
pages = [
    "Chapter One\n\nAlice was beginning to get very tired of sitting by her sister.",
    "Chapter Two\n\nSo she was considering in her own mind (as well as she could).",
    "Chapter Three\n\n'Would you like a little more tea?' the March Hare asked.",
]
objs = []

def content_stream(text):
    """The drawing commands that put the text on a page, a line under a line."""
    lines = []
    y = 750
    for part in text.split("\n"):
        e = part.replace("\\", r"\\").replace("(", r"\(").replace(")", r"\)")
        lines.append(f"BT /F1 16 Tf 72 {y} Td ({e}) Tj ET")
        y -= 28
    return ("\n".join(lines)).encode("cp1252")

n_pages = len(pages)
font_id = 3
page_ids = [4 + i * 2 for i in range(n_pages)]
content_ids = [5 + i * 2 for i in range(n_pages)]
info_id = 4 + n_pages * 2
outline_id = info_id + 1
item_ids = [outline_id + 1 + i for i in range(n_pages)]

def add(body):
    """Adds an object to the file and returns its number."""
    objs.append(body if isinstance(body, bytes) else body.encode("cp1252"))
    return len(objs)

add(f"<< /Type /Catalog /Pages 2 0 R /Outlines {outline_id} 0 R /PageMode /UseOutlines >>")
add(f"<< /Type /Pages /Kids [{' '.join(f'{i} 0 R' for i in page_ids)}] /Count {n_pages} >>")
add("<< /Type /Font /Subtype /Type1 /BaseFont /Times-Roman /Encoding /WinAnsiEncoding >>")
for i in range(n_pages):
    add(f"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents {content_ids[i]} 0 R "
        f"/Resources << /Font << /F1 {font_id} 0 R >> >> >>")
    stream = content_stream(pages[i])
    add(b"<< /Length %d >>\nstream\n" % len(stream) + stream + b"\nendstream")
add(f"<< /Title (Alice in Wonderland - sample) /Author (Lewis Carroll) "
    f"/Subject (A generated sample PDF) /Creator (BookReader sample generator) >>")
add(f"<< /Type /Outlines /First {item_ids[0]} 0 R /Last {item_ids[-1]} 0 R /Count {n_pages} >>")
titles = ["Chapter One", "Chapter Two", "Chapter Three"]
for i in range(n_pages):
    prev = f"/Prev {item_ids[i-1]} 0 R" if i else ""
    nxt = f"/Next {item_ids[i+1]} 0 R" if i < n_pages - 1 else ""
    add(f"<< /Title ({titles[i]}) /Parent {outline_id} 0 R {prev} {nxt} "
        f"/Dest [{page_ids[i]} 0 R /XYZ 0 792 null] >>")

out = bytearray(b"%PDF-1.4\n")
offsets = []
for i, body in enumerate(objs, 1):
    offsets.append(len(out))
    out += f"{i} 0 obj\n".encode() + body + b"\nendobj\n"
xref = len(out)
out += f"xref\n0 {len(objs)+1}\n0000000000 65535 f \n".encode()
for off in offsets:
    out += f"{off:010d} 00000 n \n".encode()
out += (f"trailer\n<< /Size {len(objs)+1} /Root 1 0 R /Info {info_id} 0 R >>\n"
        f"startxref\n{xref}\n%%EOF\n").encode()

import sys
path = sys.argv[1]
open(path, "wb").write(out)
print(path, len(out), "bytes,", n_pages, "pages")
