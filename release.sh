#!/usr/bin/env bash
set -Eeuo pipefail

readonly SCRIPT_NAME=${0##*/}
readonly EXPECTED_ZIG_VERSION=0.16.0

project_root=
work_dir=
output_dir=
output_created=false
target=
notes_file=
conpty_package=
base_version=
source_commit=
build_id=
build_version=
rust_target=
platform=
architecture=
linkage=
archive_name=
smoke_result=not-run
python_command=
rustc_command=${RUSTC:-rustc}
zig_command=${ZIG:-zig}
declare -a checksum_command=()

usage() {
    cat <<USAGE
Usage: $SCRIPT_NAME [--target TARGET] [--notes FILE] [--conpty-package FILE]

Build and verify a local release from a clean, committed checkout. The Cargo
package version tracks upstream; the displayed version includes the fork commit.

Targets:
  linux-x86_64   x86_64 Linux, static musl
  linux-aarch64  AArch64 Linux, static musl
  macos-x86_64   Intel macOS
  macos-aarch64  Apple silicon macOS
  windows-x86_64 Windows x86_64

The default target matches the host. A Linux host or ./hako release can build
every target; macOS and Windows targets also require their respective SDKs.
Install Python 3.11+, Rust 1.96.1, Zig 0.16.0 and the selected Rust target
beforehand; Linux uses Rust's linker and Zig's musl C compiler.
Windows additionally needs Microsoft's pinned ConPTY package;
the packaging tool downloads that package if its cache is missing. Use
--conpty-package to supply an existing package. macOS
and Windows retain their required operating-system libraries.

Set HERDR_WINDOWS_SDK_ROOT to an existing xwin SDK root or use the setup under
.devhome; set HERDR_MACOS_SDK to an existing Apple SDK for macOS cross builds.
Neither SDK nor its license is installed or accepted implicitly.

The release archive, SHA-256 file, metadata and release notes are written to
  dist/<upstream-version>-fork.<source-commit>/<target>/
A previous output is never replaced. --notes adds verified Markdown to the
release notes. Cross-target packages are inspected but must be smoke
tested on their target machine. On success, the script displays the current
target's files, suggested tag, release notes and manual publication steps.
No tag, commit, push, upload or installation occurs.
USAGE
}

die() {
    printf 'Error: %s\n' "$*" >&2
    exit 1
}

require_command() {
    command -v "$1" >/dev/null 2>&1 || die "required command not found: $1"
}

validate_tool_command() {
    local name=$1 value=$2

    case $value in
    /* | [A-Za-z]:\\* | [A-Za-z]:/* | \\\\*) ;;
    [A-Za-z]:* | */* | *\\*) die "$name must be an absolute path or a command on PATH" ;;
    esac
}

display_output_dir() {
    if [[ -n ${HERDR_RELEASE_DISPLAY_ROOT:-} ]]; then
        printf '%s/dist/%s/%s' "$HERDR_RELEASE_DISPLAY_ROOT" "$build_version" "$target"
    else
        printf '%s' "$output_dir"
    fi
}

cleanup() {
    local status=$?
    if [[ -n $work_dir && -d $work_dir ]]; then
        rm -rf -- "$work_dir"
    fi
    if [[ $status -ne 0 && $output_created == true ]]; then
        printf 'Warning: incomplete output remains at %s\n' "$(display_output_dir)" >&2
    fi
}

