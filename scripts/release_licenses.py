#!/usr/bin/env python3
"""Build a provenance-checked, target-specific release notice directory."""

from __future__ import annotations

import argparse
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import tomllib
from typing import Any


PROJECT_ROOT = Path(__file__).resolve().parent.parent
MAX_NOTICE_BYTES = 8 * 1024 * 1024
SAFE_NAME = re.compile(r"^[A-Za-z0-9._+-]+$")
TREE_LINE = re.compile(r"^([A-Za-z0-9_-]+) v([A-Za-z0-9.+_-]+)(?: \(.*\))?$")
NOTICE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT", "NOTICE")
LICENSE_PREFIXES = ("LICENSE", "LICENCE", "COPYING", "COPYRIGHT")

# The registry packages omit their repository's license. The references and
# digests below identify the separately retained, whitespace-normalized texts.
RATATUI_COMMIT = "0a2a7c0363a4806b0cf05c1915bf7cdd438f756c"
OBJC_COMMITS = {
    ("block2", "0.6.2"): "b4167b582b2f75f9a1be75495c41b765344fd03c",
    ("dispatch2", "0.3.1"): "8852b424193ca41602281b3d7540d7c8ed51e49a",
    ("objc2", "0.6.4"): "8852b424193ca41602281b3d7540d7c8ed51e49a",
    ("objc2-encode", "4.1.0"): "8d214f5477365ffcbcbb7de058c86ed9a518efb7",
}
RATATUI_PACKAGES = {
    ("ratatui", "0.30.0"),
    ("ratatui-core", "0.1.0"),
    ("ratatui-crossterm", "0.1.0"),
    ("ratatui-widgets", "0.3.0"),
}
PINNED_MATERIALS = {
    "ratatui-0a2a7c0-LICENSE.txt": "fdd61c9d7b7f416292ec834cb013d7227246557e443da4589ee8e6925a2c4132",
    "objc2-LICENSE.md": "5a912781fb797693eb97b3f108feec19ae5622a5b7b3de19fe79999722d0a9a4",
    "uucode-2826a37-LICENSE_Bjoern_Hoehrmann.txt": "6e15e2fded266a51e5acf112e4b40d1a2c020525edb296146ab03db1aac70179",
    "uucode-2826a37-LICENSE_unicode.txt": "0321286eeea9643f49353c05d8dbe8eaa172ceaab7eb1e32e0b7ab6c0151ee16",
}
UUCODE_HASH = "uucode-0.2.0-ZZjBPlK5VADj7fdoq7G8LIHzD5o6FSkcBXXrRWr4jnrA"
UUCODE_COMMIT = "2826a37a4562284fdacd8fa029d49509cc9bffcd"


class InventoryError(Exception):
    """A release dependency or its notice could not be verified."""


def sha256(data: bytes) -> str:
    """Return the SHA-256 digest of a byte string."""
    return hashlib.sha256(data).hexdigest()


def safe_relative(value: str) -> PurePosixPath:
    """Reject absolute paths, traversal, backslashes, and unsafe path parts."""
    path = PurePosixPath(value)
    if (
        not value
        or "\\" in value
        or path.is_absolute()
        or any(
            part in ("", ".", "..") or not SAFE_NAME.fullmatch(part)
            for part in path.parts
        )
    ):
        raise InventoryError(f"unsafe notice path: {value!r}")
    return path


def read_beneath(root: Path, relative: str) -> bytes:
    """Read a nonempty regular notice without permitting symlink escapes."""
    relative_path = safe_relative(relative)
    resolved_root = root.resolve(strict=True)
    candidate = resolved_root.joinpath(*relative_path.parts)
    try:
        resolved = candidate.resolve(strict=True)
        resolved.relative_to(resolved_root)
        if not resolved.is_file():
            raise InventoryError(f"notice is not a regular file: {candidate}")
        if resolved.stat().st_size > MAX_NOTICE_BYTES:
            raise InventoryError(f"notice is unexpectedly large: {candidate}")
        data = resolved.read_bytes()
    except (OSError, ValueError) as error:
        raise InventoryError(
            f"cannot safely read notice {candidate}: {error}"
        ) from error
    if not data:
        raise InventoryError(f"empty notice: {candidate}")
    return data


