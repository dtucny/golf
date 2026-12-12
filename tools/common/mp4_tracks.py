"""The MP4 container: enough of it to find a track's samples.

Cameras keep their telemetry in extra tracks beside the video and sound.
Needs only the standard library.
"""

import mmap
import struct


def open_file(path):
    """A file's bytes without reading them all in: camera files run to gigabytes."""
    with open(path, "rb") as f:
        return mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ)



def boxes(data, start, end):
    """(type, start of contents, end) for each box between two offsets."""
    while start + 8 <= end:
        size, kind = struct.unpack(">I4s", data[start : start + 8])
        header = 8
        if size == 1:
            size = struct.unpack(">Q", data[start + 8 : start + 16])[0]
            header = 16
        elif size == 0:
            size = end - start
        if size < header:
            return
        yield kind, start + header, start + size
        start += size


def find(data, start, end, *path):
    for kind, s, e in boxes(data, start, end):
        if kind == path[0]:
            if len(path) == 1:
                yield s, e
            else:
                yield from find(data, s, e, *path[1:])


def tracks(data):
    """Each track's handler type, sample format, timescale and sample table."""
    for ms, me in find(data, 0, len(data), b"moov"):
        for ts, te in find(data, ms, me, b"trak"):
            (mdhd,) = find(data, ts, te, b"mdia", b"mdhd")
            wide = data[mdhd[0]]
            timescale = struct.unpack(">I", data[mdhd[0] + (20 if wide else 12) :][:4])[0]
            handler = next((data[s + 8 : s + 12] for s, _ in find(data, ts, te, b"mdia", b"hdlr")), b"")
            for ss, se in find(data, ts, te, b"mdia", b"minf", b"stbl"):
                table = {kind: s for kind, s, _ in boxes(data, ss, se)}
                yield handler, data[table[b"stsd"] + 12 : table[b"stsd"] + 16], timescale, table


def samples(data, timescale, table):
    """(time, length, bytes) for each sample of a track, times in seconds."""

    def entries(kind, fmt):
        s = table[kind]
        n = struct.unpack(">I", data[s + 4 : s + 8])[0]
        width = struct.calcsize(fmt)
        return [struct.unpack(fmt, data[s + 8 + width * i : s + 8 + width * (i + 1)]) for i in range(n)]

    s = table[b"stsz"]
    uniform, n = struct.unpack(">II", data[s + 4 : s + 12])
    sizes = [uniform] * n if uniform else list(struct.unpack(f">{n}I", data[s + 12 : s + 12 + 4 * n]))
    chunks = [c for (c,) in (entries(b"stco", ">I") if b"stco" in table else entries(b"co64", ">Q"))]
    per_chunk = entries(b"stsc", ">III")
    lengths = [length for n, length in entries(b"stts", ">II") for _ in range(n)]
    out, k, t = [], 0, 0
    for number, offset in enumerate(chunks, 1):
        held = [e for e in per_chunk if e[0] <= number][-1][1]
        for _ in range(held):
            if k >= len(sizes):
                break
            length = lengths[k] if k < len(lengths) else lengths[-1]
            out.append((t / timescale, length / timescale, data[offset : offset + sizes[k]]))
            offset += sizes[k]
            t += length
            k += 1
    return out