parse_args() {
    while [[ $# -gt 0 ]]; do
        case $1 in
        --target)
            [[ $# -ge 2 && -z $target && -n $2 ]] || die 'use --target once with a value'
            target=$2
            shift 2
            ;;
        --notes)
            [[ $# -ge 2 && -z $notes_file && -n $2 ]] || die 'use --notes once with a file'
            notes_file=$2
            shift 2
            ;;
        --conpty-package)
            [[ $# -ge 2 && -z $conpty_package && -n $2 ]] || die 'use --conpty-package once with a path'
            conpty_package=$2
            shift 2
            ;;
        --help | -h)
            usage
            exit 0
            ;;
        *) die "unknown argument: $1" ;;
        esac
    done
    if [[ -n $notes_file ]]; then
        [[ -f $notes_file && -r $notes_file && -s $notes_file ]] || die "notes file must be readable and nonempty: $notes_file"
        notes_file=$(cd -- "$(dirname -- "$notes_file")" && pwd -P)/${notes_file##*/}
    fi
    if [[ -n $conpty_package ]]; then
        [[ -f $conpty_package && -r $conpty_package ]] || die "ConPTY package must be a readable file: $conpty_package"
        conpty_package=$(cd -- "$(dirname -- "$conpty_package")" && pwd -P)/${conpty_package##*/}
    fi
}

host_platform() {
    case $(uname -s) in
    Linux) printf '%s\n' linux ;;
    Darwin) printf '%s\n' macos ;;
    MINGW* | MSYS* | CYGWIN*) printf '%s\n' windows ;;
    *) die 'unsupported build host; use Linux, macOS or Windows with Bash' ;;
    esac
}

host_architecture() {
    case $(uname -m) in
    x86_64 | amd64) printf '%s\n' x86_64 ;;
    aarch64 | arm64) printf '%s\n' aarch64 ;;
    *) die 'unsupported host architecture; use x86_64 or aarch64' ;;
    esac
}

select_target() {
    local host_os
    host_os=$(host_platform)
    if [[ -z $target ]]; then
        target="$host_os-$(host_architecture)"
    fi
    case $target in
    linux-x86_64)
        platform=linux architecture=x86_64 rust_target=x86_64-unknown-linux-musl
        linkage='static musl'
        ;;
    linux-aarch64)
        platform=linux architecture=aarch64 rust_target=aarch64-unknown-linux-musl
        linkage='static musl'
        ;;
    macos-x86_64)
        platform=macos architecture=x86_64 rust_target=x86_64-apple-darwin
        linkage='static application dependencies; Apple system libraries dynamic'
        ;;
    macos-aarch64)
        platform=macos architecture=aarch64 rust_target=aarch64-apple-darwin
        linkage='static application dependencies; Apple system libraries dynamic'
        ;;
    windows-x86_64)
        platform=windows architecture=x86_64 rust_target=x86_64-pc-windows-msvc
        linkage='static MSVC CRT; Windows system libraries and bundled ConPTY dynamic'
        ;;
    *) die "unsupported target: $target" ;;
    esac
    [[ $host_os == linux || $platform == "$host_os" ]] || die "$target requires a Linux or $platform build host"
    if [[ $platform != windows && -n $conpty_package ]]; then
        die '--conpty-package is only valid for a Windows release'
    fi
}

select_checksum_command() {
    if command -v sha256sum >/dev/null 2>&1; then
        checksum_command=(sha256sum)
    elif command -v shasum >/dev/null 2>&1; then
        checksum_command=(shasum -a 256)
    else
        die 'required command not found: sha256sum or shasum'
    fi
}

select_python() {
    if command -v python3 >/dev/null 2>&1; then
        python_command=python3
    elif command -v python >/dev/null 2>&1; then
        python_command=python
    else
        die 'Python 3.11 or later is required for release packaging'
    fi
    "$python_command" -c 'import sys; sys.exit(0 if sys.version_info >= (3, 11) else 1)' || die 'Python 3.11 or later is required for release packaging'
}

check_source_state() {
    local current_commit
    current_commit=$(git -C "$project_root" rev-parse --verify 'HEAD^{commit}') || die 'cannot read HEAD commit'
    [[ $current_commit == "$source_commit" ]] || die 'HEAD changed during release preparation'
    git -C "$project_root" status --porcelain=v1 --untracked-files=all >"$work_dir/git-status.txt" || die 'cannot inspect Git working tree'
    if [[ -s $work_dir/git-status.txt ]]; then
        cat "$work_dir/git-status.txt" >&2
        die 'the Git working tree must be clean, including untracked files'
    fi
}

