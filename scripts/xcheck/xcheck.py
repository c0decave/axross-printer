#!/usr/bin/env python3
"""Independent cross-check of the page encoders of axross-printer.

A test tool, not shipped: it reads the files written by
crates/axross-printer-raster/tests/xcheck.rs and decodes them again with code
that shares nothing with the encoders (Python standard library only):

* PostScript: the file is RUN by a small interpreter (Level 2 vocabulary of the
  encoder, filter semantics of the PLRM 3rd ed. 3.13): page device, scale, image
  matrix, Decode, the pixels, and that the stream continues as program text
  right behind the image data (a missing flush of the ASCII85 filter is a
  syntax error there, not a string that is looked for).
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
#
# The PostScript file is not compared with a template: it is RUN by a tiny
# interpreter that knows only the vocabulary of Level 2 that the encoder uses
# (and the filter semantics of the PLRM, 3rd ed., 3.13). The job stream is read
# by the interpreter and by the filters from ONE position, as on a printer, so
# bytes that are left behind an image (the pad of the last ASCII85 group, the
# `~>`, the RunLength EOD) are read as program text and fail with an error,
# unless the program flushes the filter as it should. What comes out are the
# pages: the setpagedevice dictionary, the scale, the image matrix, the
# colour mapping of the samples and the samples themselves.

class PSError(Exception):
    pass


class Stream:
    def __init__(self, data):
        self.d = data
        self.i = 0

    def getbyte(self):
        if self.i >= len(self.d):
            return None
        c = self.d[self.i]
        self.i += 1
        return c

    def peek(self):
        return self.d[self.i] if self.i < len(self.d) else None


class A85Filter:
    """ASCII85Decode (PLRM 3.13.3): reads the source up to `~>` and not further."""

    def __init__(self, src):
        self.src, self.out, self.group, self.eod, self.closed = src, bytearray(), [], False, False

    def _fill(self):
        while not self.out and not self.eod:
            c = self.src.getbyte()
            if c is None:
                raise PSError("ASCII85 data ends without ~>")
            ch = chr(c)
            if ch in " \t\r\n\f\0":
                continue
            if ch == "~":
                if self.src.getbyte() != ord(">"):
                    raise PSError("~ without >")
                self.eod = True
                if self.group:
                    if len(self.group) == 1:
                        raise PSError("ASCII85 ends with a single digit")
                    n = len(self.group)
                    v = 0
                    for g in self.group + [84] * (5 - n):
                        v = v * 85 + g
                    self.out += struct.pack(">I", v)[: n - 1]
                    self.group = []
            elif ch == "z" and not self.group:
                self.out += bytes(4)
            elif "!" <= ch <= "u":
                self.group.append(c - 33)
                if len(self.group) == 5:
                    v = 0
                    for g in self.group:
                        v = v * 85 + g
                    expect(v < 2 ** 32, "PS: ASCII85 group overflows")
                    self.out += struct.pack(">I", v)
                    self.group = []
            else:
                raise PSError("byte %r inside ASCII85 data" % ch)

    def getbyte(self):
        if self.closed:
            raise PSError("read from a closed file")
        self._fill()
        if self.out:
            return self.out.pop(0)
        self.closed = True  # a filter that delivered its EOD is closed
        return None

    def status(self):
        return not self.closed

    def flush(self):
        """flushfile on an input file: read and discard up to the end of data."""
        while not self.eod:
            self.out.clear()
            self._fill()
        self.out.clear()
        self.closed = True


class RLEFilter:
    def __init__(self, src):
        self.src, self.buf, self.eod, self.closed = src, bytearray(), False, False

    def getbyte(self):
        while not self.buf and not self.eod:
            n = self.src.getbyte()
            if n is None or n == 128:
                self.eod = True
                break
            if n < 128:
                for _ in range(n + 1):
                    b = self.src.getbyte()
                    if b is None:
                        raise PSError("RunLength data ends inside a literal run")
                    self.buf.append(b)
            else:
                b = self.src.getbyte()
                if b is None:
                    raise PSError("RunLength data ends inside a repeat run")
                self.buf += bytes([b]) * (257 - n)
        return self.buf.pop(0) if self.buf else None


class Mark:
    pass


PS_DELIM = b"()<>[]{}/%"
PS_WS = b" \t\r\n\f\0"


def ps_token(st):
    """The next token of the job stream: (kind, value), or None at the end."""
    while True:
        c = st.peek()
        if c is None:
            return None
        if c in PS_WS:
            st.i += 1
        elif c == 0x25:  # % comment
            while st.peek() is not None and st.peek() not in b"\r\n":
                st.i += 1
        else:
            break
    c = st.getbyte()
    ch = chr(c)
    if ch == "(":
        depth, out = 1, bytearray()
        while depth:
            b = st.getbyte()
            if b is None:
                raise PSError("unterminated string")
            if b == 0x5C:
                out.append(st.getbyte())
            else:
                depth += (b == 0x28) - (b == 0x29)
                if depth:
                    out.append(b)
        return ("str", bytes(out))
    if ch == "<":
        if st.peek() == 0x3C:
            st.i += 1
            return ("name", "<<")
        j = st.d.index(b">", st.i)
        digits = b"".join(st.d[st.i:j].split())
        st.i = j + 1
        return ("str", bytes.fromhex(digits.decode()))
    if ch == ">":
        if st.getbyte() != 0x3E:
            raise PSError("a lone >")
        return ("name", ">>")
    if ch in "[]{}":
        return ("name", ch)
    if ch == ")":
        raise PSError("unbalanced )")
    lit = ch == "/"
    word = bytearray() if lit else bytearray([c])
    while st.peek() is not None and st.peek() not in PS_WS and st.peek() not in PS_DELIM:
        word.append(st.getbyte())
    w = word.decode("latin-1")
    if lit:
        return ("lit", w)
    try:
        return ("num", int(w))
    except ValueError:
        pass
    try:
        return ("num", float(w))
    except ValueError:
        return ("name", w)


class Interp:
    def __init__(self, data):
        self.st = Stream(data)
        self.stack = []
        self.defs = {}
        self.pages = []
        self.pending = []  # images and the page device of the page being built
        self.device = None
        self.scale = [1.0, 1.0]
        self.gstack = []
        self.cspace = None

    def pop(self, what="operand"):
        if not self.stack:
            raise PSError("stack underflow (%s)" % what)
        return self.stack.pop()

    def proc(self, st):
        """Read a procedure body: the tokens up to the matching }."""
        body, depth = [], 1
        while depth:
            t = ps_token(st)
            if t is None:
                raise PSError("procedure not closed")
            if t == ("name", "{"):
                depth += 1
            elif t == ("name", "}"):
                depth -= 1
                if not depth:
                    break
            body.append(t)
        return ("proc", body)

    def run(self):
        while True:
            t = ps_token(self.st)
            if t is None:
                return
            self.step(t)

    def run_body(self, body):
        # a stored procedure is replayed token by token; nested procs are rebuilt
        i = 0
        while i < len(body):
            t = body[i]
            i += 1
            if t == ("name", "{"):
                depth, sub = 1, []
                while depth:
                    u = body[i]
                    i += 1
                    depth += (u == ("name", "{")) - (u == ("name", "}"))
                    if depth:
                        sub.append(u)
                self.stack.append(("proc", sub))
            else:
                self.step(t)

    def step(self, t):
        kind, v = t
        if kind in ("num", "str"):
            self.stack.append(t)
        elif kind == "lit":
            self.stack.append(t)
        elif v == "{":
            self.stack.append(self.proc(self.st))
        elif v in ("[", "<<"):
            self.stack.append(("mark", v))
        elif v in ("]", ">>"):
            items = []
            while True:
                x = self.pop("closing " + v)
                if x[0] == "mark":
                    break
                items.append(x)
            items.reverse()
            if v == "]":
                self.stack.append(("arr", [x[1] for x in items]))
            else:
                expect(len(items) % 2 == 0, "PS: odd number of items in a dictionary")
                self.stack.append(("dict", {items[k][1]: items[k + 1] for k in range(0, len(items), 2)}))
        else:
            self.operator(v)

    def operator(self, name):
        s = self.stack
        if name in self.defs:
            self.stack.append(self.defs[name])
        elif name == "def":
            val = self.pop()
            key = self.pop()
            expect(key[0] == "lit", "PS: def needs a /name")
            self.defs[key[1]] = val
        elif name in ("true", "false"):
            s.append(("bool", name == "true"))
        elif name == "currentfile":
            s.append(("file", self.st))
        elif name == "filter":
            nm = self.pop()
            src = self.pop()
            expect(nm[0] == "lit" and src[0] == "file", "PS: filter operands")
            if nm[1] == "ASCII85Decode":
                s.append(("file", A85Filter(src[1])))
            elif nm[1] == "RunLengthDecode":
                s.append(("file", RLEFilter(src[1])))
            else:
                raise PSError("filter " + nm[1] + " is not in this checker")
        elif name == "status":
            f = self.pop()
            expect(f[0] == "file", "PS: status of a non-file")
            s.append(("bool", True if f[1] is self.st else f[1].status()))
        elif name == "flushfile":
            f = self.pop()
            expect(f[0] == "file", "PS: flushfile of a non-file")
            if f[1] is self.st:
                raise PSError("flushfile on the job stream itself")
            if f[1].closed:
                raise PSError("flushfile of a closed file (invalidaccess): status must guard it")
            f[1].flush()
        elif name == "exec":
            body = self.pop()
            expect(body[0] == "proc", "PS: exec of a non-procedure")
            self.run_body(body[1])
        elif name == "if":
            body = self.pop()
            cond = self.pop()
            expect(body[0] == "proc" and cond[0] == "bool", "PS: if operands")
            if cond[1]:
                self.run_body(body[1])
        elif name == "gsave":
            self.gstack.append((list(self.scale), self.cspace))
        elif name == "grestore":
            self.scale, self.cspace = self.gstack.pop()
        elif name == "scale":
            y, x = self.pop(), self.pop()
            self.scale = [self.scale[0] * x[1], self.scale[1] * y[1]]
        elif name == "setcolorspace":
            c = self.pop()
            expect(c[0] == "lit", "PS: setcolorspace operand")
            self.cspace = c[1]
        elif name == "setpagedevice":
            d = self.pop()
            expect(d[0] == "dict", "PS: setpagedevice operand")
            self.device = d[1]
        elif name == "image":
            d = self.pop()
            expect(d[0] == "dict", "PS: only the dictionary form of image is in this checker")
            self.image(d[1])
        elif name == "showpage":
            expect(self.pending, "PS: showpage of an empty page")
            self.pages.append((self.device, self.pending))
            self.pending = []
        else:
            raise PSError("undefined: %s (what follows an image must be program text)" % name)

    def image(self, d):
        for key in ("ImageType", "Width", "Height", "BitsPerComponent", "Decode", "ImageMatrix", "DataSource"):
            if key not in d:
                raise PSError("image dictionary without /" + key)
        expect(d["ImageType"][1] == 1, "PS: ImageType 1")
        w, h, bpc = d["Width"][1], d["Height"][1], d["BitsPerComponent"][1]
        dec = d["Decode"][1]
        comps = len(dec) // 2
        src = d["DataSource"]
        expect(src[0] == "file", "PS: DataSource is a file")
        stride = (w * comps * bpc + 7) // 8
        data = bytearray()
        for _ in range(stride * h):
            b = src[1].getbyte()
            if b is None:
                raise PSError("image data ended early")
            data.append(b)
        self.pending.append({
            "w": w, "h": h, "bpc": bpc, "comps": comps, "decode": dec, "matrix": d["ImageMatrix"][1],
            "cs": self.cspace, "scale": list(self.scale), "data": bytes(data),
        })


def check_ps(data, w, h, fmt, pages, pix, media, copies):
    txt = data.decode("latin-1")
    expect(txt.startswith("%!PS-Adobe-3.0\n") and txt.rstrip().endswith("%%EOF"), "PS: DSC header and trailer")
    m = re.search(r"^%%Pages: (\d+)$", txt, re.M)
    expect(m and int(m.group(1)) == pages, "PS: %%Pages")
    expect(len(re.findall(r"^%%Page: (\d+) \1$", txt, re.M)) == pages, "PS: %%Page comments, numbered")
    it = Interp(data)
    try:
        it.run()
    except PSError as e:
        fail("PS: the interpreter stopped: %s" % e)
    expect(not it.stack and not it.gstack, "PS: stack not empty at the end: %r" % (it.stack[:3],))
    expect(len(it.pages) == pages, "PS: %d pages shown, wanted %d" % (len(it.pages), pages))
    comps, bits = {"rgb": (3, 8), "gray": (1, 8), "mono": (1, 1)}[fmt]
    cspace = "DeviceRGB" if fmt == "rgb" else "DeviceGray"
    for p, (dev, imgs) in enumerate(it.pages):
        expect(dev is not None, "PS: no setpagedevice before page %d" % (p + 1))
        size = [x for x in dev["PageSize"][1]]
        expect(tuple(size) == media, "PS: PageSize %r != media %r" % (size, media))
        expect(dev.get("NumCopies", (0, 0))[1] == copies, "PS: NumCopies")
        expect(len(imgs) == 1, "PS: one image per page")
        im = imgs[0]
        expect((im["w"], im["h"], im["bpc"], im["comps"]) == (w, h, bits, comps), "PS: image geometry/depth")
        expect(im["cs"] == cspace, "PS: colour space %r" % im["cs"])
        # the unit square is scaled to the media; the image matrix maps it top-down
        expect(tuple(im["scale"]) == tuple(float(x) for x in media), "PS: CTM scale %r" % (im["scale"],))
        expect(list(im["matrix"]) == [w, 0, 0, -h, 0, h], "PS: ImageMatrix %r is not top-down" % (im["matrix"],))
        # Decode: what the sample values mean. Our pixel convention: gray and
        # rgb samples are the intensity itself, a 1 bit sample 1 is ink (black).
        dec = im["decode"]
        top = 2 ** bits - 1
        for c in range(comps):
            lo, hi = dec[2 * c], dec[2 * c + 1]
            lum = lambda v: lo + (hi - lo) * v / top
            if fmt == "mono":
                expect(lum(1) == 0 and lum(0) == 1, "PS: Decode %r: a set bit must be black" % (dec,))
            else:
                expect(lum(0) == 0 and lum(top) == 1, "PS: Decode %r is not the identity" % (dec,))
        expect(im["data"] == pix[p], "PS: pixels of page %d differ" % (p + 1))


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
            mw, mh, copies = extra.split(",")
            check_ps(data, w, h, fmt, pages, pix, (int(mw), int(mh)), int(copies))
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