def pinned_material(root: Path, filename: str) -> bytes:
    """Read and verify an individually pinned fork-maintained notice."""
    data = read_beneath(root / "third_party" / "fork-release", filename)
    if sha256(data) != PINNED_MATERIALS[filename]:
        raise InventoryError(f"pinned notice digest mismatch: {filename}")
    return data


def run_command(args: list[str], cwd: Path, env: dict[str, str] | None = None) -> str:
    """Run a local tool and surface useful errors without hiding its output."""
    try:
        result = subprocess.run(
            args, cwd=cwd, env=env, text=True, capture_output=True, check=False
        )
    except OSError as error:
        raise InventoryError(f"cannot run {args[0]}: {error}") from error
    if result.returncode:
        detail = result.stderr.strip() or result.stdout.strip()
        raise InventoryError(f"{' '.join(args)} failed: {detail}")
    return result.stdout


def read_lock(
    root: Path,
) -> tuple[bytes, dict[tuple[str, str, str | None], dict[str, Any]]]:
    """Parse Cargo.lock and require a unique name, version, and source tuple."""
    try:
        content = (root / "Cargo.lock").read_bytes()
        parsed = tomllib.loads(content.decode("utf-8"))
        packages = parsed["package"]
    except (OSError, UnicodeError, tomllib.TOMLDecodeError, KeyError) as error:
        raise InventoryError(f"cannot parse Cargo.lock: {error}") from error
    result = {}
    for package in packages:
        key = (package["name"], package["version"], package.get("source"))
        if key in result:
            raise InventoryError(f"duplicate package in Cargo.lock: {key}")
        result[key] = package
    return content, result


def tree_packages(tree: str) -> set[tuple[str, str]]:
    """Parse Cargo's package display, ignoring extra source disambiguation."""
    packages = set()
    for line in tree.splitlines():
        if not line.strip():
            continue
        match = TREE_LINE.fullmatch(line)
        if not match:
            raise InventoryError(f"unrecognized cargo tree output: {line!r}")
        packages.add((match.group(1), match.group(2)))
    if not packages:
        raise InventoryError("cargo tree returned no packages")
    return packages


def selected_packages(
    metadata: dict[str, Any], tree: str, root: Path
) -> list[dict[str, Any]]:
    """Choose every metadata package matching a target tree name and version."""
    if Path(metadata["workspace_root"]).resolve() != root.resolve():
        raise InventoryError("Cargo metadata belongs to a different workspace")
    packages = metadata["packages"]
    root_id = metadata.get("resolve", {}).get("root")
    if not any(p["id"] == root_id and p["name"] == "herdr" for p in packages):
        raise InventoryError("Cargo metadata does not identify the herdr root package")
    pairs = tree_packages(tree)
    selected = [p for p in packages if (p["name"], p["version"]) in pairs]
    missing = pairs - {(p["name"], p["version"]) for p in selected}
    if missing:
        raise InventoryError(
            f"cargo tree packages absent from target metadata: {sorted(missing)}"
        )
    return sorted(selected, key=lambda p: (p["name"], p["version"], p["id"]))


def registry_archive(package: dict[str, Any], checksum: str) -> Path:
    """Find the Cargo cache archive and verify it against the locked checksum."""
    name, version = package["name"], package["version"]
    if not SAFE_NAME.fullmatch(name) or not SAFE_NAME.fullmatch(version):
        raise InventoryError(f"unsafe Cargo package identity: {name} {version}")
    source_dir = Path(package["manifest_path"]).parent.resolve()
    if source_dir.name != f"{name}-{version}" or source_dir.parent.parent.name != "src":
        raise InventoryError(
            f"unsupported registry source layout for {name} {version}: {source_dir}"
        )
    registry_dir = source_dir.parent.parent.parent
    cache = registry_dir / "cache" / source_dir.parent.name
    filename = f"{name}-{version}.crate"
    archive = cache / filename
    try:
        archive = archive.resolve(strict=True)
        archive.relative_to(cache.resolve(strict=True))
        if not archive.is_file():
            raise InventoryError(f"crate archive is not a regular file: {archive}")
        with archive.open("rb") as source:
            digest = hashlib.file_digest(source, "sha256").hexdigest()
    except (OSError, ValueError) as error:
        raise InventoryError(
            f"missing cached crate archive for {name} {version}: {error}"
        ) from error
    if digest != checksum:
        raise InventoryError(f"Cargo.lock checksum mismatch for {name} {version}")
    return archive


