#!/usr/bin/env python3
"""Independent cross-check of the page encoders of axross-printer.

A test tool, not shipped: it reads the files written by
crates/axross-printer-raster/tests/xcheck.rs and decodes them again with code
that shares nothing with the encoders (Python standard library only):

* PostScript: the DSC structure (PLRM 3rd ed. appendix G), the ASCII85 data
  with Python's own `base64.a85decode`, the RunLength data with an
  independent decoder, the flush of the ASCII85 filter after every image (the
  pattern of cairo's PostScript surface).
* PCLm: the PWG 5102.4 file layout (two header lines, classic xref table,
  strips top to bottom, one image XObject per strip) and the strip pixels
  (zlib / RunLength; JPEG strips are checked by their SOF marker).
* PCL 5: the escape sequence grammar of the PCL 5 Technical Reference
  (parameterised sequences, combined commands, binary data lengths), PackBits
  (TIFF 6.0) rows, and the page origin offset.
* PCL XL: the stream grammar (header line, data type tags, attribute tags,
  embedded data), the nesting of session/page/image, the raw image blocks.

Usage: xcheck.py DIR   (DIR has manifest.txt, written by the Rust test)
Exit status 0: everything agrees. The output ends with "XCHECK OK <n>".
"""
import base64
import re
import struct
import sys
import zlib


def fail(msg):
    print("XCHECK FAIL:", msg)
    sys.exit(1)


def expect(cond, msg):
    if not cond:
        fail(msg)


def rle_decode(b):
    """PostScript/PDF RunLengthDecode (PLRM 3rd ed. 3.13.3)."""
    out = bytearray()
    i = 0
    while i < len(b):
        c = b[i]
        i += 1
        if c == 128:
            return bytes(out), i
        if c < 128:
            out += b[i:i + c + 1]
            i += c + 1
        else:
            out += bytes([b[i]]) * (257 - c)
            i += 1
    fail("RunLength data without an EOD byte")


def packbits(b):
    """TIFF 6.0 PackBits as used by PCL 5 compression method 2."""
    out = bytearray()
    i = 0
    while i < len(b):
        n = b[i]
        i += 1
        if n < 128:
            out += b[i:i + n + 1]
            i += n + 1
        elif n > 128:
            out += bytes([b[i]]) * (257 - n)
            i += 1
    return bytes(out)


# ------------------------------------------------------------ PostScript

def check_ps(data, w, h, fmt, pages, pix):
    txt = data.decode("latin-1")
    expect(txt.startswith("%!PS-Adobe-3.0\n"), "PS: first line")
    expect(txt.rstrip().endswith("%%EOF"), "PS: ends with %%EOF")
    m = re.search(r"^%%Pages: (\d+)$", txt, re.M)
    expect(m and int(m.group(1)) == pages, "PS: %%Pages")
    expect(len(re.findall(r"^%%Page: ", txt, re.M)) == pages, "PS: %%Page count")
    expect(txt.count("showpage") == pages, "PS: showpage per page")
    expect(txt.count("setpagedevice") == pages, "PS: one setpagedevice per page")
    comps, bits = {"rgb": (3, 8), "gray": (1, 8), "mono": (1, 1)}[fmt]
    # every image: the dictionary, then ASCII85 to ~>, then the two flushfiles
    pos = 0
    for p in range(pages):
        i = txt.index(">> image\n", pos)
        d = txt[txt.rindex("<< /ImageType 1", 0, i):i]
        expect(re.search(r"/Width %d\b" % w, d), "PS: width")
        expect(re.search(r"/Height %d\b" % h, d), "PS: height")
        expect(re.search(r"/BitsPerComponent %d\b" % bits, d), "PS: bits")
        j = txt.index("~>", i)
        a85 = txt[i + len(">> image\n"):j]
        expect(all(c in "!\"#$%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstu\nz" for c in a85), "PS: ASCII85 alphabet")
        raw = base64.a85decode(a85.replace("\n", "").encode(), adobe=False)
        img, used = rle_decode(raw)
        expect(used == len(raw), "PS: bytes after the RunLength EOD inside the ASCII85 data")
        stride = (w * comps * bits + 7) // 8
        expect(len(img) == stride * h, "PS: image size %d != %d" % (len(img), stride * h))
        expect(img == pix[p], "PS: pixels of page %d differ" % (p + 1))
        # the stream must continue with the flush of both filters
        rest = txt[j + 2:]
        expect(rest.startswith("\naxa status { axa flushfile } if\ngrestore\nshowpage\n"),
               "PS: after the image data comes the flush of the ASCII85 filter (as cairo does): %r" % rest[:60])
        pos = j
    # the filters are defined from the stream before the dictionary uses them
    expect(txt.count("/axa currentfile /ASCII85Decode filter def") == pages, "PS: ASCII85 filter per page")
    expect(txt.count("/DataSource axa /RunLengthDecode filter") == pages, "PS: RunLength filter over the ASCII85 one per page")


