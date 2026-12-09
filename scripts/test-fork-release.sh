#!/usr/bin/env bash
set -Eeuo pipefail

work_dir=

cleanup() {
    if [[ -n $work_dir && -d $work_dir ]]; then
        rm -rf -- "$work_dir"
    fi
}

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}

expect_failure() {
    local expected=$1
    shift
    if "$@" >"$work_dir/output.txt" 2>&1; then
        fail "command unexpectedly succeeded: $*"
    fi
    grep -F -- "$expected" "$work_dir/output.txt" >/dev/null || {
        cat "$work_dir/output.txt" >&2
        fail "missing error: $expected"
    }
    if grep -F 'Release files created locally' "$work_dir/output.txt" >/dev/null; then
        fail 'a failed release reported successful release files'
    fi
}

write_license_fixture() {
    cat >"$1/scripts/release_licenses.py" <<'PY'
import argparse
from pathlib import Path

parser = argparse.ArgumentParser()
for option in ("target", "output-dir", "rustc", "zig"):
    parser.add_argument("--" + option, required=True)
args = parser.parse_args()
output = Path(args.output_dir)
output.mkdir()
(output / "inventory.json").write_text('{"fixture": true}\n', encoding="utf-8")
PY
}

test_real_rust() {
    local project_root=$1 real_rustc=$2 real_cargo=$3 real_zig=$4 host_arch=$5 original_path=$6
    local real_root="$work_dir/real-repo" real_bin="$work_dir/real-bin" target triple target_libdir
    local archive output_dir actual_version

    if [[ ! -x $real_rustc || ! -x $real_cargo ]]; then
        printf '%s\n' 'SKIP: real Rust release checks (cargo or rustc unavailable).'
        return 0
    fi
    mkdir -p "$real_root/src" "$real_root/scripts" "$real_root/vendor/libghostty-vt" "$real_root/vendor/portable-pty" "$real_bin"
    cp "$project_root/release.sh" "$project_root/LICENSE" "$project_root/rust-toolchain.toml" "$real_root/"
    cp "$project_root/scripts/release-zig-cc.sh" "$project_root/scripts/release-zig-ar.sh" "$real_root/scripts/"
    write_license_fixture "$real_root"
    cp "$project_root/vendor/libghostty-vt/LICENSE" "$real_root/vendor/libghostty-vt/"
    cp "$project_root/vendor/portable-pty/LICENSE.md" "$real_root/vendor/portable-pty/"
    cp "$work_dir/bin/git" "$real_bin/git"
    ln -s "$real_rustc" "$real_bin/rustc"
    ln -s "$real_cargo" "$real_bin/cargo"
    ln -s "$real_zig" "$real_bin/zig"
    cat >"$real_root/Cargo.toml" <<'TOML'
[package]
name = "herdr"
version = "0.9.5"
edition = "2021"
TOML
    cat >"$real_root/native.c" <<'C'
int fixture_answer(void) { return 42; }
C
    cat >"$real_root/build.rs" <<'RUST'
use std::env;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    let target = env::var("TARGET").expect("TARGET").replace('-', "_");
    let compiler = env::var(format!("CC_{target}")).expect("target C compiler");
    let archiver = env::var(format!("AR_{target}")).expect("target archiver");
    let output = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let object = output.join("native.o");
    let archive = output.join("libfixture.a");
    assert!(Command::new(compiler)
        .args(["-c", "native.c", "-o"])
        .arg(&object)
        .status()
        .expect("compile native fixture")
        .success());
    assert!(Command::new(archiver)
        .arg("crs")
        .arg(&archive)
        .arg(&object)
        .status()
        .expect("archive native fixture")
        .success());
    println!("cargo:rerun-if-changed=native.c");
    println!("cargo:rustc-link-search=native={}", output.display());
    println!("cargo:rustc-link-lib=static=fixture");
}
RUST
    cat >"$real_root/src/main.rs" <<'RUST'
extern "C" {
    fn fixture_answer() -> i32;
}