def tar_notices(
    package: dict[str, Any], archive: Path
) -> tuple[list[tuple[str, bytes]], str | None]:
    """Read notices and VCS identity from a verified crate without extraction."""
    name, version = package["name"], package["version"]
    prefix = f"{name}-{version}/"
    declared = package.get("license_file")
    explicit = None
    if declared:
        try:
            explicit = (
                Path(declared)
                .relative_to(Path(package["manifest_path"]).parent)
                .as_posix()
            )
        except ValueError as error:
            raise InventoryError(
                f"license-file escapes {name} {version}: {declared}"
            ) from error
        safe_relative(explicit)
    found: dict[str, bytes] = {}
    vcs_commit = None
    try:
        with tarfile.open(archive, "r:gz") as tar:
            for member in tar:
                if not member.name.startswith(prefix):
                    continue
                relative = member.name[len(prefix) :]
                is_notice = (
                    PurePosixPath(relative).name.upper().startswith(NOTICE_PREFIXES)
                )
                if not is_notice and relative not in (explicit, ".cargo_vcs_info.json"):
                    continue
                safe_relative(relative)
                if member.isdir():
                    continue
                if not member.isfile() or member.size > MAX_NOTICE_BYTES:
                    raise InventoryError(
                        f"invalid archive notice {name} {version}: {relative}"
                    )
                source = tar.extractfile(member)
                if source is None:
                    raise InventoryError(f"cannot read {name} {version}: {relative}")
                data = source.read()
                if not data:
                    raise InventoryError(
                        f"empty archive notice {name} {version}: {relative}"
                    )
                if relative == ".cargo_vcs_info.json":
                    vcs_commit = json.loads(data)["git"]["sha1"]
                elif relative in found:
                    raise InventoryError(
                        f"duplicate archive notice {name} {version}: {relative}"
                    )
                else:
                    local_data = read_beneath(
                        Path(package["manifest_path"]).parent, relative
                    )
                    if local_data != data:
                        raise InventoryError(
                            f"unpacked notice differs from locked archive: {name} {version} {relative}"
                        )
                    found[relative] = data
    except (OSError, tarfile.TarError, ValueError, KeyError) as error:
        raise InventoryError(
            f"cannot inspect archive for {name} {version}: {error}"
        ) from error
    if explicit and explicit not in found:
        raise InventoryError(
            f"declared license-file missing in {name} {version}: {explicit}"
        )
    return sorted(found.items()), vcs_commit


def add_notice(
    stage: Path, directory: str, filename: str, data: bytes, source: str
) -> dict[str, str]:
    """Write one uniquely named notice and return its inventory record."""
    relative = safe_relative(f"{directory}/{filename}")
    destination = stage.joinpath(*relative.parts)
    destination.parent.mkdir(parents=True, exist_ok=True)
    try:
        with destination.open("xb") as output:
            output.write(data)
    except FileExistsError as error:
        raise InventoryError(f"notice destination collision: {relative}") from error
    return {"path": relative.as_posix(), "sha256": sha256(data), "source": source}


def fallback_notices(
    root: Path, package: dict[str, Any], vcs_commit: str | None, rust_doc: Path
) -> list[tuple[str, bytes, str]]:
    """Resolve only verified, exact-version notice omissions."""
    identity = (package["name"], package["version"])
    if (
        identity in RATATUI_PACKAGES
        and vcs_commit == RATATUI_COMMIT
        and package["license"] == "MIT"
    ):
        filename = "ratatui-0a2a7c0-LICENSE.txt"
        url = f"https://github.com/ratatui/ratatui/blob/{RATATUI_COMMIT}/LICENSE"
        return [
            (
                "LICENSE",
                pinned_material(root, filename),
                url + " (whitespace-normalized text)",
            )
        ]
    if identity in OBJC_COMMITS and vcs_commit == OBJC_COMMITS[identity]:
        if package["license"] not in ("MIT", "Zlib OR Apache-2.0 OR MIT"):
            raise InventoryError(f"unexpected license expression for {identity}")
        url = f"https://github.com/madsmtm/objc2/blob/{vcs_commit}/LICENSE.md"
        return [
            (
                "LICENSE-upstream.md",
                pinned_material(root, "objc2-LICENSE.md"),
                url + " (whitespace-normalized text)",
            ),
            (
                "LICENSE-MIT-template.txt",
                read_beneath(rust_doc, "licenses/MIT.txt"),
                "Rust toolchain MIT template referenced by the upstream license; its copyright placeholder is unchanged",
            ),
        ]
    return []