# ------------------------------------------------------------ PCLm

def check_pclm(data, w, h, fmt, pages, pix, comp, dpi, media):
    expect(data.startswith(b"%PDF-1.7\n%PCLm 1.0\n"), "PCLm: the first two lines are %PDF-1.7 and %PCLm 1.0")
    sx = data.rindex(b"startxref\n")
    off = int(data[sx + 10:].split(b"\n")[0])
    expect(data[off:off + 5] == b"xref\n", "PCLm: startxref points at xref")
    head, *entries = data[off + 5:sx].split(b"\n")
    n = int(head.split()[1])
    offs = {}
    for k, e in enumerate(entries[:n]):
        if e.rstrip().endswith(b"n"):
            o = int(e[:10])
            expect(data[o:].startswith(b"%d 0 obj" % k), "PCLm: xref entry %d" % k)
            offs[k] = o
    expect(data.endswith(b"%%EOF\n") or data.rstrip().endswith(b"%%EOF"), "PCLm: %%EOF")

    def obj(k):
        s = offs[k]
        e = data.index(b"endobj", s)
        return data[s:e]

    def stream_of(body):
        a = body.index(b"stream\n") + 7
        b = body.rindex(b"\nendstream")
        return body[a:b]

    cat = [k for k in offs if b"/Type /Catalog" in obj(k)]
    expect(len(cat) == 1, "PCLm: one catalog")
    tree = int(re.search(rb"/Pages (\d+) 0 R", obj(cat[0])).group(1))
    t = obj(tree)
    expect(int(re.search(rb"/Count (\d+)", t).group(1)) == pages, "PCLm: page count")
    kids = [int(x) for x in re.findall(rb"(\d+) 0 R", re.search(rb"/Kids \[(.*?)\]", t, re.S).group(1))]
    expect(len(kids) == pages, "PCLm: kids")
    comps = 3 if fmt == "rgb" else 1
    for p, kid in enumerate(kids):
        pg = obj(kid)
        mb = re.search(rb"/MediaBox \[0 0 (\d+) (\d+)\]", pg)
        expect((int(mb.group(1)), int(mb.group(2))) == media, "PCLm: MediaBox")
        content = stream_of(obj(int(re.search(rb"/Contents (\d+) 0 R", pg).group(1)))).decode("latin-1")
        xo = dict((a.decode(), int(b)) for a, b in re.findall(rb"/(\w+) (\d+) 0 R", re.search(rb"/XObject <<(.*?)>>", pg, re.S).group(1)))
        # the page content: one global scale to points, then one strip per q ... Q
        scale = re.match(r"\s*([\d.]+) 0 0 ([\d.]+) 0 0 cm", content)
        expect(scale and abs(float(scale.group(1)) - 72.0 / dpi) < 0.01, "PCLm: the scale 72/dpi")
        strips = re.findall(r"q\s+(\d+) 0 0 (\d+) 0 (\d+) cm\s+/(\w+) Do\s+Q", content)
        expect(len(strips) == len(xo) and strips, "PCLm: strips in the content")
        y_expect = h
        rows = bytearray()
        for sw, sh, sy, name in strips:
            sw, sh, sy = int(sw), int(sh), int(sy)
            expect(sw == w, "PCLm: strip width")
            y_expect -= sh
            expect(sy == y_expect, "PCLm: strips run top to bottom without a gap (%d != %d)" % (sy, y_expect))
            im = obj(xo[name])
            for key in (rb"/Subtype /Image", rb"/Type /XObject", rb"/BitsPerComponent 8"):
                expect(key in im, "PCLm: %r missing in a strip" % key)
            expect((b"/DeviceRGB" if fmt == "rgb" else b"/DeviceGray") in im, "PCLm: colour space")
            expect(int(re.search(rb"/Width (\d+)", im).group(1)) == w and int(re.search(rb"/Height (\d+)", im).group(1)) == sh, "PCLm: strip size")
            body = stream_of(im)
            if comp == "flate":
                expect(b"/FlateDecode" in im, "PCLm: filter")
                rows += zlib.decompress(body)
            elif comp == "rle":
                expect(b"/RunLengthDecode" in im, "PCLm: filter")
                rows += rle_decode(body)[0]
            else:
                expect(b"/DCTDecode" in im, "PCLm: filter")
                expect(body[:2] == b"\xff\xd8" and body[-2:] == b"\xff\xd9", "PCLm: JPEG markers")
                k = 2
                while body[k] == 0xFF and body[k + 1] not in (0xC0, 0xC2):
                    k += 2 + struct.unpack(">H", body[k + 2:k + 4])[0]
                jh, jw = struct.unpack(">HH", body[k + 5:k + 9])
                expect((jw, jh) == (w, sh) and body[k + 9] == comps, "PCLm: the JPEG header agrees with the strip")
        expect(y_expect == 0, "PCLm: the strips cover the page height")
        if comp != "jpeg":
            expect(bytes(rows) == pix[p], "PCLm: pixels of page %d differ" % (p + 1))


