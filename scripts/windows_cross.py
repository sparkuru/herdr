"""Configure Windows SDK setup, checks and cross-builds from Unix hosts."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


SDK_ROOT = Path.home() / ".local/share/herdr/windows-cross"
LIBC_ENV = "LIBGHOSTTY_VT_WINDOWS_LIBC"
SDK_ROOT_ENV = "HERDR_WINDOWS_SDK_ROOT"
TARGET = "x86_64-pc-windows-msvc"


def libc_contents(root: Path) -> str:
    paths = {
        "include_dir": root / "sdk/include/ucrt",
        "sys_include_dir": root / "crt/include",
        "crt_dir": root / "sdk/lib/ucrt/x86_64",
        "msvc_lib_dir": root / "crt/lib/x86_64",
        "kernel32_lib_dir": root / "sdk/lib/um/x86_64",
    }
    required = {
        "include_dir": "stdlib.h",
        "sys_include_dir": "vcruntime.h",
        "crt_dir": "ucrt.lib",
        "msvc_lib_dir": "vcruntime.lib",
        "kernel32_lib_dir": "kernel32.lib",
    }
    for key, filename in required.items():
        if not (paths[key] / filename).is_file():
            raise ValueError(f"Windows SDK is incomplete: missing {paths[key] / filename}")
    return "".join(f"{key}={value}\n" for key, value in paths.items()) + "gcc_dir=\n"


def libc_path() -> Path:
    override = os.environ.get(LIBC_ENV)
    path = Path(override).expanduser() if override else SDK_ROOT / "libc.txt"
    if not path.is_file():
        raise ValueError(
            f"Windows cross-check needs SDK configuration at {path}.\n"
            "Run `just setup-windows-cross` once, or set "
            f"{LIBC_ENV} to an existing Zig libc configuration."
        )
    return path.resolve()


def release_sdk_configuration() -> tuple[str, dict[str, Path]]:
    """Read an existing SDK without downloading or modifying its contents."""
    root_override = os.environ.get(SDK_ROOT_ENV)
    libc_override = os.environ.get(LIBC_ENV)
    if root_override and libc_override:
        raise ValueError(f"Set only one of {SDK_ROOT_ENV} and {LIBC_ENV}.")
    if libc_override:
        contents = libc_path().read_text(encoding="utf-8")
    else:
        root = Path(root_override).expanduser() if root_override else SDK_ROOT
        try:
            contents = libc_contents(root.resolve())
        except ValueError as error:
            raise ValueError(
                f"{error}\nProvide an existing xwin SDK using {SDK_ROOT_ENV}, "
                f"set {LIBC_ENV}, or run `just setup-windows-cross` after "
                "reviewing Microsoft's SDK license."
            ) from error

    fields: dict[str, str] = {}
    for line in contents.splitlines():
        line = line.strip()
        if not line or line.startswith("#"):
            continue
        key, separator, value = line.partition("=")
        if not separator or key in fields:
            raise ValueError("Windows SDK libc configuration contains invalid or duplicate fields")
        fields[key] = value

    required = {
        "include_dir": ("stdlib.h",),
        "sys_include_dir": ("vcruntime.h",),
        "crt_dir": ("ucrt.lib", "libucrt.lib"),
        "msvc_lib_dir": ("vcruntime.lib", "libvcruntime.lib", "libcmt.lib"),
        "kernel32_lib_dir": ("kernel32.lib",),
    }
    paths: dict[str, Path] = {}
    for key, filenames in required.items():
        value = fields.get(key, "")
        if not value or "\x1f" in value or not Path(value).is_absolute():
            raise ValueError(f"Windows SDK libc configuration needs an absolute {key} path")
        paths[key] = Path(value)
        for filename in filenames:
            if not (paths[key] / filename).is_file():
                raise ValueError(f"Windows SDK is incomplete: missing {paths[key] / filename}")
    return contents, paths


def release_linker() -> Path:
    """Locate the host linker bundled with the selected Rust compiler."""
    rustc = os.environ.get("RUSTC", "rustc")
    version = subprocess.run(
        [rustc, "-vV"], check=True, capture_output=True, text=True
    ).stdout
    host = next((line.removeprefix("host: ") for line in version.splitlines()
                 if line.startswith("host: ")), "")
    if not host:
        raise ValueError("Could not determine the Rust compiler host for lld-link")
    sysroot = subprocess.run(
        [rustc, "--print", "sysroot"], check=True, capture_output=True, text=True
    ).stdout.strip()
    linker = Path(sysroot) / "lib/rustlib" / host / "bin/gcc-ld/lld-link"
    if not linker.is_file() or not os.access(linker, os.X_OK):
        raise ValueError(f"The selected Rust compiler has no usable lld-link: {linker}")
    return linker


def release_configuration() -> tuple[str, dict[str, Path], Path]:
    """Validate all prerequisites without starting a build or SDK download."""
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"):
        if os.environ.get(key):
            raise ValueError(f"Unset {key}; it would override the Windows release flags")
    contents, paths = release_sdk_configuration()
    return contents, paths, release_linker()


def release_build(command: list[str]) -> None:
    """Run a target-specific Cargo command with the validated cross environment."""
    if not command or Path(command[0]).name not in ("cargo", "cargo.exe"):
        raise ValueError("Windows cross-build expects `-- cargo build ... --target " + TARGET + "`")
    target_arguments = [
        command[index + 1] if value == "--target" and index + 1 < len(command)
        else value.removeprefix("--target=")
        for index, value in enumerate(command)
        if value == "--target" or value.startswith("--target=")
    ]
    if target_arguments != [TARGET]:
        raise ValueError(f"Windows cross-build requires exactly one `--target {TARGET}`")
    contents, paths, linker = release_configuration()
    with tempfile.TemporaryDirectory(prefix="herdr-windows-cross-") as temporary:
        config = Path(temporary) / "libc.txt"
        config.write_text(contents, encoding="utf-8")
        flags = ["-C", "target-feature=+crt-static", "-C", "linker-flavor=msvc"]
        for key in ("crt_dir", "msvc_lib_dir", "kernel32_lib_dir"):
            flags.extend(("-L", f"native={paths[key]}"))
        env = {
            **os.environ,
            LIBC_ENV: str(config),
            "LIB": "",
            "CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER": str(linker),
            "CARGO_ENCODED_RUSTFLAGS": "\x1f".join(flags),
        }
        subprocess.run(command, env=env, check=True)


def setup(accept_license: bool) -> None:
    if not shutil.which("xwin"):
        raise ValueError("Install xwin first: cargo install xwin --locked")
    if not shutil.which(os.environ.get("ZIG", "zig")):
        raise ValueError("Install Zig 0.16.0 first, or set ZIG to its executable.")
    SDK_ROOT.mkdir(parents=True, exist_ok=True)
    # SDK downloads can be large; /tmp is often RAM-backed on Linux.
    temp_parent = "/var/tmp" if sys.platform.startswith("linux") else None
    with tempfile.TemporaryDirectory(prefix="herdr-windows-sdk-", dir=temp_parent) as cache:
        command = ["xwin", "--arch", "x86_64", "--cache-dir", cache]
        if accept_license:
            command.append("--accept-license")
        subprocess.run(command + ["splat", "--copy", "--output", str(SDK_ROOT)], check=True)
    config = SDK_ROOT / "libc.txt"
    config.write_text(libc_contents(SDK_ROOT))
    subprocess.run(
        [os.environ.get("ZIG", "zig"), "libc", "-target", "x86_64-windows-msvc", str(config)],
        check=True,
    )
    print(f"Windows SDK configured at {config}. Run `just windows-lint` or `just check`.")


def lint() -> None:
    env = {**os.environ, LIBC_ENV: str(libc_path()), "LIBGHOSTTY_VT_SIMD": "false"}
    subprocess.run(["rustup", "target", "add", TARGET], check=True)
    subprocess.run(
        # --tests also checks Windows-only test code, which Unix builds never compile.
        [
            "cargo",
            "clippy",
            "--bin",
            "herdr",
            "--tests",
            "--locked",
            "--target",
            TARGET,
            "--",
            "-D",
            "warnings",
        ],
        env=env,
        check=True,
    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    setup_parser = commands.add_parser("setup", help="Download Microsoft's SDK using xwin")
    setup_parser.add_argument(
        "--accept-license", action="store_true",
        help="Explicitly accept Microsoft's SDK license instead of xwin's interactive prompt",
    )
    commands.add_parser("lint", help="Run Windows clippy with the configured SDK")
    commands.add_parser("check", help="Check the existing Windows release SDK and linker")
    build_parser = commands.add_parser("build", help="Run a Windows cross-build with the existing SDK")
    build_parser.add_argument("cargo_command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    try:
        if args.command == "setup":
            setup(args.accept_license)
        elif args.command == "lint":
            lint()
        elif args.command == "check":
            release_configuration()
        else:
            command = args.cargo_command
            release_build(command[1:] if command and command[0] == "--" else command)
    except (ValueError, OSError) as error:
        print(error, file=sys.stderr)
        return 1
    except subprocess.CalledProcessError as error:
        return error.returncode
    return 0


if __name__ == "__main__":
    sys.exit(main())