def cargo_inventory(
    root: Path,
    stage: Path,
    packages: list[dict[str, Any]],
    locked: dict[tuple[str, str, str | None], dict[str, Any]],
    rust_doc: Path,
) -> list[dict[str, Any]]:
    """Copy each selected Cargo package's locked license and notice material."""
    entries = []
    for package in packages:
        name, version, source = (
            package["name"],
            package["version"],
            package.get("source"),
        )
        key = (name, version, source)
        if key not in locked:
            raise InventoryError(f"metadata package missing from Cargo.lock: {key}")
        expression = package.get("license")
        if not expression and not package.get("license_file"):
            raise InventoryError(
                f"missing license expression and license-file for {name} {version}"
            )
        identity = (
            f"{name}-{version}-{sha256((source or 'workspace/path').encode())[:12]}"
        )
        safe_relative(identity)
        directory = f"cargo/{identity}"
        notices: list[tuple[str, bytes, str]] = []
        if source and source.startswith("registry+"):
            checksum = locked[key].get("checksum")
            if not checksum:
                raise InventoryError(
                    f"missing Cargo.lock checksum for {name} {version}"
                )
            archive = registry_archive(package, checksum)
            archive_notices, vcs_commit = tar_notices(package, archive)
            notices = [
                (filename, data, f"Cargo.lock-verified registry archive: {filename}")
                for filename, data in archive_notices
            ]
            if not notices:
                notices = fallback_notices(root, package, vcs_commit, rust_doc)
        elif source is None:
            package_root = Path(package["manifest_path"]).parent.resolve()
            try:
                relative_root = package_root.relative_to(root.resolve()).as_posix()
            except ValueError as error:
                raise InventoryError(
                    f"local dependency is outside the workspace: {name} {version}"
                ) from error
            if name == "ghostty-vt" and relative_root == "crates/ghostty-vt":
                notices = [
                    ("LICENSE", read_beneath(root, "LICENSE"), "workspace root LICENSE")
                ]
            else:
                explicit = package.get("license_file")
                if explicit:
                    try:
                        declared = Path(explicit).relative_to(package_root).as_posix()
                    except ValueError as error:
                        raise InventoryError(
                            f"license-file escapes {name} {version}: {explicit}"
                        ) from error
                    notices.append(
                        (
                            declared,
                            read_beneath(package_root, declared),
                            f"{relative_root}/{declared}",
                        )
                    )
                for candidate in sorted(package_root.iterdir()):
                    if candidate.name.upper().startswith(
                        NOTICE_PREFIXES
                    ) and candidate.name != (declared if explicit else None):
                        notices.append(
                            (
                                candidate.name,
                                read_beneath(package_root, candidate.name),
                                f"{relative_root}/{candidate.name}",
                            )
                        )
        else:
            raise InventoryError(
                f"unsupported Cargo source for {name} {version}: {source}"
            )
        if not notices or not (
            package.get("license_file")
            or any(
                Path(n[0]).name.upper().startswith(LICENSE_PREFIXES) for n in notices
            )
        ):
            raise InventoryError(
                f"missing license material for {name} {version}; inspect its exact source and add a pinned mapping"
            )
        copied = []
        for index, (filename, data, provenance) in enumerate(notices):
            basename = PurePosixPath(filename).name
            copied.append(
                add_notice(
                    stage, directory, f"{index:02d}-{basename}", data, provenance
                )
            )
        entries.append(
            {
                "name": name,
                "version": version,
                "source": source or "workspace/path",
                "license_expression": expression,
                "cargo_checksum": locked[key].get("checksum"),
                "repository": package.get("repository"),
                "notices": copied,
            }
        )
    return entries