fn main() {
    assert_eq!(unsafe { fixture_answer() }, 42);
    println!(
        "herdr {}-{}.{}",
        env!("CARGO_PKG_VERSION"),
        env!("HERDR_BUILD_CHANNEL"),
        env!("HERDR_BUILD_ID"),
    );
}
RUST
    export PATH="$real_bin:$original_path"
    export TEST_RELEASE_REPO="$real_root"
    export RUSTC="$real_rustc"
    export ZIG="$real_zig"
    unset RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
    (cd "$real_root" && "$real_cargo" generate-lockfile --offline)
    for target in linux-x86_64 linux-aarch64; do
        case $target in
        linux-x86_64) triple=x86_64-unknown-linux-musl ;;
        linux-aarch64) triple=aarch64-unknown-linux-musl ;;
        esac
        target_libdir=$("$real_rustc" --print target-libdir --target "$triple")
        if ! compgen -G "$target_libdir/libstd-*.rlib" >/dev/null; then
            printf 'SKIP: real Rust %s target is not installed.\n' "$triple"
            continue
        fi
        "$real_root/release.sh" --target "$target" >"$work_dir/real-$target-output.txt"
        output_dir="$real_root/dist/0.9.5-fork.0123456789ab/$target"
        archive="$output_dir/herdr-0.9.5-fork.0123456789ab-$target.tar.gz"
        if [[ $target == "linux-$host_arch" ]]; then
            grep -Fx 'packaged_version_smoke_test=passed' "$output_dir/release-metadata.txt" >/dev/null || fail 'real native Rust smoke test did not pass'
            printf 'PASS: real Rust %s release and native version smoke test.\n' "$target"
        elif [[ $target == linux-aarch64 ]] && command -v qemu-aarch64 >/dev/null 2>&1; then
            mkdir "$work_dir/real-extracted"
            tar -xzf "$archive" -C "$work_dir/real-extracted"
            actual_version=$(qemu-aarch64 "$work_dir/real-extracted/herdr" --version)
            [[ $actual_version == 'herdr 0.9.5-fork.0123456789ab' ]] || fail 'qemu Rust smoke test reported an unexpected version'
            printf 'PASS: real Rust %s release and qemu version smoke test.\n' "$target"
        else
            printf 'PASS: real Rust %s release; foreign execution unavailable.\n' "$target"
        fi
    done
}

test_real_git_history() {
    local fixture_root=$1 native_target=$2 original_path=$3 real_git=$4
    local history_root="$work_dir/history-repo" history_bin="$work_dir/history-bin"
    local history_template="$work_dir/history-template" executable
    local -a history_git=("$real_git" -C "$history_root")

    mkdir -p "$history_root/scripts" "$history_root/vendor/libghostty-vt" \
        "$history_root/vendor/portable-pty" "$history_bin" "$history_template"
    cp "$fixture_root/release.sh" "$fixture_root/LICENSE" "$fixture_root/Cargo.toml" \
        "$fixture_root/rust-toolchain.toml" "$history_root/"
    cp "$fixture_root/scripts/release-zig-cc.sh" "$fixture_root/scripts/release-zig-ar.sh" \
        "$fixture_root/scripts/release_licenses.py" "$history_root/scripts/"
    cp "$fixture_root/vendor/libghostty-vt/LICENSE" "$history_root/vendor/libghostty-vt/"
    cp "$fixture_root/vendor/portable-pty/LICENSE.md" "$history_root/vendor/portable-pty/"
    printf '%s\n' '/target/' '/dist/' '/fixture.c' >"$history_root/.gitignore"
    ln -s "$real_git" "$history_bin/git"
    for executable in cargo rustc zig; do
        ln -s "$work_dir/bin/$executable" "$history_bin/$executable"
    done

    "${history_git[@]}" init -q --template="$history_template"
    "${history_git[@]}" config --local user.name 'Release fixture'
    "${history_git[@]}" config --local user.email 'release-fixture@example.invalid'
    "${history_git[@]}" config --local commit.gpgsign false
    "${history_git[@]}" config --local core.hooksPath "$history_template"
    "${history_git[@]}" add --all
    "${history_git[@]}" commit -q -m 'fixture base'
    "${history_git[@]}" branch -m fixture-primary
    "${history_git[@]}" checkout -q -b fixture-second
    printf '%s\n' second >"$history_root/second-parent.txt"
    "${history_git[@]}" add second-parent.txt
    "${history_git[@]}" commit -q -m 'fixture second-parent change'
    "${history_git[@]}" tag v0.9.4-fork.previous
    "${history_git[@]}" checkout -q fixture-primary
    printf '%s\n' first >"$history_root/first-parent.txt"
    "${history_git[@]}" add first-parent.txt
    "${history_git[@]}" commit -q -m 'fixture first-parent change'
    "${history_git[@]}" merge -q --no-ff fixture-second -m 'fixture merge'
    "${history_git[@]}" tag -a v0.9.5-fork.current -m 'current annotated tag'
    "${history_git[@]}" tag v0.9.5

    export PATH="$history_bin:$original_path"
    export TEST_RELEASE_REPO="$history_root"
    "$history_root/release.sh" --target "$native_target" >"$work_dir/history-merge-output.txt"
    grep -F "Changes since local tag \`v0.9.4-fork.previous\`" "$work_dir/history-merge-output.txt" >/dev/null ||
        fail 'draft notes missed the fork tag on the merge second parent'
    grep -F 'fixture first-parent change' "$work_dir/history-merge-output.txt" >/dev/null ||
        fail 'draft notes selected an empty range at the tagged source commit'

    "${history_git[@]}" checkout -q --orphan fixture-orphan
    "${history_git[@]}" commit -q -m 'fixture root release'
    "${history_git[@]}" tag -a v0.10.0-fork.root -m 'current root annotated tag'
    "${history_git[@]}" tag v0.10.0
    "$history_root/release.sh" --target "$native_target" >"$work_dir/history-root-output.txt"
    grep -F 'No earlier local tag could be selected' "$work_dir/history-root-output.txt" >/dev/null ||
        fail 'draft notes selected a tag pointing at the root source commit'
    grep -F 'fixture root release' "$work_dir/history-root-output.txt" >/dev/null ||
        fail 'draft notes omitted the root commit after excluding its own tags'
    printf '%s\n' 'PASS: real Git merge and tagged-root release history.'
}

