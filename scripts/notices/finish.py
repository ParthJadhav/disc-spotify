#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Copy pinned vendored notices and record report inputs, without parsing SPDX."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import sys


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def finish(source: Path, output: Path) -> None:
    files = []
    counts = {}
    fallback = {}
    for component in ("native", "helper"):
        directory = output / component
        report = json.loads((directory / "licenses.json").read_text())
        packages = {
            (entry["crate"]["name"], entry["crate"]["version"])
            for license in report["licenses"]
            for entry in license["used_by"]
        }
        if not packages:
            raise ValueError(f"{component}: empty license report")
        counts[component] = len(packages)
        fallback[component] = [
            {"license": license["id"], "packages": [
                f"{entry['crate']['name']}@{entry['crate']['version']}"
                for entry in license["used_by"]
            ]}
            for license in report["licenses"] if not license["source_path"]
        ]
        if component == "native":
            elections = {
                license["id"]
                for license in report["licenses"]
                for entry in license["used_by"]
                if entry["crate"]["name"] == "priority-queue"
            }
            if elections != {"MPL-2.0"}:
                raise ValueError(f"priority-queue MPL election missing: {elections}")
        metadata = json.loads((directory / "metadata.json").read_text())
        by_name = {package["name"]: package for package in metadata["packages"]}
        required = {"openssl-src": ["openssl/LICENSE.txt"]}
        if component == "helper":
            required["libdbus-sys"] = ["vendor/dbus/COPYING", "vendor/dbus/AUTHORS"]
        supplemental = directory / "supplemental"
        if supplemental.exists():
            shutil.rmtree(supplemental)
        supplemental.mkdir()
        # Retain original top-level notices even when the classifier substitutes
        # generic SPDX text (for example, a combined MIT/Apache license file).
        for package in metadata["packages"]:
            if (package["name"], package["version"]) not in packages:
                continue
            root = Path(package["manifest_path"]).parent
            for original in sorted(root.iterdir()):
                if original.is_file() and original.name.upper().startswith(
                    ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "AUTHORS")
                ):
                    destination = supplemental / f"{package['name']}-{package['version']}" / original.name
                    destination.parent.mkdir(exist_ok=True)
                    shutil.copyfile(original, destination)
                    files.append(destination)
        local_notices = {"project-LICENSE": source / "LICENSE"}
        if component == "native":
            local_notices["librespot-LICENSE"] = source / "native/third_party/librespot/LICENSE"
        for name, original in local_notices.items():
            destination = supplemental / name
            shutil.copyfile(original, destination)
            files.append(destination)
        for name, paths in required.items():
            package = by_name[name]
            if (name, package["version"]) not in packages:
                raise ValueError(f"{component}: {name} missing from report")
            root = Path(package["manifest_path"]).parent
            for relative in paths:
                original = root / relative
                destination = supplemental / f"{name}-{package['version']}-{Path(relative).name}"
                shutil.copyfile(original, destination)
                files.append(destination)
        files.extend([
            directory / "licenses.json", directory / "THIRD_PARTY_NOTICES.txt",
            directory / "generate-json.log", directory / "generate-text.log",
        ])
    inputs = [
        source / "native/Cargo.lock", source / "helper/Cargo.lock",
        source / "scripts/generate-dependency-notices.sh",
        source / "scripts/notices/about.toml", source / "scripts/notices/notices.hbs",
        source / "scripts/notices/finish.py",
        *sorted((source / "native").rglob("Cargo.toml")), source / "helper/Cargo.toml",
    ]
    provenance = {
        "cargo_about": "0.9.2",
        "tool_archive": os.environ["NOTICE_TOOL_ARCHIVE"],
        "tool_archive_sha256": os.environ["NOTICE_TOOL_SHA256"],
        "builder_image": os.environ["NOTICE_BUILD_IMAGE"],
        "inputs": {str(path.relative_to(source)): sha256(path) for path in inputs},
        "reported_package_counts": counts,
        "generic_spdx_fallbacks_requiring_review": fallback,
        "scope": "mipsel-unknown-linux-musl default-feature Cargo normal/build graph; dev-only excluded.",
        "limitations": [
            "Not a corresponding-source bundle or a release compliance approval.",
            "Rust build-std, compiler runtimes, SDK, standalone C code, UI and installer are outside this report.",
            "Generic SPDX fallback cases need review even when generation succeeds; original top-level notices are retained separately.",
            "Supplemental dbus COPYING retains both upstream alternatives; no new license election is made.",
        ],
    }
    provenance_path = output / "provenance.json"
    provenance_path.write_text(json.dumps(provenance, indent=2, sort_keys=True) + "\n")
    files.append(provenance_path)
    temporary_manifest = output / "SHA256SUMS.tmp"
    temporary_manifest.write_text("".join(
        f"{sha256(path)}  {path.relative_to(output)}\n" for path in sorted(files)
    ))
    temporary_manifest.replace(output / "SHA256SUMS")


if __name__ == "__main__":
    finish(Path(sys.argv[1]), Path(sys.argv[2]))