def native_inventory(
    root: Path, stage: Path, target: str, rustc: str, zig: str
) -> list[dict[str, Any]]:
    """Copy licenses for known non-Cargo sources and the build toolchain."""
    rust_sysroot = Path(
        run_command([rustc, "--print", "sysroot"], root).strip()
    ).resolve()
    rust_doc = rust_sysroot / "share" / "doc" / "rust"
    ghostty = json.loads(read_beneath(root / "vendor", "libghostty-vt.vendor.json"))
    entries = [
        {
            "name": "libghostty-vt",
            "version": read_beneath(root / "vendor/libghostty-vt", "VERSION")
            .decode()
            .strip(),
            "source": f"https://github.com/ghostty-org/ghostty/tree/{ghostty['source_commit']}",
            "notices": [
                add_notice(
                    stage,
                    "native/libghostty-vt",
                    "LICENSE",
                    read_beneath(root / "vendor/libghostty-vt", "LICENSE"),
                    "vendored source",
                )
            ],
        }
    ]
    zon = read_beneath(root / "vendor/libghostty-vt", "build.zig.zon").decode("utf-8")
    match = re.search(r"\.uucode\s*=\s*\.\{(.*?)\},", zon, re.DOTALL)
    if not match:
        raise InventoryError(
            "cannot find the uucode dependency in vendor/libghostty-vt/build.zig.zon"
        )
    hash_match = re.search(r'\.hash\s*=\s*"([^"]+)"', match.group(1))
    url_match = re.search(r'\.url\s*=\s*"([^"]+)"', match.group(1))
    if (
        not hash_match
        or hash_match.group(1) != UUCODE_HASH
        or not url_match
        or UUCODE_COMMIT not in url_match.group(1)
    ):
        raise InventoryError(
            "uucode pin changed; refresh and verify its third-party license materials"
        )
    cache_root = root / "vendor/libghostty-vt/zig-pkg"
    package_root = cache_root / UUCODE_HASH
    try:
        package_root = package_root.resolve(strict=True)
        package_root.relative_to(cache_root.resolve(strict=True))
        if not package_root.is_dir():
            raise InventoryError(f"Zig package is not a directory: {package_root}")
    except (OSError, ValueError) as error:
        raise InventoryError(
            f"missing or unsafe Zig package {package_root}; build libghostty-vt before packaging notices: {error}"
        ) from error
    with tempfile.TemporaryDirectory(prefix="herdr-zig-license-") as temp:
        actual = run_command(
            [zig, "fetch", "--global-cache-dir", temp, str(package_root)],
            root / "vendor/libghostty-vt",
        ).strip()
        if actual != UUCODE_HASH:
            raise InventoryError(f"uucode Zig package hash mismatch: {actual}")
    uucode_notices = [
        add_notice(
            stage,
            "native/uucode",
            "LICENSE.md",
            read_beneath(package_root, "LICENSE.md"),
            "Zig package verified against build.zig.zon",
        )
    ]
    for suffix in ("Bjoern_Hoehrmann", "unicode"):
        filename = f"uucode-2826a37-LICENSE_{suffix}.txt"
        url = f"https://github.com/jacobsandlund/uucode/blob/{UUCODE_COMMIT}/licenses/LICENSE_{suffix}"
        uucode_notices.append(
            add_notice(
                stage,
                "native/uucode",
                f"LICENSE_{suffix}.txt",
                pinned_material(root, filename),
                url + " (whitespace-normalized text)",
            )
        )
    entries.append(
        {
            "name": "uucode",
            "version": "0.2.0",
            "source": url_match.group(1),
            "zig_package_hash": UUCODE_HASH,
            "notices": uucode_notices,
        }
    )
    entries.append(
        {
            "name": "rust-standard-library",
            "version": run_command([rustc, "--version"], root).strip(),
            "source": "selected Rust toolchain",
            "notices": [
                add_notice(
                    stage,
                    "native/rust",
                    "COPYRIGHT-library.html",
                    read_beneath(rust_doc, "COPYRIGHT-library.html"),
                    "selected Rust toolchain",
                ),
                add_notice(
                    stage,
                    "native/rust",
                    "Apache-2.0.txt",
                    read_beneath(rust_doc, "licenses/Apache-2.0.txt"),
                    "selected Rust toolchain",
                ),
                add_notice(
                    stage,
                    "native/rust",
                    "MIT.txt",
                    read_beneath(rust_doc, "licenses/MIT.txt"),
                    "selected Rust toolchain",
                ),
            ],
        }
    )
    if "-linux-musl" in target:
        with tempfile.TemporaryDirectory(prefix="herdr-zig-env-") as temp:
            env = dict(os.environ, ZIG_GLOBAL_CACHE_DIR=temp)
            text = run_command([zig, "env"], root, env)
        match = re.search(r'\.lib_dir\s*=\s*"([^"]+)"', text)
        if not match:
            raise InventoryError("cannot locate Zig's libc notice from zig env")
        zig_lib = Path(match.group(1))
        if not zig_lib.is_absolute():
            zig_lib = root / zig_lib
        entries.append(
            {
                "name": "musl",
                "version": "toolchain-provided",
                "source": "Zig toolchain musl COPYRIGHT; exact Rust self-contained libc version is not identified",
                "notices": [
                    add_notice(
                        stage,
                        "native/musl",
                        "COPYRIGHT",
                        read_beneath(zig_lib, "libc/musl/COPYRIGHT"),
                        "selected Zig toolchain",
                    )
                ],
            }
        )
    return entries