main() {
    local project_root real_zig real_rustc real_cargo real_git original_path host_arch native_target foreign_target output_dir
    local archive display_root display_dir fixture_root notes_file secret='argument-not-for-log'

    project_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
    real_zig=${TEST_ZIG:-${ZIG:-$(command -v zig || :)}}
    real_rustc=${TEST_RUSTC:-${RUSTC:-$(command -v rustc || :)}}
    real_cargo=${TEST_CARGO:-$(command -v cargo || :)}
    real_git=$(command -v git)
    original_path=$PATH
    [[ -x $real_zig ]] || fail 'set TEST_ZIG to Zig 0.16.0'
    [[ $("$real_zig" version) == 0.16.0 ]] || fail 'the test requires Zig 0.16.0'
    command -v readelf >/dev/null 2>&1 || fail 'readelf is required'
    command -v cc >/dev/null 2>&1 || fail 'cc is required'
    case $(uname -m) in
    x86_64) host_arch=x86_64 foreign_target=linux-aarch64 ;;
    aarch64) host_arch=aarch64 foreign_target=linux-x86_64 ;;
    *) fail 'the fixture supports x86_64 and aarch64 Linux hosts' ;;
    esac
    [[ $(uname -s) == Linux ]] || fail 'the fixture requires Linux'
    native_target="linux-$host_arch"
    work_dir=$(mktemp -d "${TMPDIR:-/tmp}/herdr-release-test.XXXXXXXXXX")
    trap cleanup EXIT
    fixture_root="$work_dir/repo"
    mkdir -p "$fixture_root/scripts" "$fixture_root/vendor/libghostty-vt" "$fixture_root/vendor/portable-pty" "$work_dir/bin" "$work_dir/rustlib" "$work_dir/custom tools"
    cp "$project_root/release.sh" "$project_root/hako" "$project_root/LICENSE" "$project_root/rust-toolchain.toml" "$fixture_root/"
    cp "$project_root/scripts/release-zig-cc.sh" "$project_root/scripts/release-zig-ar.sh" "$fixture_root/scripts/"
    write_license_fixture "$fixture_root"
    cp "$project_root/vendor/libghostty-vt/LICENSE" "$fixture_root/vendor/libghostty-vt/"
    cp "$project_root/vendor/portable-pty/LICENSE.md" "$fixture_root/vendor/portable-pty/"
    printf '[package]\nname = "herdr"\nversion = "0.9.5"\n' >"$fixture_root/Cargo.toml"
    : >"$work_dir/rustlib/libstd-fixture.rlib"
    unset RUSTC ZIG RUSTFLAGS CARGO_ENCODED_RUSTFLAGS
    export TEST_RELEASE_REPO="$fixture_root"
    export TEST_RELEASE_LIBDIR="$work_dir/rustlib"
    export TEST_RELEASE_COMMIT=0123456789abcdef0123456789abcdef01234567
    export TEST_RELEASE_HOST_ARCH=$host_arch
    export TEST_PATH_RUSTC="$work_dir/bin/rustc"
    export TEST_REAL_ZIG="$real_zig"
    export TEST_GIT_CALLS="$work_dir/git-calls.txt"
    export ZIG_GLOBAL_CACHE_DIR="$work_dir/zig-cache"

    cat >"$work_dir/bin/git" <<'GIT'
