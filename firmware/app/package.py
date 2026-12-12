#!/usr/bin/env python3
"""Assemble a firmware-build input, never install or flash a connected device."""
import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import re
import stat
import subprocess
import sys
import tarfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "firmware/image"))
from mips_elf import check as check_mips


def absolute_path(value):
    """Only literal, normalized paths may become shell assignments."""
    if (not isinstance(value, str) or len(value) > 200
            or not re.fullmatch(r"/[A-Za-z0-9._/-]+", value)
            or str(PurePosixPath(value)) != value
            or ".." in PurePosixPath(value).parts or value == "/"):
        raise ValueError("expected a normalized absolute path without shell syntax")
    return value


def contract(path):
    data = json.loads(path.read_text())
    required = {"id", "base", "bin_dir", "selected", "ready"}
    if set(data) != required:
        raise ValueError("host contract fields must be: " + ", ".join(sorted(required)))
    if not re.fullmatch(r"[a-z0-9][a-z0-9-]{0,47}", data["id"]):
        raise ValueError("invalid host contract id")
    if data["base"] != "fiio-disc-v2.57":
        raise ValueError("only the FiiO DISC V2.57 audio platform is supported")
    for key in ("bin_dir", "selected", "ready"):
        absolute_path(data[key])
    if not data["bin_dir"].startswith("/opt/"):
        raise ValueError("bin_dir must be in the firmware's /opt tree")
    if not data["ready"].startswith(("/tmp/", "/run/")):
        raise ValueError("ready must be a boot-local marker in /tmp or /run")
    return data


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError("init template changed; review the integration: " + old)
    return text.replace(old, new, 1)


def startup(source, host):
    """Retain the shipping supervisor, queue, ownership and scratch checks."""
    result = source
    for old, new in (
        ("DAEMON=/opt/diskos/bin/disc-resident-service",
         f"DAEMON={host['bin_dir']}/disc-resident-service"),
        ("HELPER=/opt/diskos/bin/disc-audio", f"HELPER={host['bin_dir']}/disc-audio"),
        ("SELECTED=/opt/diskos/bin/diskos-selected", f"SELECTED={host['selected']}"),
        ("READY=/tmp/.diskos_ready", f"READY={host['ready']}"),
    ):
        result = replace_once(result, old, new)
    # This package is a rootfs build input, not a signed combined UI update.
    # Do not consume a selection left by a different firmware's update chain.
    begin = result.index("# S97 publishes")
    end = result.index("\nsay() {", begin)
    result = result[:begin] + (
        "# Firmware-integrated runtime: host firmware owns component updates.\n"
        "# Never consume another flavor's combined UI selection.\nAPP_DIR=\n"
    ) + result[end:]
    old = 'trial_healthy "$first_owner" && /opt/diskos/bin/disc-update confirm-trial "$first_owner"'
    result = replace_once(result, old, 'trial_healthy "$first_owner"')
    return result


def regular_bytes(path):
    if not stat.S_ISREG(path.lstat().st_mode):
        raise ValueError(f"expected a regular file: {path}")
    return path.read_bytes()


def source_archive(root, extra_inputs=()):
    # A source archive must actually describe the packaging scripts being used.
    if subprocess.check_output(["git", "-C", str(root), "status", "--porcelain",
                                "--untracked-files=all"]):
        raise ValueError("commit source changes before packaging")
    commit = subprocess.check_output(["git", "-C", str(root), "rev-parse", "HEAD"]).decode().strip()
    required = ("firmware/app/package.py", "firmware/image/mips_elf.py",
                "firmware/init/S99disc_spotify", "LICENSE", "THIRD_PARTY.md")
    pinned_inputs = {}
    for path in [*(root / name for name in required), *extra_inputs]:
        try:
            name = path.resolve().relative_to(root.resolve()).as_posix()
            committed = subprocess.check_output(
                ["git", "-C", str(root), "show", f"{commit}:{name}"],
                stderr=subprocess.DEVNULL)
        except (ValueError, subprocess.CalledProcessError) as error:
            raise ValueError("packaging inputs must be committed within the source tree") from error
        if regular_bytes(path) != committed:
            raise ValueError(f"packaging input differs from source commit: {name}")
        pinned_inputs[name] = committed
    raw = subprocess.check_output(["git", "-C", str(root), "archive", commit])
    output = io.BytesIO()
    with tarfile.open(fileobj=io.BytesIO(raw)) as src, tarfile.open(fileobj=output, mode="w") as dst:
        for member in src:
            if member.name in {"docs/DEVICE-LOG.md", "firmware/init/S98disc_dev_ssh"}:
                continue
            dst.addfile(member, src.extractfile(member) if member.isfile() else None)
    final = output.getvalue()
    # Git attributes can omit or transform committed files during export.
    with tarfile.open(fileobj=io.BytesIO(final)) as archive:
        for name, expected in pinned_inputs.items():
            try:
                member = archive.getmember(name)
            except KeyError as error:
                raise ValueError(f"source archive omits packaging input: {name}") from error
            if not member.isfile() or archive.extractfile(member).read() != expected:
                raise ValueError(f"source archive changes packaging input: {name}")
    return commit, final