read_source_identity() {
    local git_root
    git_root=$(git -C "$project_root" rev-parse --show-toplevel) || die 'release.sh must be in a Git checkout'
    git_root=$(cd -- "$git_root" && pwd -P)
    [[ $git_root == "$project_root" ]] || die 'release.sh must be at the checkout root'
    source_commit=$(git -C "$project_root" rev-parse --verify 'HEAD^{commit}') || die 'a committed HEAD is required'
    build_id=${source_commit:0:12}
    base_version=$(awk '
        /^\[package\]$/ { package = 1; next }
        /^\[/ { package = 0 }
        package && /^version[[:space:]]*=/ { sub(/^[^"]*"/, ""); sub(/".*/, ""); print; exit }
    ' "$project_root/Cargo.toml")
    [[ $base_version =~ ^[0-9]+\.[0-9]+\.[0-9]+([.+-][A-Za-z0-9.-]+)?$ ]] || die 'cannot determine a safe Cargo package version'
    build_version="${base_version}-fork.${build_id}"
    output_dir="$project_root/dist/$build_version/$target"
    [[ ! -L $project_root/dist && ! -L $project_root/dist/$build_version ]] || die 'release output parents must not be symlinks'
    [[ ! -e $output_dir && ! -L $output_dir ]] || die "output directory already exists: $(display_output_dir)"
    check_source_state
}

check_tools() {
    local dependency target_libdir zig_version expected_rust_version rustc_version
    validate_tool_command RUSTC "$rustc_command"
    validate_tool_command ZIG "$zig_command"
    for dependency in awk cargo cat cp git grep mkdir mktemp mv rm tar uname; do
        require_command "$dependency"
    done
    (cd -- "$project_root" && require_command "$rustc_command" && require_command "$zig_command")
    select_checksum_command
    expected_rust_version=$(awk '/^channel[[:space:]]*=/ { sub(/^[^"]*"/, ""); sub(/".*/, ""); print; exit }' "$project_root/rust-toolchain.toml")
    [[ $expected_rust_version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die 'cannot determine the pinned Rust toolchain version'
    rustc_version=$(cd -- "$project_root" && "$rustc_command" --version)
    [[ $rustc_version == "rustc $expected_rust_version "* ]] || die "Rust $expected_rust_version is required; found $rustc_version"
    zig_version=$(cd -- "$project_root" && "$zig_command" version)
    [[ $zig_version == "$EXPECTED_ZIG_VERSION" ]] || die "Zig $EXPECTED_ZIG_VERSION is required; found $zig_version"
    target_libdir=$(cd -- "$project_root" && "$rustc_command" --print target-libdir --target "$rust_target") || die "cannot inspect Rust target $rust_target"
    if [[ $(host_platform) == windows ]]; then
        require_command cygpath
        target_libdir=$(cygpath -u "$target_libdir")
    fi
    compgen -G "$target_libdir/libstd-*.rlib" >/dev/null || die "Rust target $rust_target is not installed; run rustup target add $rust_target"
    select_python
    case $platform in
    linux)
        require_command readelf
        [[ -z ${RUSTFLAGS:-} && -z ${CARGO_ENCODED_RUSTFLAGS:-} ]] || die 'unset RUSTFLAGS and CARGO_ENCODED_RUSTFLAGS; they override the required musl linker settings'
        [[ -x $project_root/scripts/release-zig-cc.sh && -x $project_root/scripts/release-zig-ar.sh ]] || die 'the release Zig compiler helpers are missing or not executable'
        ;;
    macos)
        if [[ $(host_platform) == linux ]]; then
            "$python_command" "$project_root/scripts/release_macos.py" check
        else
            require_command lipo
            require_command otool
            require_command xcrun
            xcrun --show-sdk-path >/dev/null || die 'the Xcode macOS SDK is required'
        fi
        ;;
    windows)
        if [[ $(host_platform) == linux ]]; then
            "$python_command" "$project_root/scripts/windows_cross.py" check
        fi
        ;;
    esac
}

build_release() {
    local -a build_environment=(
        "HERDR_BUILD_CHANNEL=fork"
        "HERDR_BUILD_ID=$build_id"
        "HERDR_BUILD_COMMIT=$source_commit"
        'CARGO_TARGET_DIR=target'
    )
    if [[ $platform == linux ]]; then
        build_environment+=("HERDR_ZIG_CC_TARGET=$architecture-linux-musl")
        case $architecture in
        x86_64)
            build_environment+=("CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld" "CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS=-C linker-flavor=ld.lld" "CC_x86_64_unknown_linux_musl=$project_root/scripts/release-zig-cc.sh" "AR_x86_64_unknown_linux_musl=$project_root/scripts/release-zig-ar.sh")
            ;;
        aarch64)
            build_environment+=("CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld" "CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS=-C linker-flavor=ld.lld" "CC_aarch64_unknown_linux_musl=$project_root/scripts/release-zig-cc.sh" "AR_aarch64_unknown_linux_musl=$project_root/scripts/release-zig-ar.sh")
            ;;
        esac
    fi
    if [[ $platform == windows && $(host_platform) == linux ]]; then
        (cd -- "$project_root" && env "${build_environment[@]}" "$python_command" scripts/windows_cross.py build -- cargo build --release --locked --bin herdr --target "$rust_target")
    elif [[ $platform == macos && $(host_platform) == linux ]]; then
        (cd -- "$project_root" && env "${build_environment[@]}" "$python_command" scripts/release_macos.py build --target "$rust_target" -- cargo build --release --locked --bin herdr --target "$rust_target")
    else
        (cd -- "$project_root" && env "${build_environment[@]}" cargo build --release --locked --bin herdr --target "$rust_target")
    fi
}

verify_linux_binary() {
    local binary=$1 expected_machine
    case $architecture in
    x86_64) expected_machine='Advanced Micro Devices X86-64' ;;
    aarch64) expected_machine='AArch64' ;;
    esac
    LC_ALL=C readelf -h "$binary" >"$work_dir/elf-header.txt"
    grep -F "$expected_machine" "$work_dir/elf-header.txt" >/dev/null || die 'ELF machine does not match the requested target'
    LC_ALL=C readelf -l "$binary" >"$work_dir/elf-program-headers.txt"
    if grep -Eq '(^|[[:space:]])INTERP([[:space:]]|$)' "$work_dir/elf-program-headers.txt"; then
        die 'Linux binary has a dynamic interpreter; expected a static musl binary'
    fi
    LC_ALL=C readelf -d "$binary" >"$work_dir/elf-dynamic.txt"
    if grep -F '(NEEDED)' "$work_dir/elf-dynamic.txt" >/dev/null; then
        die 'Linux binary has dynamic library dependencies'
    fi
}