#!/usr/bin/env bash
set -eu
printf '%s\n' "$*" >>"$TEST_GIT_CALLS"
[[ $1 == -C && $2 == "$TEST_RELEASE_REPO" ]] || exit 1
shift 2
case "$*" in
'rev-parse --show-toplevel') printf '%s\n' "$TEST_RELEASE_REPO" ;;
'rev-parse --verify HEAD^{commit}') printf '%s\n' "$TEST_RELEASE_COMMIT" ;;
'status --porcelain=v1 --untracked-files=all') [[ ${TEST_DIRTY:-0} == 0 ]] || printf '?? user-file\n' ;;
"tag --points-at $TEST_RELEASE_COMMIT") ;;
"describe --tags --abbrev=0 --exclude= --match v*-fork.* $TEST_RELEASE_COMMIT")
    [[ -n ${TEST_PREVIOUS_FORK_TAG:-} ]] || exit 128
    printf '%s\n' "$TEST_PREVIOUS_FORK_TAG"
    ;;
"describe --tags --abbrev=0 --exclude= $TEST_RELEASE_COMMIT")
    [[ -n ${TEST_PREVIOUS_TAG:-} ]] || exit 128
    printf '%s\n' "$TEST_PREVIOUS_TAG"
    ;;
"log --format=- %h %s --max-count=100 refs/tags/"*"..$TEST_RELEASE_COMMIT --")
    previous_tag=${TEST_PREVIOUS_FORK_TAG:-${TEST_PREVIOUS_TAG:-}}
    [[ -n $previous_tag && $* == "log --format=- %h %s --max-count=100 refs/tags/$previous_tag..$TEST_RELEASE_COMMIT --" ]] || exit 1
    printf -- '- feed123 %s\n' "${TEST_HISTORY_SUBJECT:-fixture source history}"
    ;;
"log --format=- %h %s --max-count=20 $TEST_RELEASE_COMMIT --")
    printf -- '- feed123 %s\n' "${TEST_HISTORY_SUBJECT:-fixture source history}"
    ;;
*) printf 'unexpected git arguments\n' >&2; exit 1 ;;
esac
GIT
    cat >"$work_dir/bin/rustc" <<'RUSTC'
#!/usr/bin/env bash
set -eu
[[ ${TEST_REJECT_PATH_RUSTC:-0} == 0 || $0 != "$TEST_PATH_RUSTC" ]] || exit 1
case ${1:-} in
--print) printf '%s\n' "$TEST_RELEASE_LIBDIR" ;;
--version) printf 'rustc 1.96.1 (%s fixture)\n' "${TEST_RUSTC_LABEL:-path}" ;;
*) exit 1 ;;
esac
RUSTC
    cat >"$work_dir/bin/zig" <<'ZIG'
#!/usr/bin/env bash
set -eu
[[ ${TEST_REJECT_PATH_ZIG:-0} == 0 ]] || exit 1
exec "$TEST_REAL_ZIG" "$@"
ZIG
    cat >"$work_dir/bin/cargo" <<'CARGO'