def assemble(root, host, binaries, source_commit, source):
    if set(binaries) != {"disc-resident-service", "disc-audio", "disc-spotify-artdec"}:
        raise ValueError("expected native, helper and dedicated artwork decoder")
    files = {}
    for name, path in binaries.items():
        data = regular_bytes(path)
        # The native and helper are hard-float; the C artwork decoder uses soft-float.
        check_mips(path, "soft" if name == "disc-spotify-artdec" else "hard")
        files[f"rootfs{host['bin_dir']}/{name}"] = (data, 0o755)
    init = startup((root / "firmware/init/S99disc_spotify").read_text(), host)
    files["rootfs/etc/init.d/S99disc_spotify"] = (init.encode(), 0o755)
    # The host UI includes this environment at startup; no change to its launcher.
    environment = (f"export DISC_AUDIO_HELPER_PATH={host['bin_dir']}/disc-audio\n"
                   f"export DISC_SPOTIFY_ARTDEC_PATH={host['bin_dir']}/disc-spotify-artdec\n")
    files["rootfs/etc/profile.d/disc-spotify-app.sh"] = (environment.encode(), 0o644)
    files["corresponding-source.tar"] = (source, 0o644)
    for name in ("LICENSE", "THIRD_PARTY.md"):
        files[name] = (regular_bytes(root / name), 0o644)
    manifest = {
        "schema": 1, "kind": "unsigned-firmware-build-input",
        "host": host, "packaging_source_commit": source_commit,
        "binary_source_provenance": "must be verified by the firmware release builder",
        "includes_ui": False, "includes_updater": False, "includes_fiio_firmware": False,
        "requirements": ["Linux MIPS32r2 O32 FP64 NaN2008", "FiiO V2.57 stock mq_player",
                         "root service user", "/run tmpfs", "stock /player and /ui message queues",
                         "host audio ownership adapter", "LVGL 9.2 UI integration built separately"],
        "files": {name: {"sha256": hashlib.sha256(data).hexdigest(), "bytes": len(data),
                         "mode": f"{mode:04o}"} for name, (data, mode) in sorted(files.items())},
    }
    files["manifest.json"] = ((json.dumps(manifest, sort_keys=True, indent=2) + "\n").encode(), 0o644)
    return files


def write_bundle(path, files):
    # Exclusive creation protects any previously built artifact.
    with path.open("xb") as output, tarfile.open(fileobj=output, mode="w") as archive:
        for name, (data, mode) in sorted(files.items()):
            member = tarfile.TarInfo("spotidisc-app/" + name)
            member.size, member.mode = len(data), mode
            member.uid = member.gid = member.mtime = 0
            archive.addfile(member, io.BytesIO(data))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--contract", type=Path, required=True)
    parser.add_argument("--native", type=Path, default=ROOT / "build/native/disc-resident-service")
    parser.add_argument("--helper", type=Path, default=ROOT / "build/helper/disc-audio")
    parser.add_argument("--artdec", type=Path, default=ROOT / "build/ui/diskos-artdec")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    host = contract(args.contract)
    commit, source = source_archive(ROOT, (args.contract,))
    files = assemble(ROOT, host, {"disc-resident-service": args.native, "disc-audio": args.helper,
                                  "disc-spotify-artdec": args.artdec}, commit, source)
    write_bundle(args.output, files)
    print(json.dumps({"output": str(args.output), "host": host["id"], "includes_ui": False,
                      "sha256": hashlib.sha256(args.output.read_bytes()).hexdigest()}))


if __name__ == "__main__":
    main()
