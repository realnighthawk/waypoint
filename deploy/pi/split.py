"""Compress a Raspberry Pi image so its personal files can be filled in without decompressing it (ADR 0002, decision 7).

Each personal file in the boot partition is a fixed-size placeholder. The image is written as a series of gzip members (RFC 1952: their
concatenation is one valid .gz, so the .img.gz flashes as it is) split at the placeholders, and a manifest lists the segments:
- `{"copy": [a, b]}`: bytes a..b of the .img.gz, sent as they are;
- `{"file": name, "size": n}`: the placeholder, sent as one gzip member of the filled-in file padded with newlines to n bytes. The
  placeholder's own member sits in the .img.gz between the two copy ranges and is skipped.

    split.py <image> <out.img.gz> <out.json> <name>=<placeholder file> ...
    split.py --test
"""
import json
import mmap
import sys
import zlib

CHUNK = 64 << 20


def member(out, data):
    """Writes `data` as one gzip member; returns its compressed length."""
    z, n = zlib.compressobj(6, zlib.DEFLATED, 31), 0
    for i in range(0, len(data), CHUNK):
        n += out.write(z.compress(data[i:i + CHUNK]))
    return n + out.write(z.flush())


def split(image, out_gz, out_json, placeholders):
    with open(image, "rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as img:
        found = []
        for name, content in placeholders.items():
            at = img.find(content)
            # Found whole, so the file lies in contiguous sectors; found once, so nothing else in the image is overwritten.
            if at < 0 or img.find(content, at + 1) >= 0:
                sys.exit(f"{name}: its placeholder must lie whole and once in the image")
            found.append((at, name, len(content)))
        view, segments, pos, written = memoryview(img), [], 0, 0
        with open(out_gz, "wb") as out:
            for at, name, size in sorted(found):
                n = member(out, view[pos:at])
                segments.append({"copy": [written, written + n]})
                written += n + member(out, view[at:at + size])
                segments.append({"file": name, "size": size})
                pos = at + size
            n = member(out, view[pos:])
            segments.append({"copy": [written, written + n]})
        view.release()
    with open(out_json, "w") as f:
        json.dump({"segments": segments}, f, indent=2)


def assemble(gz, manifest, files):
    """What the router does: the .img.gz with each named file filled in."""
    out = bytearray()
    for s in manifest["segments"]:
        if "copy" in s:
            out += gz[s["copy"][0]:s["copy"][1]]
        else:
            content = files[s["file"]]
            assert len(content) <= s["size"]
            z = zlib.compressobj(6, zlib.DEFLATED, 31)
            out += z.compress(content + b"\n" * (s["size"] - len(content))) + z.flush()
    return bytes(out)


def test():
    import gzip
    import os
    import tempfile

    d = tempfile.mkdtemp()
    a, b = b"#A" + os.urandom(510), b"#B" + os.urandom(1022)
    image = os.urandom(3000) + a + os.urandom(5000) + b + os.urandom(100)
    for name, data in (("img", image), ("a", a), ("b", b)):
        open(f"{d}/{name}", "wb").write(data)
    split(f"{d}/img", f"{d}/img.gz", f"{d}/m.json", {"a.txt": a, "b.txt": b})
    gz, manifest = open(f"{d}/img.gz", "rb").read(), json.load(open(f"{d}/m.json"))
    assert gzip.decompress(gz) == image, "flashed as it is, the .img.gz is the image"
    filled = gzip.decompress(assemble(gz, manifest, {"a.txt": b"KEY=1", "b.txt": b"SSID=home"}))
    want = bytearray(image)
    want[3000:3512] = b"KEY=1" + b"\n" * 507
    want[8512:9536] = b"SSID=home" + b"\n" * 1015
    assert filled == want, "filled in, only the placeholders change"
    print("split: ok")


if __name__ == "__main__":
    if sys.argv[1:] == ["--test"]:
        test()
    else:
        image, out_gz, out_json, *pairs = sys.argv[1:]
        split(image, out_gz, out_json, {n: open(p, "rb").read() for n, p in (pair.split("=", 1) for pair in pairs)})