#!/usr/bin/env bash
set -eu
[[ $HERDR_BUILD_CHANNEL == fork && ${#HERDR_BUILD_ID} == 12 && $CARGO_TARGET_DIR == target ]] || exit 1
target=${!#}
case $target in
x86_64-unknown-linux-musl)
    [[ $CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER == rust-lld && $CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS == '-C linker-flavor=ld.lld' ]] || exit 1
    zig_target=x86_64-linux-musl
    ;;
aarch64-unknown-linux-musl)
    [[ $CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER == rust-lld && $CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS == '-C linker-flavor=ld.lld' ]] || exit 1
    zig_target=aarch64-linux-musl
    ;;
aarch64-apple-darwin) zig_target="$TEST_RELEASE_HOST_ARCH-linux-musl" ;;
*) exit 1 ;;
esac
mkdir -p "target/$target/release"
version="0.9.5-$HERDR_BUILD_CHANNEL.$HERDR_BUILD_ID"
[[ ${TEST_BAD_VERSION:-0} == 0 ]] || version=wrong-version
cat >"$TEST_RELEASE_REPO/fixture.c" <<C
#include <stdio.h>
int main(void) { puts("herdr $version"); return 0; }
C
if [[ ${TEST_DYNAMIC:-0} == 1 ]]; then
    cc "$TEST_RELEASE_REPO/fixture.c" -o "target/$target/release/herdr"
else
    "${ZIG:-zig}" cc -target "$zig_target" -static "$TEST_RELEASE_REPO/fixture.c" -o "target/$target/release/herdr"