# ------------------------------------------------------------ PCL 5

def check_pcl5(data, w, h, pages, pix, dpi, copies):
    """Parse by the grammar of the PCL 5 Technical Reference, chapter 2."""
    i = 0
    n = len(data)
    pos = [0, 0]
    cur = None
    got = []
    blank = 0
    stride = (w + 7) // 8
    cmds = []
    while i < n:
        c = data[i]
        if c == 0x0C:
            i += 1
            continue
        expect(c == 0x1B, "PCL5: byte 0x%02x outside an escape sequence at %d" % (c, i))
        i += 1
        if data[i] in b"E":  # ESC E: printer reset
            i += 1
            if cur is not None:
                got.append(cur)
                cur = None
            continue
        pc, gc = data[i], data[i + 1]
        expect(0x21 <= pc <= 0x2F and 0x60 <= gc <= 0x7E, "PCL5: parameterised sequence at %d" % i)
        i += 2
        while True:
            m = re.match(rb"[+-]?\d*\.?\d*", data[i:i + 24])
            txt = m.group(0)
            i += len(txt)
            term = data[i]
            i += 1
            val = int(float(txt)) if txt not in (b"", b"+", b"-") else 0
            rel = txt[:1] in (b"+", b"-")
            key = (chr(pc) + chr(gc) + chr(term).upper())
            cmds.append((key, val))
            if key == "*pX":
                pos[0] = pos[0] + val if rel else val
            elif key == "*pY":
                pos[1] = pos[1] + val if rel else val
            elif key == "*rA":
                cur = {"origin": tuple(pos), "rows": []}
                blank = 0
            elif key == "*bY":
                blank += val
            elif key == "*bW":
                row = packbits(data[i:i + val])
                i += val
                for _ in range(blank):
                    cur["rows"].append(bytes(stride))
                blank = 0
                cur["rows"].append(row.ljust(stride, b"\0")[:stride])
            elif key == "*rC":
                got.append(cur)
                cur = None
            if 0x40 <= term <= 0x5E:
                break
            expect(0x60 <= term <= 0x7E, "PCL5: terminator 0x%02x" % term)
    expect(len(got) == pages, "PCL5: %d pages, wanted %d" % (len(got), pages))
    expect(("&lX", copies) in cmds, "PCL5: copies")
    expect(("*tR", dpi) in cmds, "PCL5: resolution")
    off = -((dpi + 5) // 6)
    for p, pg in enumerate(got):
        expect(pg["origin"] == (off, off), "PCL5: the page starts 1/6 inch outside the logical page: %r" % (pg["origin"],))
        rows = pg["rows"]
        rows += [bytes(stride)] * (h - len(rows))  # trailing blank rows are not sent
        expect(b"".join(rows) == pix[p], "PCL5: pixels of page %d differ" % (p + 1))


# ------------------------------------------------------------ PCL XL

def check_xl(data, w, h, fmt, pages, pix, dpi):
    """Parse by the stream grammar of the PCL XL Protocol Class 2.0 feature reference."""
    nl = data.index(b"\n")
    hdr = data[:nl]
    expect(hdr.startswith(b") HP-PCL XL;2;0"), "XL: header line %r" % hdr)
    i = nl + 1
    n = len(data)
    sizes = {0xC0: 1, 0xC1: 2, 0xC2: 4, 0xC3: 2, 0xC4: 4, 0xC5: 4}
    ops = []
    pending = {}
    attrs = []
    val_stack = []
    image = None
    imgs = []
    while i < n:
        t = data[i]
        i += 1
        if t in sizes:
            sz = sizes[t]
            val_stack.append(("v", data[i:i + sz]))
            i += sz
        elif 0xD0 <= t <= 0xD5:  # xy
            sz = sizes[0xC0 + (t - 0xD0)]
            val_stack.append(("xy", data[i:i + 2 * sz]))
            i += 2 * sz
        elif 0xC8 <= t <= 0xCD:  # array: length is itself a typed value
            lt = data[i]
            i += 1
            ln = data[i] if lt == 0xC0 else struct.unpack("<H", data[i:i + 2])[0]
            i += 1 if lt == 0xC0 else 2
            sz = sizes[0xC0 + (t - 0xC8)]
            val_stack.append(("arr", data[i:i + ln * sz]))
            i += ln * sz
        elif t in (0xF8, 0xF9):
            aid = data[i] if t == 0xF8 else struct.unpack("<H", data[i:i + 2])[0]
            i += 1 if t == 0xF8 else 2
            expect(val_stack, "XL: attribute %#x without a value" % aid)
            pending[aid] = val_stack.pop()
        elif t in (0xFA, 0xFB):
            ln = struct.unpack("<I", data[i:i + 4])[0] if t == 0xFA else data[i]
            i += 4 if t == 0xFA else 1
            blk = data[i:i + ln]
            expect(len(blk) == ln, "XL: embedded data truncated")
            i += ln
            expect(ops and ops[-1] == 0xB1 and image is not None, "XL: embedded data outside ReadImage")
            image["blocks"].append((pending_prev.get(0x6D), pending_prev.get(0x63), pending_prev.get(0x65), blk))
        elif t in (0x20, 0x0A, 0x0D, 0x09):
            continue  # whitespace is allowed between tags
        else:
            # an operator: it consumes the attributes before it
            ops.append(t)
            pending_prev = dict(pending)
            if t == 0xB0:
                image = {"blocks": [], "begin": dict(pending)}
            elif t == 0xB2:
                imgs.append(image)
                image = None
            pending = {}
            expect(not val_stack, "XL: values without an attribute before operator %#x" % t)
    expect(not val_stack and not pending, "XL: stray attributes at the end")
    # nesting: BeginSession OpenDataSource { BeginPage .. EndPage }* CloseDataSource EndSession
    expect(ops[0] == 0x41 and ops[1] == 0x48, "XL: starts with BeginSession, OpenDataSource")
    expect(ops[-2:] == [0x49, 0x42], "XL: ends with CloseDataSource, EndSession")
    expect(ops.count(0x43) == pages and ops.count(0x44) == pages, "XL: BeginPage/EndPage")
    depth = 0
    for o in ops:
        if o == 0x43:
            expect(depth == 0, "XL: nested pages")
            depth = 1
        if o == 0x44:
            expect(depth == 1, "XL: EndPage without BeginPage")
            depth = 0
    expect(len(imgs) == pages, "XL: one image per page")
    comps, bits = {"rgb": (3, 8), "gray": (1, 8), "mono": (1, 1)}[fmt]
    stride = (w * comps * bits + 7) // 8
    padded = (stride + 3) // 4 * 4
    for p, im in enumerate(imgs):
        def num(v):
            kind, b = v
            return int.from_bytes(b, "little")
        sw, sh = num(im["begin"][0x6C]), num(im["begin"][0x6B])
        expect((sw, sh) == (w, h), "XL: image size")
        buf = bytearray()
        line = 0
        for start, bh, cm, blk in im["blocks"]:
            expect(num(start) == line, "XL: StartLine")
            expect(num(cm) == 0, "XL: compression mode (none)")
            expect(len(blk) == padded * num(bh), "XL: block size")
            for r in range(num(bh)):
                row = blk[r * padded:r * padded + stride]
                if fmt == "mono":
                    row = bytes(255 - b for b in row)  # XL gray 1 bit: 0 is black
                buf += row
            line += num(bh)
        expect(line == h, "XL: all rows sent")
        expect(bytes(buf) == pix[p], "XL: pixels of page %d differ" % (p + 1))


def main():
    d = sys.argv[1]
    n = 0
    for line in open(d + "/manifest.txt"):
        kind, name, w, h, fmt, pages, extra = line.split()
        w, h, pages = int(w), int(h), int(pages)
        data = open("%s/%s" % (d, name), "rb").read()
        pix = [open("%s/%s.p%d.raw" % (d, name, p), "rb").read() for p in range(pages)]
        if kind == "ps":
            check_ps(data, w, h, fmt, pages, pix)
        elif kind == "pclm":
            comp, dpi, mw, mh = extra.split(",")
            check_pclm(data, w, h, fmt, pages, pix, comp, int(dpi), (int(mw), int(mh)))
        elif kind == "pcl5":
            dpi, copies = extra.split(",")
            check_pcl5(data, w, h, pages, pix, int(dpi), int(copies))
        elif kind == "pclxl":
            check_xl(data, w, h, fmt, pages, pix, int(extra))
        else:
            fail("unknown kind " + kind)
        n += 1
        print("ok", kind, name)
    print("XCHECK OK", n)


main()
