"""Normalize the timestamped Gitiles source wrappers after checking the official Git subtree ID."""
import hashlib
import io
import subprocess
import tarfile
from pathlib import PurePosixPath

MIB = 1 << 20


def require(test, message):
    if not test:
        raise ValueError(message)


def object_id(kind, data):
    return hashlib.sha1(kind + b" " + str(len(data)).encode() + b"\0" + data).digest()


def tree_id(tree):
    buf = bytearray()
    order = lambda n: n + ("/" if isinstance(tree[n], dict) else "")
    for name in sorted(tree, key=order):
        obj = tree[name]
        mode, oid = (b"40000", tree_id(obj)) if isinstance(obj, dict) else obj
        buf.extend(mode + b" " + name.encode() + b"\0" + oid)
    return object_id(b"tree", bytes(buf))


def gzip(data):
    # GNU gzip -n omits the local timestamp and input filename.
    return subprocess.run(["gzip", "-n", "-6"], input=data, stdout=subprocess.PIPE, check=True).stdout


def regular(name, length, mode=0o644):
    require(name == str(PurePosixPath(name)) and not name.startswith("/") and ".." not in name.split("/"), name)
    info = tarfile.TarInfo(name)
    info.size = length
    info.mode = mode
    return info


def compiler_rt(wrapped, expected_tree):
    tree, files, total = {}, {}, 0
    with tarfile.open(fileobj=io.BytesIO(wrapped), mode="r|gz") as archive:
        for member in archive:
            if member.isdir():
                continue
            name = member.name
            total += member.size
            require(member.isfile() and not member.issparse() and name not in files and len(files) < 5500
                    and member.size <= 16 * MIB and total <= 64 * MIB,
                    "Unexpected compiler-rt member")
            mode = 0o755 if member.mode & 0o111 else 0o644
            info = regular(name, member.size, mode)
            data = archive.extractfile(member).read()
            require(len(data) == member.size, "Incomplete compiler-rt member")
            files[name] = (info, data)
            branch = tree
            for directory in name.split("/")[:-1]:
                branch = branch.setdefault(directory, {})
            branch[name.split("/")[-1]] = (b"100755" if mode == 0o755 else b"100644", object_id(b"blob", data))
    require(tree_id(tree).hex() == expected_tree, "Wrong compiler-rt Git subtree")
    target = io.BytesIO()
    with tarfile.open(fileobj=target, mode="w", format=tarfile.USTAR_FORMAT) as tar:
        for name in sorted(files):
            info, data = files[name]
            tar.addfile(info, io.BytesIO(data))
    return gzip(target.getvalue())