verify_macos_binary() {
    local binary=$1 macho_arch=$architecture
    if [[ $(host_platform) == linux ]]; then
        "$python_command" "$project_root/scripts/release_macos.py" verify --target "$rust_target" "$binary"
        return
    fi
    [[ $macho_arch != aarch64 ]] || macho_arch=arm64
    lipo -verify_arch "$macho_arch" "$binary" || die 'Mach-O architecture does not match the requested target'
    otool -L "$binary" >"$work_dir/macho-libraries.txt"
    awk 'NR > 1 && $1 !~ /^\/usr\/lib\// && $1 !~ /^\/System\/Library\// { bad = 1; print > "/dev/stderr" } END { exit bad }' "$work_dir/macho-libraries.txt" || die 'macOS binary links a non-system dynamic library'
}

build_package() {
    local binary="$project_root/target/$rust_target/release/herdr"
    local stage="$work_dir/stage"
    if [[ $platform == windows ]]; then
        binary+='.exe'
    fi
    [[ -f $binary ]] || die "built executable missing: $binary"
    archive_name="herdr-${build_version}-${target}"
    if [[ $platform == windows ]]; then
        if [[ -z $conpty_package ]]; then
            conpty_package="$project_root/target/conpty/Microsoft.Windows.Console.ConPTY.nupkg"
        fi
        "$python_command" "$project_root/scripts/package_windows_conpty.py" stage --architecture x86_64 --package "$conpty_package" --herdr-exe "$binary" --output-dir "$stage"
        archive_name+='.zip'
        "$python_command" "$project_root/scripts/package_windows_conpty.py" archive --architecture x86_64 --stage-dir "$stage" --output "$work_dir/$archive_name"
    else
        mkdir -- "$stage" "$stage/THIRD-PARTY-NOTICES"
        cp -p -- "$binary" "$stage/herdr"
        if [[ $platform == linux ]]; then
            verify_linux_binary "$stage/herdr"
        else
            verify_macos_binary "$stage/herdr"
        fi
        archive_name+='.tar.gz'
    fi
    cp -- "$project_root/LICENSE" "$stage/LICENSE"
    cp -- "$project_root/vendor/libghostty-vt/LICENSE" "$stage/THIRD-PARTY-NOTICES/libghostty-vt-LICENSE.txt"
    cp -- "$project_root/vendor/portable-pty/LICENSE.md" "$stage/THIRD-PARTY-NOTICES/portable-pty-LICENSE.md"
    "$python_command" "$project_root/scripts/release_licenses.py" \
        --target "$rust_target" --output-dir "$stage/THIRD-PARTY-NOTICES/herdr-dependencies" \
        --rustc "$rustc_command" --zig "$zig_command"
    if [[ $platform == windows ]]; then
        "$python_command" - "$work_dir/$archive_name" "$stage" <<'PY'
from pathlib import Path
import sys
import zipfile

stage = Path(sys.argv[2])
added = [stage / "LICENSE", stage / "THIRD-PARTY-NOTICES/libghostty-vt-LICENSE.txt",
         stage / "THIRD-PARTY-NOTICES/portable-pty-LICENSE.md"]
added.extend(path for path in (stage / "THIRD-PARTY-NOTICES/herdr-dependencies").rglob("*") if path.is_file())
with zipfile.ZipFile(sys.argv[1], "a", compression=zipfile.ZIP_DEFLATED) as archive:
    for path in sorted(added):
        archive.write(path, path.relative_to(stage).as_posix())
PY
    else
        tar -czf "$work_dir/$archive_name" -C "$stage" herdr LICENSE THIRD-PARTY-NOTICES
    fi
    (cd -- "$work_dir" && "${checksum_command[@]}" "$archive_name" >"$archive_name.sha256")
}