fi
CARGO
    chmod +x "$work_dir/bin/git" "$work_dir/bin/rustc" "$work_dir/bin/zig" "$work_dir/bin/cargo"
    cp "$work_dir/bin/rustc" "$work_dir/custom tools/rustc"
    ln -s "$real_zig" "$work_dir/custom tools/zig"
    export PATH="$work_dir/bin:$PATH"

    TEST_DIRTY=1 expect_failure 'working tree must be clean' "$fixture_root/release.sh" --target "$native_target"
    RUSTC=tools/rustc expect_failure 'RUSTC must be an absolute path' "$fixture_root/release.sh" --target "$native_target"
    ZIG='tools\zig' expect_failure 'ZIG must be an absolute path' "$fixture_root/release.sh" --target "$native_target"
    RUSTC='C:rustc.exe' expect_failure 'RUSTC must be an absolute path' "$fixture_root/release.sh" --target "$native_target"
    notes_file="$work_dir/verified notes.md"
    printf '%s\n' 'Verified release change for the fixture.' >"$notes_file"
    display_root="$work_dir/host checkout's project"
    HERDR_RELEASE_DISPLAY_ROOT="$display_root" \
        "$fixture_root/release.sh" --target "$native_target" --notes "$notes_file" >"$work_dir/native-output.txt"
    output_dir="$fixture_root/dist/0.9.5-fork.0123456789ab/$native_target"
    display_dir="$display_root/dist/0.9.5-fork.0123456789ab/$native_target"
    archive="herdr-0.9.5-fork.0123456789ab-$native_target.tar.gz"
    [[ -f $output_dir/$archive && -f $output_dir/release-notes.md ]] || fail 'release artifacts are missing'
    grep -F 'Release files created locally' "$work_dir/native-output.txt" >/dev/null || fail 'successful release summary is missing'
    grep -Fx "Source commit: $TEST_RELEASE_COMMIT" "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted the full source commit'
    grep -Fx 'Suggested tag: v0.9.5-fork.0123456789ab (not created by this script; availability not checked)' "$work_dir/native-output.txt" >/dev/null || fail 'release summary misreported the suggested tag'
    grep -Fx "Target: $native_target" "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted the target'
    grep -Fx "Upload: $display_dir/$archive" "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted the host archive upload path'
    grep -Fx "Upload: $display_dir/$archive.sha256" "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted the host checksum upload path'
    grep -Fx "Metadata: $display_dir/release-metadata.txt" "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted the host metadata path'
    grep -Fx "Description: $display_dir/release-notes.md" "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted the host notes path'
    grep -F 'Verified release change for the fixture.' "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted the supplied notes content'
    grep -F 'Source files to commit: none' "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted the source commit guidance'
    grep -F "git tag -a v0.9.5-fork.0123456789ab $TEST_RELEASE_COMMIT" "$work_dir/native-output.txt" >/dev/null || fail 'suggested tag command is not bound to the built commit'
    grep -Fi 'push' "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted manual push guidance'
    grep -Fi 'upload' "$work_dir/native-output.txt" >/dev/null || fail 'release summary omitted manual upload guidance'
    if grep -F 'TODO:' "$work_dir/native-output.txt" >/dev/null; then
        fail 'verified supplied notes were replaced by a TODO'
    fi
    if grep -E ' (describe|log) | tag --points-at ' "$TEST_GIT_CALLS" >/dev/null; then
        fail 'release with custom notes unexpectedly queried source history'
    fi
    if grep -F "$fixture_root/dist/" "$work_dir/native-output.txt" >/dev/null; then
        fail 'release summary exposed the container output path instead of the host path'
    fi
    (cd "$output_dir" && sha256sum -c "$archive.sha256")
    tar -tzf "$output_dir/$archive" >"$work_dir/contents.txt"
    grep -Fx 'herdr' "$work_dir/contents.txt" >/dev/null || fail 'archive is missing its executable'
    grep -Fx 'LICENSE' "$work_dir/contents.txt" >/dev/null || fail 'archive is missing its license'
    grep -Fx 'THIRD-PARTY-NOTICES/libghostty-vt-LICENSE.txt' "$work_dir/contents.txt" >/dev/null || fail 'archive is missing the libghostty license'
    grep -Fx 'THIRD-PARTY-NOTICES/portable-pty-LICENSE.md' "$work_dir/contents.txt" >/dev/null || fail 'archive is missing the portable-pty license'
    grep -Fx 'THIRD-PARTY-NOTICES/herdr-dependencies/inventory.json' "$work_dir/contents.txt" >/dev/null || fail 'archive is missing the dependency inventory'
    grep -Fx 'packaged_version_smoke_test=passed' "$output_dir/release-metadata.txt" >/dev/null || fail 'native version test was not recorded'
    expect_failure 'output directory already exists' "$fixture_root/release.sh" --target "$native_target"
    HERDR_RELEASE_DISPLAY_ROOT="$work_dir/host checkout" \
        expect_failure "$work_dir/host checkout/dist/0.9.5-fork.0123456789ab/$native_target" \
        "$fixture_root/release.sh" --target "$native_target"

    TEST_RELEASE_COMMIT=1111111111111111111111111111111111111111 TEST_BAD_VERSION=1 \
        expect_failure 'unexpected version' "$fixture_root/release.sh" --target "$native_target"
    TEST_RELEASE_COMMIT=2222222222222222222222222222222222222222 TEST_DYNAMIC=1 \
        expect_failure 'dynamic interpreter' "$fixture_root/release.sh" --target "$native_target"

    TEST_RELEASE_COMMIT=3333333333333333333333333333333333333333 \
        TEST_PREVIOUS_FORK_TAG=v0.9.4-fork.previous TEST_PREVIOUS_TAG=v0.9.5 \
        TEST_HISTORY_SUBJECT='fork-tag source change' \
        TEST_REJECT_PATH_RUSTC=1 TEST_REJECT_PATH_ZIG=1 TEST_RUSTC_LABEL=custom \
        RUSTC="$work_dir/custom tools/rustc" ZIG="$work_dir/custom tools/zig" \
        "$fixture_root/release.sh" --target "$native_target" >"$work_dir/custom-tools-output.txt"
    grep -Fx 'rustc=rustc 1.96.1 (custom fixture)' \
        "$fixture_root/dist/0.9.5-fork.333333333333/$native_target/release-metadata.txt" >/dev/null ||
        fail 'release metadata did not record the custom Rust compiler'
    grep -F "Changes since local tag \`v0.9.4-fork.previous\`" "$work_dir/custom-tools-output.txt" >/dev/null || fail 'draft notes did not prefer the previous fork tag'
    grep -F -- '- feed123 fork-tag source change' "$work_dir/custom-tools-output.txt" >/dev/null || fail 'draft notes omitted commits after the fork tag'
    if grep -F 'describe --tags --abbrev=0 --exclude= 3333333333333333333333333333333333333333' "$TEST_GIT_CALLS" >/dev/null; then
        fail 'a previous fork tag unnecessarily fell back to another tag'
    fi

    TEST_RELEASE_COMMIT=4444444444444444444444444444444444444444 \
        TEST_PREVIOUS_TAG=v0.9.5 TEST_HISTORY_SUBJECT='ordinary-tag source change' \
        "$fixture_root/release.sh" --target "$native_target" >"$work_dir/ordinary-tag-output.txt"
    grep -F "Changes since local tag \`v0.9.5\`" "$work_dir/ordinary-tag-output.txt" >/dev/null || fail 'draft notes did not fall back to the ordinary tag'
    grep -F -- '- feed123 ordinary-tag source change' "$work_dir/ordinary-tag-output.txt" >/dev/null || fail 'draft notes omitted commits after the ordinary tag'

    "$fixture_root/release.sh" --target "$foreign_target" >"$work_dir/foreign-output.txt"
    grep -Fx 'packaged_version_smoke_test=not-run-foreign-target' \
        "$fixture_root/dist/0.9.5-fork.0123456789ab/$foreign_target/release-metadata.txt" >/dev/null || fail 'foreign target smoke test was misreported'
    grep -F 'not-run-foreign-target' "$work_dir/foreign-output.txt" >/dev/null || fail 'release summary omitted the foreign smoke-test limitation'
    grep -F '**TODO:**' "$work_dir/foreign-output.txt" >/dev/null || fail 'release summary omitted the missing-notes reminder'
    grep -F 'No earlier local tag could be selected' "$work_dir/foreign-output.txt" >/dev/null || fail 'draft notes omitted the missing-tag baseline'
    grep -F -- '- feed123 fixture source history' "$work_dir/foreign-output.txt" >/dev/null || fail 'draft notes omitted recent commits when there is no tag'
    grep -F "herdr-0.9.5-fork.0123456789ab-$foreign_target.tar.gz" "$work_dir/foreign-output.txt" >/dev/null || fail 'foreign release summary omitted its archive'
    if grep -F "$archive" "$work_dir/foreign-output.txt" >/dev/null; then
        fail 'foreign release summary presented a previous target archive'
    fi
    if grep -E '(^|[[:space:]])(push|commit)([[:space:]]|$)|(^|[[:space:]])tag[[:space:]]+(-a|--annotate|-f|--force)' "$TEST_GIT_CALLS" >/dev/null; then
        fail 'release preparation attempted to mutate Git state'
    fi
    (test_real_git_history "$fixture_root" "$native_target" "$original_path" "$real_git")

    cat >"$work_dir/bin/docker" <<'DOCKER'
