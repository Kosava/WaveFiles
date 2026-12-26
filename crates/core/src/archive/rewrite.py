"""Rewrite regular ZIP/TAR members into a private, uncommitted file."""
import copy
import os
import shutil
import stat
import sys
import tarfile
import zipfile
from pathlib import Path, PurePosixPath


def clean(name):
    path = PurePosixPath(name)
    if (path.is_absolute() or ".." in path.parts or "\\" in name
            or any(ord(c) < 32 for c in name)):
        raise ValueError(f"Unsafe archive path: {name!r}")
    return str(path)


def rewrite(source, output, folder, action, limit, *paths):
    limit = int(limit)
    folder = PurePosixPath(clean(folder))
    removing = action == "remove"
    selected = {clean(p) for p in paths} if removing else set()
    matched = set()
    occupied = set()
    total = 0
    is_zip = source.lower().endswith(".zip")

    def keep(name, size, directory):
        nonlocal total
        key = clean(name)
        if key == "." and not directory:
            raise ValueError("Invalid root entry")
        if key in occupied:
            raise ValueError(f"Duplicate entry: {key}")
        occupied.add(key)
        if removing:
            parts = PurePosixPath(key)
            hits = selected.intersection([key, *(str(p) for p in parts.parents)])
            if hits:
                matched.update(hits)
                return False
        total += size
        if total > limit:
            raise ValueError("Archive size limit exceeded")
        return True

    def append(path, name):
        st = path.lstat()
        directory = stat.S_ISDIR(st.st_mode)
        if not directory and not stat.S_ISREG(st.st_mode):
            raise ValueError(f"Unsupported file or link: {path}")
        if not keep(name, 0 if directory else st.st_size, directory):
            return
        if is_zip:
            dst.write(path, name, compress_type=zipfile.ZIP_DEFLATED)
        else:
            dst.add(path, arcname=name, recursive=False)
        if directory:
            for child in path.iterdir():
                append(child, f"{name}/{child.name}")

    def finish():
        if removing:
            if matched != selected or "." in selected:
                raise ValueError("Selection does not match archive")
            return
        for raw in paths:
            path = Path(raw)
            key = clean(str(folder / path.name))
            if (path.resolve() in Path(source).parents or path.resolve() == Path(source)
                    or any(old.startswith(key + "/") for old in occupied)):
                raise ValueError(f"Cannot add {path}")
            append(path, key)

    if is_zip:
        with zipfile.ZipFile(source) as src, zipfile.ZipFile(output, "x") as dst:
            dst.comment = src.comment
            for item in src.infolist():
                mode = item.external_attr >> 16
                if (item.flag_bits & 1 or item.orig_filename != item.filename
                        or stat.S_IFMT(mode) not in (0, stat.S_IFREG, stat.S_IFDIR)):
                    raise ValueError("Encrypted or special ZIP entry")
                if keep(item.filename, item.file_size, item.is_dir()):
                    with src.open(item) as reader, dst.open(copy.copy(item), "w") as writer:
                        shutil.copyfileobj(reader, writer, 256 * 1024)
            finish()
        with zipfile.ZipFile(output) as check:
            if check.testzip() is not None:
                raise ValueError("ZIP verification failed")
    else:
        ext = source.lower().rsplit(".", 1)[-1]
        codec = {"tar": "", "tgz": "gz", "tbz": "bz2", "tbz2": "bz2", "txz": "xz"}.get(ext, ext)
        with tarfile.open(source, "r:" + codec) as src, tarfile.open(output, "x:" + codec, dereference=True) as dst:
            for item in src:
                if not (item.isfile() or item.isdir()) or item.issparse():
                    raise ValueError("Unsupported TAR entry or link")
                if keep(item.name, item.size, item.isdir()):
                    if item.isdir():
                        dst.addfile(item)
                    else:
                        with src.extractfile(item) as data:
                            dst.addfile(item, data)
            finish()


if __name__ == "__main__":
    rewrite(*sys.argv[1:])
