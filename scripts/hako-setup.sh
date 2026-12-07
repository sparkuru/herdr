#!/usr/bin/env bash
# Install the pinned Linux build tools into the hako cache as the invoking UID.
set -Eeuo pipefail

readonly ZIG_VERSION='0.16.0'
readonly JUST_VERSION='1.59.0'
readonly NEXTEST_VERSION='0.9.152'
readonly BUN_VERSION='1.3.14'
readonly NODE_VERSION='22.23.4'
setup_scratch=''

die() {
    printf '[hako setup] %s\n' "$*" >&2
    exit 1
}

download() {
    local url=$1 checksum=$2 destination=$3

    printf '[hako setup] downloading %s\n' "$url" >&2
    curl --fail --location --silent --show-error --retry 3 --connect-timeout 15 --output "$destination" "$url"
    printf '%s  %s\n' "$checksum" "$destination" | sha256sum --check --status || die "checksum failed: $url"
}

require_version() {
    local executable=$1 expected=$2 version_arg=${3:---version} actual

    [[ -x $executable ]] || die "not executable: $executable"
    actual=$("$executable" "$version_arg")
    [[ $actual == *"$expected"* ]] || die "unexpected version for $executable: $actual"
}

main() {
    local arch zig_arch bun_arch node_arch dependency
    local zig_sha just_sha nextest_sha bun_sha node_sha tool_root bin_dir
    local zig_dir node_dir

    for dependency in curl sha256sum tar unzip xz mktemp rustup; do
        command -v "$dependency" >/dev/null 2>&1 || die "required command not found: $dependency"
    done
    arch=$(uname -m)
    case $arch in
    x86_64)
        zig_arch=x86_64
        bun_arch=x64
        node_arch=x64
        zig_sha=70e49664a74374b48b51e6f3fdfbf437f6395d42509050588bd49abe52ba3d00
        just_sha=409044617b6f06517c1035e55ca38c8c856ff8b650e41bc2aa1ef82d5903a23e
        nextest_sha=d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a
        bun_sha=951ee2aee855f08595aeec6225226a298d3fea83a3dcd6465c09cbccdf7e848f
        node_sha=1805bcd35e6815559bd2eb97db438d3fdb0eb3a5e6a977b7c1badca76337e9ce
        ;;
    aarch64)
        zig_arch=aarch64
        bun_arch=aarch64
        node_arch=arm64
        zig_sha=ea4b09bfb22ec6f6c6ceac57ab63efb6b46e17ab08d21f69f3a48b38e1534f17
        just_sha=23871b1702bfd550fb5f901778fd4290ecf2ee034a45a889fbe96d89b188086d
        nextest_sha=ca1f81a5b86533eb45ab97e0064aa88e925e53aab9a698ca6331a7cad1f85f07
        bun_sha=a27ffb63a8310375836e0d6f668ae17fa8d8d18b88c37c821c65331973a19a3b
        node_sha=6287aa46b6c375d816e63ae66d024fbbfd70404825aabdfdf898a970871d2f4b
        ;;
    *) die "unsupported Linux architecture: $arch" ;;
    esac

    tool_root="/app/.devhome/tools/$arch"
    bin_dir="$tool_root/bin"
    zig_dir="$tool_root/zig-$ZIG_VERSION"
    node_dir="$tool_root/node-$NODE_VERSION"
    mkdir -p -- "$bin_dir"
    setup_scratch=$(mktemp -d "$tool_root/.setup.XXXXXXXX")
    trap 'rm -rf -- "${setup_scratch:?}"' EXIT

    if [[ ! -f $RUSTUP_HOME/settings.toml ]]; then
        [[ ! -e $RUSTUP_HOME ]] || die "incomplete or unrecognized Rust toolchain cache: $RUSTUP_HOME"
        mkdir -p -- "${RUSTUP_HOME%/*}"
        cp -R -- /usr/local/rustup "$RUSTUP_HOME"
    fi
    rustup component add --toolchain 1.96.1 rustfmt clippy

    if [[ ! -e $bin_dir/zig ]]; then
        [[ ! -e $zig_dir ]] || die "incomplete or unrecognized Zig installation: $zig_dir"
        download "https://ziglang.org/download/$ZIG_VERSION/zig-$zig_arch-linux-$ZIG_VERSION.tar.xz" "$zig_sha" "$setup_scratch/zig.tar.xz"
        tar -xJf "$setup_scratch/zig.tar.xz" -C "$setup_scratch"
        mv -- "$setup_scratch/zig-$zig_arch-linux-$ZIG_VERSION" "$zig_dir"
        ln -s -- "../zig-$ZIG_VERSION/zig" "$bin_dir/zig"
    fi
    require_version "$bin_dir/zig" "$ZIG_VERSION" version

    if [[ ! -e $bin_dir/just ]]; then
        download "https://github.com/casey/just/releases/download/$JUST_VERSION/just-$JUST_VERSION-$arch-unknown-linux-musl.tar.gz" "$just_sha" "$setup_scratch/just.tar.gz"
        tar -xzf "$setup_scratch/just.tar.gz" -C "$setup_scratch" just
        mv -- "$setup_scratch/just" "$bin_dir/just"
    fi
    require_version "$bin_dir/just" "$JUST_VERSION"

    if [[ ! -e $bin_dir/cargo-nextest ]]; then
        download "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-$NEXTEST_VERSION/cargo-nextest-$NEXTEST_VERSION-$arch-unknown-linux-gnu.tar.gz" "$nextest_sha" "$setup_scratch/nextest.tar.gz"
        tar -xzf "$setup_scratch/nextest.tar.gz" -C "$setup_scratch" cargo-nextest
        mv -- "$setup_scratch/cargo-nextest" "$bin_dir/cargo-nextest"
    fi
    require_version "$bin_dir/cargo-nextest" "$NEXTEST_VERSION"

    if [[ ! -e $bin_dir/bun ]]; then
        download "https://github.com/oven-sh/bun/releases/download/bun-v$BUN_VERSION/bun-linux-$bun_arch.zip" "$bun_sha" "$setup_scratch/bun.zip"
        unzip -q "$setup_scratch/bun.zip" -d "$setup_scratch"
        mv -- "$setup_scratch/bun-linux-$bun_arch/bun" "$bin_dir/bun"
    fi
    require_version "$bin_dir/bun" "$BUN_VERSION"

    if [[ ! -e $bin_dir/node ]]; then
        [[ ! -e $node_dir ]] || die "incomplete or unrecognized Node installation: $node_dir"
        download "https://nodejs.org/dist/v$NODE_VERSION/node-v$NODE_VERSION-linux-$node_arch.tar.xz" "$node_sha" "$setup_scratch/node.tar.xz"
        tar -xJf "$setup_scratch/node.tar.xz" -C "$setup_scratch"
        mv -- "$setup_scratch/node-v$NODE_VERSION-linux-$node_arch" "$node_dir"
        ln -s -- "../node-$NODE_VERSION/bin/node" "$bin_dir/node"
    fi
    require_version "$bin_dir/node" "$NODE_VERSION"
    printf '[hako setup] tools are ready in %s\n' "$bin_dir" >&2
}

main "$@"