#!/usr/bin/env bash
printf '%s\n' "$@" >"$TEST_DOCKER_ARGS"
DOCKER
    chmod +x "$work_dir/bin/docker"
    export TEST_DOCKER_ARGS="$work_dir/docker-args.txt"
    "$fixture_root/hako" printf '%s' "$secret" >"$work_dir/hako-stdout.txt" 2>"$work_dir/hako-stderr.txt"
    grep -Fx -- "$secret" "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako did not pass the caller argument'
    if grep -F -- "$secret" "$work_dir/hako-stderr.txt" >/dev/null; then
        fail 'hako logged a caller argument'
    fi
    grep -Fx -- '--user' "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako omitted the UID mapping'
    if grep -Fx -- '-p' "$TEST_DOCKER_ARGS" >/dev/null; then
        fail 'hako unexpectedly published a port'
    fi
    "$fixture_root/hako" release --target "$native_target" >"$work_dir/hako-stdout.txt" 2>"$work_dir/hako-stderr.txt"
    grep -Fx -- '/app/release.sh' "$TEST_DOCKER_ARGS" >/dev/null || fail 'Linux release did not route through hako'
    grep -Fx -- "HERDR_RELEASE_DISPLAY_ROOT=$fixture_root" "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako did not pass the host output directory'
    printf '%s\n' 'verified notes' >"$work_dir/release, notes.md"
    mkdir "$work_dir/apple sdk"
    HERDR_MACOS_SDK="$work_dir/apple sdk" "$fixture_root/hako" release \
        --target macos-aarch64 --notes "$work_dir/release, notes.md" \
        >"$work_dir/hako-stdout.txt" 2>"$work_dir/hako-stderr.txt"
    grep -Fx -- "type=bind,\"source=$work_dir/release, notes.md\",target=/run/hako-release-notes,readonly" \
        "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako did not mount the notes read-only'
    grep -Fx -- '/run/hako-release-notes' "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako did not translate the notes path'
    grep -Fx -- 'HERDR_MACOS_SDK=/opt/herdr-macos-sdk' "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako did not forward the macOS SDK'
    mkdir "$work_dir/option-filenames"
    printf '%s\n' 'notes with an option-like name' >"$work_dir/option-filenames/--target"
    (
        cd "$work_dir/option-filenames"
        HERDR_MACOS_SDK="$work_dir/apple sdk" "$fixture_root/hako" release \
            --notes --target --target macos-aarch64 >"$work_dir/hako-stdout.txt" 2>"$work_dir/hako-stderr.txt"
    )
    grep -Fx -- 'HERDR_MACOS_SDK=/opt/herdr-macos-sdk' "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako misread a notes filename as the target option'
    mkdir "$work_dir/windows sdk"
    printf '%s\n' 'package fixture' >"$work_dir/conpty.nupkg"
    HERDR_WINDOWS_SDK_ROOT="$work_dir/windows sdk" "$fixture_root/hako" release \
        --target windows-x86_64 --conpty-package "$work_dir/conpty.nupkg" \
        >"$work_dir/hako-stdout.txt" 2>"$work_dir/hako-stderr.txt"
    grep -Fx -- '/run/hako-release-conpty.nupkg' "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako did not translate the ConPTY path'
    grep -Fx -- 'HERDR_WINDOWS_SDK_ROOT=/opt/herdr-windows-sdk' "$TEST_DOCKER_ARGS" >/dev/null || fail 'hako did not forward the Windows SDK'
    (test_real_rust "$project_root" "$real_rustc" "$real_cargo" "$real_zig" "$host_arch" "$original_path")

    cat >"$work_dir/bin/uname" <<'UNAME'
