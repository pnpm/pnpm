"""Rebuild the synthetic inputs with GNU tar, npm, and Python's PAX writer."""
import gzip
import io
import json
from pathlib import Path
import shutil
import subprocess
import tarfile
import tempfile

FIXTURES = Path(__file__).resolve().parent
MANIFEST = json.dumps({"name": "archive-sample", "version": "1.0.0"}) + "\n"
FILES = {
    "package.json": MANIFEST.encode(),
    "data/message.txt": b"sample contents\n",
    "data/" + "long-name-" * 11 + "tail.txt": b"last entry\n",
}


def pack_pax(name, metadata):
    raw = io.BytesIO()
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.PAX_FORMAT) as tar:
        for path, contents in FILES.items():
            entry = tarfile.TarInfo("package/" + path)
            entry.size = len(contents)
            if path == "data/message.txt":
                entry.name = "package/placeholder"
                entry.pax_headers = {**metadata, "path": "package/" + path}
            tar.addfile(entry, io.BytesIO(contents))
    (FIXTURES / name).write_bytes(gzip.compress(raw.getvalue(), mtime=0))


with tempfile.TemporaryDirectory() as temp:
    root = Path(temp)
    package = root / "package"
    for path, contents in FILES.items():
        dest = package / path
        dest.parent.mkdir(parents=True, exist_ok=True)
        dest.write_bytes(contents)
        dest.chmod(0o644)
    packed = subprocess.check_output(
        ["npm", "pack", "--offline", "--ignore-scripts", "--json", "--pack-destination", temp],
        cwd=package,
    )
    shutil.copyfile(root / json.loads(packed)[0]["filename"], FIXTURES / "npm-pack.tgz")
    raw = subprocess.check_output(
        ["tar", "--format=gnu", "--sort=name", "--mtime=@0", "--owner=0", "--group=0",
         "--mode=u+rwX,go+rX,go-w", "-cf", "-", "package"], cwd=root,
    )
    (FIXTURES / "gnu-tar.tgz").write_bytes(gzip.compress(raw, mtime=0))

pack_pax("binary-xattr.tgz", {
    "LIBARCHIVE.xattr.user.sample": "/wCA",
    "SCHILY.xattr.user.sample": b"\xff\0\x80".decode("utf-8", "surrogateescape"),
})
pack_pax("legacy-description.tgz", {"NODETAR.package.description": "two\nlines"})
pack_pax("multiline-comment.tgz", {"comment": "two\nlines"})