verify_package() {
    local extracted="$work_dir/extracted" executable=herdr actual_version
    (cd -- "$work_dir" && "${checksum_command[@]}" -c "$archive_name.sha256")
    mkdir -- "$extracted"
    if [[ $platform == windows ]]; then
        "$python_command" -m zipfile -t "$work_dir/$archive_name"
        "$python_command" -m zipfile -e "$work_dir/$archive_name" "$extracted"
        executable=herdr.exe
        [[ -f $extracted/LICENSE && -f $extracted/THIRD-PARTY-NOTICES/libghostty-vt-LICENSE.txt && -f $extracted/THIRD-PARTY-NOTICES/portable-pty-LICENSE.md && -f $extracted/THIRD-PARTY-NOTICES/herdr-dependencies/inventory.json ]] || die 'Windows archive lacks required licenses'
        mv -- "$extracted/LICENSE" "$work_dir/extracted-license"
        mv -- "$extracted/THIRD-PARTY-NOTICES/libghostty-vt-LICENSE.txt" "$work_dir/extracted-libghostty-license"
        mv -- "$extracted/THIRD-PARTY-NOTICES/portable-pty-LICENSE.md" "$work_dir/extracted-portable-pty-license"
        mv -- "$extracted/THIRD-PARTY-NOTICES/herdr-dependencies" "$work_dir/extracted-herdr-dependencies"
        "$python_command" - "$project_root" "$extracted" <<'PY'
from pathlib import Path
import sys

sys.path.insert(0, str(Path(sys.argv[1]) / "scripts"))
from package_windows_conpty import DEFAULT_METADATA, pe_machine, validate_stage

stage = Path(sys.argv[2])
validate_stage(DEFAULT_METADATA, "x86_64", stage)
if pe_machine((stage / "herdr.exe").read_bytes()) != 0x8664:
    raise SystemExit("Windows executable is not x86_64")
PY
        mv -- "$work_dir/extracted-license" "$extracted/LICENSE"
        mv -- "$work_dir/extracted-libghostty-license" "$extracted/THIRD-PARTY-NOTICES/libghostty-vt-LICENSE.txt"
        mv -- "$work_dir/extracted-portable-pty-license" "$extracted/THIRD-PARTY-NOTICES/portable-pty-LICENSE.md"
        mv -- "$work_dir/extracted-herdr-dependencies" "$extracted/THIRD-PARTY-NOTICES/herdr-dependencies"
    else
        tar -tzf "$work_dir/$archive_name" >/dev/null
        tar -xzf "$work_dir/$archive_name" -C "$extracted"
    fi
    [[ -f $extracted/$executable && -f $extracted/LICENSE && -f $extracted/THIRD-PARTY-NOTICES/libghostty-vt-LICENSE.txt && -f $extracted/THIRD-PARTY-NOTICES/portable-pty-LICENSE.md && -f $extracted/THIRD-PARTY-NOTICES/herdr-dependencies/inventory.json ]] || die 'archive lacks executable or required licenses'
    if [[ $platform == "$(host_platform)" && $architecture == "$(host_architecture)" ]]; then
        actual_version=$("$extracted/$executable" --version)
        actual_version=${actual_version//$'\r'/}
        [[ $actual_version == "herdr $build_version" ]] || die "packaged executable reports an unexpected version: $actual_version"
        smoke_result=passed
    else
        smoke_result=not-run-foreign-target
    fi
}

write_draft_changes() {
    local current_tag current_tags previous_tag
    # The empty pattern matches nothing and keeps the array safe under Bash 3.2's nounset.
    local -a describe_excludes=(--exclude=)

    current_tags=$(git -C "$project_root" tag --points-at "$source_commit") || die 'cannot inspect tags at the source commit'
    while IFS= read -r current_tag; do
        [[ -z $current_tag ]] || describe_excludes+=("--exclude=$current_tag")
    done <<<"$current_tags"

    printf '**TODO:** Review the Git history and write verified changes and compatibility notes before publishing.\n\n'
    printf '## Draft source history\n\n'
    if previous_tag=$(git -C "$project_root" describe --tags --abbrev=0 "${describe_excludes[@]}" --match 'v*-fork.*' "$source_commit" 2>/dev/null) ||
        previous_tag=$(git -C "$project_root" describe --tags --abbrev=0 "${describe_excludes[@]}" "$source_commit" 2>/dev/null); then
        printf "Changes since local tag \`%s\` (up to 100 commits; review before publishing):\n\n" "$previous_tag"
        git -C "$project_root" log --format='- %h %s' --max-count=100 "refs/tags/$previous_tag..$source_commit" --
    else
        printf 'No earlier local tag could be selected; recent commits (up to 20; review before publishing):\n\n'
        git -C "$project_root" log --format='- %h %s' --max-count=20 "$source_commit" --
    fi
    printf '\n'
}

write_metadata() {
    local checksum rustc_version zig_version
    IFS=' ' read -r checksum _ <"$work_dir/$archive_name.sha256"
    rustc_version=$(cd -- "$project_root" && "$rustc_command" --version)
    zig_version=$(cd -- "$project_root" && "$zig_command" version)
    {
        printf 'upstream_version=%s\nbuild_version=%s\nsource_commit=%s\n' "$base_version" "$build_version" "$source_commit"
        printf 'target=%s\nrust_target=%s\nlinkage=%s\n' "$target" "$rust_target" "$linkage"
        printf 'rustc=%s\nzig=%s\n' "$rustc_version" "$zig_version"
        printf 'archive=%s\nsha256=%s\npackaged_version_smoke_test=%s\n' "$archive_name" "$checksum" "$smoke_result"
    } >"$work_dir/release-metadata.txt"
    {
        printf '# Herdr fork %s\n\n' "$build_version"
        if [[ -n $notes_file ]]; then
            cat "$notes_file"
            printf '\n\n'
        else
            write_draft_changes
        fi
        printf 'Upstream version: %s  \nSource commit: %s  \nTarget: %s\n\n' "$base_version" "$source_commit" "$target"
        printf 'Archive: %s  \nSHA-256: %s\n\n' "$archive_name" "$checksum"
        printf 'Verify the checksum, extract the archive, and run the executable. '
        printf 'This fork is updated by building it or downloading a newer fork release.\n'
        if [[ $smoke_result != passed ]]; then
            printf '\nThe packaged executable was not run on its target architecture; test it there before publishing.\n'
        fi
    } >"$work_dir/release-notes.md"
}

publish_local_files() {
    local parent="$project_root/dist/$build_version"
    [[ ! -L $project_root/dist && ! -L $parent ]] || die 'release output parents must not be symlinks'
    mkdir -p -- "$parent"
    mkdir -- "$output_dir" || die "cannot create output directory: $(display_output_dir)"
    output_created=true
    cp -- "$work_dir/$archive_name" "$work_dir/$archive_name.sha256" "$work_dir/release-metadata.txt" "$work_dir/release-notes.md" "$output_dir/"
    (cd -- "$output_dir" && "${checksum_command[@]}" -c "$archive_name.sha256")
    output_created=false
}

print_release_info() {
    local shown_dir suggested_tag
    shown_dir=$(display_output_dir)
    suggested_tag="v$build_version"

    printf '\nRelease files created locally\n'
    printf 'Source commit: %s\nSuggested tag: %s (not created by this script; availability not checked)\n' \
        "$source_commit" "$suggested_tag"
    printf 'Target: %s\nRelease title: Herdr fork %s\nPackaged version smoke test: %s\n' \
        "$target" "$build_version" "$smoke_result"
    printf 'Upload: %s\nUpload: %s\n' "$shown_dir/$archive_name" "$shown_dir/$archive_name.sha256"
    printf 'Metadata: %s\nDescription: %s\n\n' "$shown_dir/release-metadata.txt" "$shown_dir/release-notes.md"
    printf '%s\n\n' 'Source files to commit: none (the source checkout was already clean and committed).'
    printf '%s\n' 'Release description (review and complete before publishing):'
    cat -- "$output_dir/release-notes.md"

    printf '\n%s\n' 'Manual next steps:'
    printf '%s\n' '  1. Review the release description; replace any TODO with verified changes.'
    if [[ $smoke_result != passed ]]; then
        printf '%s\n' '     Run the packaged executable on its target before publishing.'
    fi
    printf '%s\n' '  2. Build other desired targets separately and verify that their source commits and versions match.'
    printf '%s\n' '  3. Confirm the intended fork remote, then check that the suggested tag and release do not already exist.'
    printf '     git tag -l %q\n' "$suggested_tag"
    printf '     git ls-remote --tags origin %q\n' "refs/tags/$suggested_tag"
    printf '%s\n' '     Resolve any remote lookup failure before deciding the tag is absent.'
    printf '%s\n' '     If they are absent, create the tag at the source commit:'
    printf '     git tag -a %q %q -m %q\n' "$suggested_tag" "$source_commit" "Herdr fork $build_version"
    printf '%s\n' '  4. Push the branch containing the source commit and the tag to the fork; for origin:'
    printf '     git push origin %q\n' "refs/tags/$suggested_tag"
    printf '%s\n' '  5. Create the release, combine the reviewed target descriptions, and upload each archive and checksum.'
    printf '%s\n' '     Metadata is optional; rename it per target or combine it to avoid duplicate asset names.'
    printf '%s\n' '     dist files are ignored generated assets; upload them rather than committing them to Git.'
    printf '%s\n' '  6. Download the uploaded assets and verify their checksums and target smoke tests.'
}

main() {
    parse_args "$@"
    project_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)
    work_dir=$(mktemp -d "${TMPDIR:-/tmp}/herdr-release.XXXXXXXXXX")
    trap cleanup EXIT
    select_target
    check_tools
    read_source_identity
    printf 'Building %s for %s from %s\n' "$build_version" "$target" "$source_commit"
    build_release
    check_source_state
    build_package
    verify_package
    check_source_state
    write_metadata
    publish_local_files
    print_release_info
}

main "$@"