#!/usr/bin/env bash
case ${1:-} in
-s) printf '%s\n' "${TEST_FAKE_OS:-Linux}" ;;
-m) printf '%s\n' "${TEST_FAKE_ARCH:-$TEST_RELEASE_HOST_ARCH}" ;;
*) exit 1 ;;
esac
UNAME
    cat >"$work_dir/bin/xcrun" <<'XCRUN'
#!/usr/bin/env bash
printf '%s\n' /fixture/sdk
XCRUN
    cat >"$work_dir/bin/lipo" <<'LIPO'
#!/usr/bin/env bash
[[ $1 == -verify_arch && $2 == arm64 ]] || exit 1
printf '%s\n' "$2" >"$TEST_LIPO_ARCH"
LIPO
    cat >"$work_dir/bin/otool" <<'OTOOL'
#!/usr/bin/env bash
printf '%s:\n\t/usr/lib/libSystem.B.dylib (fixture)\n' "$2"
OTOOL
    chmod +x "$work_dir/bin/uname" "$work_dir/bin/xcrun" "$work_dir/bin/lipo" "$work_dir/bin/otool"
    export TEST_LIPO_ARCH="$work_dir/lipo-arch.txt"
    TEST_FAKE_OS=Darwin TEST_FAKE_ARCH=arm64 \
        "$fixture_root/hako" release --target macos-aarch64 >"$work_dir/macos-output.txt"
    grep -Fx arm64 "$TEST_LIPO_ARCH" >/dev/null || fail 'macOS ARM verification did not use the arm64 Mach-O name'

    cat >"$fixture_root/release.sh" <<'NATIVE'
#!/usr/bin/env bash
printf '%s\n' "$@" >"$TEST_NATIVE_ARGS"
NATIVE
    chmod +x "$fixture_root/release.sh"
    export TEST_NATIVE_ARGS="$work_dir/native-args.txt"
    TEST_FAKE_OS=MINGW64_NT-10.0 \
        "$fixture_root/hako" release --target windows-x86_64
    grep -Fx windows-x86_64 "$TEST_NATIVE_ARGS" >/dev/null || fail 'Windows release did not route to the native script'
    printf '%s\n' 'Fork release fixture checks passed.'
}

main "$@"