def build_inventory(
    root: Path, output: Path, target: str, cargo: str, rustc: str, zig: str
) -> None:
    """Create a complete notice directory or fail before publishing it."""
    root = root.resolve()
    if output.exists() or output.is_symlink():
        raise InventoryError(f"output directory already exists: {output}")
    if not output.parent.is_dir():
        raise InventoryError(f"output parent does not exist: {output.parent}")
    lock_bytes, locked = read_lock(root)
    metadata_text = run_command(
        [
            cargo,
            "metadata",
            "--locked",
            "--format-version=1",
            "--filter-platform",
            target,
        ],
        root,
    )
    tree = run_command(
        [
            cargo,
            "tree",
            "--locked",
            "--target",
            target,
            "--package",
            "herdr",
            "--edges",
            "normal,build",
            "--prefix",
            "none",
            "--format",
            "{p}",
        ],
        root,
    )
    if (root / "Cargo.lock").read_bytes() != lock_bytes:
        raise InventoryError("Cargo.lock changed while collecting dependency metadata")
    metadata = json.loads(metadata_text)
    packages = selected_packages(metadata, tree, root)
    rust_sysroot = Path(
        run_command([rustc, "--print", "sysroot"], root).strip()
    ).resolve()
    with tempfile.TemporaryDirectory(
        prefix=".herdr-notices-", dir=output.parent
    ) as temp:
        stage = Path(temp)
        cargo_entries = cargo_inventory(
            root, stage, packages, locked, rust_sysroot / "share/doc/rust"
        )
        native_entries = native_inventory(root, stage, target, rustc, zig)
        inventory = {
            "schema_version": 1,
            "target": target,
            "cargo_lock_sha256": sha256(lock_bytes),
            "scope": "Target-filtered Cargo normal and build dependency tree, including build-only dependencies; ambiguous name/version matches include all matching metadata sources. This is a conservative inventory, not an exact runtime SBOM.",
            "limitations": [
                "Platform SDK and operating-system components are not inventoried; Windows ConPTY notices are packaged separately.",
                "Some upstream notice texts are retained as whitespace-normalized copies; their individual source URLs and local digests are recorded.",
                "Zig's musl notice is included for Linux, but the exact source version of Rust's self-contained libc is not identified.",
            ],
            "cargo_packages": cargo_entries,
            "native_components": native_entries,
        }
        (stage / "inventory.json").write_text(
            json.dumps(inventory, indent=2, sort_keys=True) + "\n", encoding="utf-8"
        )
        output.mkdir()
        try:
            for item in stage.iterdir():
                shutil.move(str(item), str(output / item.name))
        except OSError as error:
            raise InventoryError(
                f"failed to stage notices under {output}: {error}"
            ) from error


def main() -> int:
    """Parse arguments and create a release notice inventory."""
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--target", required=True, help="Rust target triple used for the release build"
    )
    parser.add_argument(
        "--output-dir",
        required=True,
        type=Path,
        help="New destination directory inside the release staging area",
    )
    parser.add_argument("--cargo", default="cargo", help="Cargo executable")
    parser.add_argument("--rustc", default="rustc", help="Rust compiler executable")
    parser.add_argument("--zig", default="zig", help="Zig executable")
    args = parser.parse_args()
    try:
        build_inventory(
            PROJECT_ROOT, args.output_dir, args.target, args.cargo, args.rustc, args.zig
        )
    except (
        InventoryError,
        OSError,
        ValueError,
        KeyError,
        json.JSONDecodeError,
    ) as error:
        print(f"release licenses: {error}", file=sys.stderr)
        return 1
    print(f"release licenses: wrote {args.output_dir / 'inventory.json'}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
