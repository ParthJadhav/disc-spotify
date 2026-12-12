#!/usr/bin/env python3
# SPDX-License-Identifier: MIT
"""Copy pinned vendored notices and record report inputs, without parsing SPDX."""
from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil


def sha256(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def source_tree_sha256(root: Path) -> str:
    """Fingerprint all reviewed source files, including ones sharing a notice."""
    return hashlib.sha256("".join(
        f"{sha256(path)}  {path.relative_to(root)}\n"
        for path in sorted(root.rglob("*")) if path.is_file()
    ).encode()).hexdigest()


def copy_reviewed_notices(source, output, component, fallback, metadata, mapping):
    expected = {package for group in fallback for package in group["packages"]}
    entries = mapping["components"][component]
    if len({entry["package"] for entry in entries}) != len(entries):
        raise ValueError(f"{component}: duplicate reviewed package")
    if {entry["package"] for entry in entries} != expected:
        raise ValueError(f"{component}: fallback review mapping does not match report")
    packages = {
        f"{package['name']}@{package['version']}": package
        for package in metadata["packages"]
    }
    selected_licenses = {
        package: group["license"] for group in fallback for package in group["packages"]
    }
    files, coverage = [], []
    for entry in sorted(entries, key=lambda row: row["package"]):
        label = entry["package"]
        package_root = Path(packages[label]["manifest_path"]).parent
        if entry["license"] != selected_licenses[label] or not entry["evidence"]:
            raise ValueError(f"{label}: missing evidence or changed license selection")
        if "upstream_commit" in entry:
            vcs = json.loads((package_root / ".cargo_vcs_info.json").read_text())
            if vcs["git"]["sha1"] != entry["upstream_commit"]:
                raise ValueError(f"{label}: upstream commit changed")
        if "source_tree_sha256" in entry:
            if source_tree_sha256(package_root / "src") != entry["source_tree_sha256"]:
                raise ValueError(f"{label}: reviewed source tree changed")
        records = []
        for index, evidence in enumerate(entry["evidence"]):
            if evidence["origin"] not in ("source", "package"):
                raise ValueError(f"{label}: invalid evidence origin")
            root = source if evidence["origin"] == "source" else package_root
            original = root / evidence["path"]
            if sha256(original) != evidence["sha256"]:
                raise ValueError(f"{label}: notice source changed: {evidence['path']}")
            data = original.read_bytes()
            if "start_line" in evidence:
                lines = data.splitlines(keepends=True)
                start, end = evidence["start_line"], evidence["end_line"]
                if not 1 <= start <= end <= len(lines):
                    raise ValueError(f"{label}: invalid notice excerpt")
                data = b"".join(lines[start - 1:end])
            destination = (
                output / component / "supplemental/reviewed" / label
                / f"{index:02d}-{Path(evidence['path']).name}.txt"
            )
            destination.parent.mkdir(parents=True, exist_ok=True)
            destination.write_bytes(data)
            files.append(destination)
            records.append({
                **evidence, "output": str(destination.relative_to(output)),
                "output_sha256": sha256(destination),
            })
        coverage.append({**entry, "evidence": records, "status": "reviewed_notice_coverage"})
    return files, coverage


def package_notices(root: Path):
    for original in sorted(root.iterdir()):
        if original.is_file() and original.name.upper().startswith(
            ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE", "AUTHORS")
        ):
            yield original


def original_notice_sources(source: Path, component: str, report: dict) -> dict[str, Path]:
    """The exact original-notice inventory, shared by verification and copying."""
    packages = {
        (entry["crate"]["name"], entry["crate"]["version"])
        for license in report["licenses"] for entry in license["used_by"]
    }
    metadata = [entry["package"] for entry in report["crates"]]
    prefix = f"{component}/supplemental"
    notices = {}
    for package in metadata:
        if (package["name"], package["version"]) not in packages:
            continue
        root = Path(package["manifest_path"]).parent
        for original in package_notices(root):
            relative = f"{prefix}/{package['name']}-{package['version']}/{original.name}"
            notices[relative] = original
    notices[f"{prefix}/project-LICENSE"] = source / "LICENSE"
    if component == "native":
        notices[f"{prefix}/librespot-LICENSE"] = source / "native/third_party/librespot/LICENSE"
    required = {"openssl-src": ["openssl/LICENSE.txt"]}
    if component == "helper":
        required["libdbus-sys"] = ["vendor/dbus/COPYING", "vendor/dbus/AUTHORS"]
    by_name = {package["name"]: package for package in metadata}
    for name, paths in required.items():
        package = by_name[name]
        if (name, package["version"]) not in packages:
            raise ValueError(f"{component}: {name} missing from report")
        for relative in paths:
            destination = f"{prefix}/{name}-{package['version']}-{Path(relative).name}"
            notices[destination] = Path(package["manifest_path"]).parent / relative
    return notices


def verify_original_notice_sources(notices: dict[str, Path], expected: dict[str, str]) -> None:
    if set(notices) != set(expected):
        raise ValueError("original supplemental source inventory changed")
    for relative, original in notices.items():
        if sha256(original) != expected[relative]:
            raise ValueError(f"original supplemental source changed: {relative}")


def reuse_report_environment(source: Path, output: Path) -> dict[str, str]:
    """Verify a completed prior run before reassembling its unchanged reports."""
    manifest = (output / "SHA256SUMS").read_text()
    (output / "SHA256SUMS").unlink()
    verified = {}
    for line in manifest.splitlines():
        digest, relative = line.split("  ", 1)
        if sha256(output / relative) != digest:
            raise ValueError(f"previous output changed: {relative}")
        verified[relative] = digest
    required = {"provenance.json"} | {
        f"{component}/{name}" for component in ("native", "helper")
        for name in ("licenses.json", "THIRD_PARTY_NOTICES.txt", "generate-json.log", "generate-text.log")
    }
    if not required <= verified.keys():
        raise ValueError("previous completion manifest omits required report files")
    prior = json.loads((output / "provenance.json").read_text())
    # Only assembly inputs may change; generation inputs must still match.
    assembly_inputs = {
        "scripts/notices/finish.py", "scripts/notices/fallback-notices.json",
        "LICENSE", "native/third_party/librespot/LICENSE",
    }
    for relative, digest in prior["inputs"].items():
        if relative in assembly_inputs or relative.startswith("scripts/notices/upstream/"):
            continue
        if sha256(source / relative) != digest:
            raise ValueError(f"report generation input changed: {relative}")
    original_hashes = {
        relative: digest for relative, digest in verified.items()
        if "/supplemental/" in relative and "/supplemental/reviewed/" not in relative
    }
    current_sources = {}
    for component in ("native", "helper"):
        report = json.loads((output / component / "licenses.json").read_text())
        current_sources.update(original_notice_sources(source, component, report))
    verify_original_notice_sources(current_sources, original_hashes)
    for variable, key in (
        ("NOTICE_TOOL_ARCHIVE", "tool_archive"),
        ("NOTICE_TOOL_SHA256", "tool_archive_sha256"),
        ("NOTICE_BUILD_IMAGE", "builder_image"),
    ):
        os.environ[variable] = prior[key]
    return original_hashes


REPORT_FILES = ("licenses.json", "THIRD_PARTY_NOTICES.txt", "generate-json.log", "generate-text.log", "metadata.json")


def report_inputs(source: Path, mapping: dict) -> dict[str, str]:
    inputs = [
        source / "native/Cargo.lock", source / "helper/Cargo.lock",
        source / "scripts/generate-dependency-notices.sh",
        source / "scripts/notices/about.toml", source / "scripts/notices/notices.hbs",
        source / "scripts/notices/finish.py",
        *sorted((source / "native").rglob("Cargo.toml")), source / "helper/Cargo.toml",
        source / "scripts/notices/fallback-notices.json",
    ]
    # Local packages can change attribution without a lockfile change.
    # Record the whole inventory so a new notice also invalidates packaging.
    for manifest in tuple(inputs):
        if manifest.name == "Cargo.toml":
            inputs.extend(package_notices(manifest.parent))
    inputs.extend(source / path for path in sorted({
        evidence["path"]
        for entries in mapping["components"].values() for entry in entries
        for evidence in entry["evidence"] if evidence["origin"] == "source"
    }))
    return {str(path.relative_to(source)): sha256(path) for path in inputs}


def stage_notices(source: Path, output: Path, destination: Path) -> None:
    """Copy an already completed local generation, excluding tools and unrelated cache files."""
    output = output.resolve()

    def read_regular(name):
        path = output / name
        if (not path.is_relative_to(output) or path.resolve() != path
                or not path.is_file() or path.is_symlink() or "\\" in name or ":" in name):
            raise ValueError(f"expected a regular notice file: {name}")
        return path.read_bytes()

    marker = read_regular("SHA256SUMS")
    hashes = {}
    for line in marker.decode().splitlines():
        digest, name = line.split("  ", 1)
        if name in hashes:
            raise ValueError(f"duplicate notice file: {name}")
        hashes[name] = digest

    def verified(name):
        data = read_regular(name)
        if hashlib.sha256(data).hexdigest() != hashes.get(name):
            raise ValueError(f"notice file changed or missing from SHA256SUMS: {name}")
        return data

    provenance = json.loads(verified("provenance.json"))
    mapping = json.loads((source / "scripts/notices/fallback-notices.json").read_text())
    if provenance["inputs"] != report_inputs(source, mapping):
        raise ValueError("notice inputs changed; rerun scripts/generate-dependency-notices.sh")
    expected = {"provenance.json"}
    supplemental = {name: info["sha256"] for name, info in provenance["original_supplemental_sources"].items()}
    for component in ("native", "helper"):
        expected.update(f"{component}/{name}" for name in REPORT_FILES)
        if f"{component}/supplemental/project-LICENSE" not in supplemental:
            raise ValueError(f"missing {component} supplemental notices")
        reviewed = provenance["reviewed_fallback_notice_coverage"][component]
        if {row["package"] for row in reviewed} != {row["package"] for row in mapping["components"][component]}:
            raise ValueError(f"incomplete {component} fallback coverage")
        for row in reviewed:
            for evidence in row["evidence"]:
                supplemental[evidence["output"]] = evidence["output_sha256"]
    for name, digest in supplemental.items():
        if not name.startswith(("native/supplemental/", "helper/supplemental/")) or hashes.get(name) != digest:
            raise ValueError(f"incomplete supplemental notice: {name}")
    if hashes.keys() != expected | supplemental.keys():
        raise ValueError("notice manifest has missing or unexpected files")
    destination.mkdir()
    for name in hashes:
        data = verified(name)
        target = destination / name
        target.parent.mkdir(parents=True, exist_ok=True)
        with target.open("xb") as stream:
            stream.write(data)
    if read_regular("SHA256SUMS") != marker:
        raise ValueError("notice generation changed during packaging")
    (destination / "SHA256SUMS").write_bytes(marker)


def finish(source: Path, output: Path, reused_original_hashes: dict[str, str] | None = None) -> None:
    # Direct supplemental-only assembly has the same failure semantics as the wrapper.
    (output / "SHA256SUMS").unlink(missing_ok=True)
    mapping_path = source / "scripts/notices/fallback-notices.json"
    mapping = json.loads(mapping_path.read_text())
    if mapping["schema"] != 1:
        raise ValueError("unsupported fallback notice mapping")
    files = []
    counts = {}
    fallback = {}
    reviewed = {}
    original_sources = {}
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
        # Package locations come from the hashed cargo-about report, not the
        # untracked cargo-metadata diagnostic emitted by earlier generator versions.
        metadata = {"packages": [entry["package"] for entry in report["crates"]]}
        originals = original_notice_sources(source, component, report)
        if reused_original_hashes is not None:
            expected = {
                path: digest for path, digest in reused_original_hashes.items()
                if path.startswith(f"{component}/")
            }
            verify_original_notice_sources(originals, expected)
        supplemental = directory / "supplemental"
        if supplemental.exists():
            shutil.rmtree(supplemental)
        supplemental.mkdir()
        for relative, original in sorted(originals.items()):
            destination = output / relative
            destination.parent.mkdir(parents=True, exist_ok=True)
            data = original.read_bytes()
            digest = hashlib.sha256(data).hexdigest()
            if reused_original_hashes is not None and digest != reused_original_hashes[relative]:
                raise ValueError(f"original supplemental source changed while copying: {relative}")
            destination.write_bytes(data)
            files.append(destination)
            original_sources[relative] = {"source": str(original), "sha256": digest}
        additional, reviewed[component] = copy_reviewed_notices(
            source, output, component, fallback[component], metadata, mapping
        )
        files.extend(additional)
        files.extend(directory / name for name in REPORT_FILES)
    provenance = {
        "cargo_about": "0.9.2",
        "tool_archive": os.environ["NOTICE_TOOL_ARCHIVE"],
        "tool_archive_sha256": os.environ["NOTICE_TOOL_SHA256"],
        "builder_image": os.environ["NOTICE_BUILD_IMAGE"],
        "inputs": report_inputs(source, mapping),
        "reported_package_counts": counts,
        "generic_spdx_fallbacks_requiring_review": fallback,
        "reviewed_fallback_notice_coverage": reviewed,
        "original_supplemental_sources": original_sources,
        "scope": "mipsel-unknown-linux-musl default-feature Cargo normal/build graph; dev-only excluded.",
        "limitations": [
            "Not a corresponding-source bundle or a release compliance approval.",
            "Rust build-std, compiler runtimes, SDK, standalone C code, UI and installer are outside this report.",
            "Generic SPDX diagnostics are preserved; reviewed notice coverage is limited to the exact mapped sources and versions.",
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
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reuse-reports", action="store_true")
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    reused = reuse_report_environment(args.source, args.output) if args.reuse_reports else None
    finish(args.source, args.output, reused)
