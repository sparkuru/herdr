#!/usr/bin/env bash
# Invoked by hako remote. Only build inputs go over SSH. Caches stay on the builder.
set -Eeuo pipefail

sync_inputs() {
    local host=$1 destination=$2 path
    shift 2
    local -a inputs=(Cargo.toml Cargo.lock rust-toolchain.toml build.rs hako scripts/hako-setup.sh)
    if [[ $1 == cargo && ${2:-} == fmt ]]; then
        inputs+=(.cargo/config.toml 'src/*.rs' 'tests/*.rs' 'examples/*.rs'
            'crates/*.rs' 'crates/*/Cargo.toml' vendor/portable-pty/Cargo.toml
            'vendor/portable-pty/*.rs' rustfmt.toml .rustfmt.toml)
        echo '[hako remote] formatting inputs only (Rust sources, manifests and tool configuration)' >&2
    else
        inputs+=(.cargo clippy.toml justfile src crates vendor tests examples assets scripts
            distribution docs third_party packaging skills nix LICENSE CHANGELOG.md
            CONTRIBUTING.md herdr-README.md readme.md)
    fi
    git ls-files -co --exclude-standard -z -- "${inputs[@]}" |
        while IFS= read -r -d '' path; do
            if [[ -f $path || -L $path ]]; then
                printf '%s\0' "$path"
            fi
        done | rsync -a --from0 --files-from=- ./ "$host:$destination/"
}

main() {
    local root key destination seed=${HAKO_REMOTE_SEED:-}
    local host=${HAKO_REMOTE_HOST:-} expected=${HAKO_REMOTE_HOSTNAME:-} actual
    [[ $host =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || {
        echo 'Set HAKO_REMOTE_HOST to an SSH host alias' >&2
        return 2
    }
    root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
    cd "$root"
    [[ -z $seed || $seed =~ ^[a-zA-Z0-9][a-zA-Z0-9._-]*$ ]] || {
        echo 'HAKO_REMOTE_SEED must name one workspace under the remote home' >&2
        return 2
    }
    key=$(printf '%s\0%s' "$(hostname)" "$root" | sha256sum | cut -c1-20)
    ssh -o BatchMode=yes -o ConnectTimeout=5 "$host" true
    actual=$(ssh "$host" 'test "$(uname -sm)" = "Linux x86_64" && hostname')
    if [[ -n $expected && $actual != "$expected" ]]; then
        printf 'Unexpected builder hostname: %s (expected %s)\n' "$actual" "$expected" >&2
        return 1
    fi
    destination=$(ssh "$host" 'mktemp -d "$HOME/herdr-build.XXXXXXXX"')
    [[ $destination =~ ^(/[a-zA-Z0-9._-]+)+/herdr-build\.[a-zA-Z0-9]{8}$ ]] || {
        echo 'Invalid remote workspace' >&2
        return 1
    }
    printf '[hako remote] syncing build inputs to %s (%s):%s\n' "$host" "$actual" "$destination" >&2
    sync_inputs "$host" "$destination" "$@"

    # Send Bash-quoted arguments over stdin, never in the SSH command or wrapper log.
    {
        printf 'set --'
        printf ' %q' "$destination" "$key" "$seed" "$@"
        printf '\n'
        cat <<'REMOTE'
set -Eeuo pipefail
workspace=$1
state=$HOME/.cache/herdr-hako/$2
seed=$3
shift 3
umask 077
mkdir -p "$state"
exec 9>"$state/lock"
flock 9
cd "$workspace"
# Serialize cache ownership per checkout. Fresh snapshots cannot retain deleted sources.
if [[ -f $state/current ]]; then
    read -r previous <"$state/current"
    [[ $previous =~ ^herdr-build\.[a-zA-Z0-9]{8}$ ]]
    echo "[hako remote] reusing build caches from $previous" >&2
    mkdir -p .devhome/cargo
    for directory in .devhome/cargo/registry .devhome/rustup .devhome/tools target; do
        if [[ -d $HOME/$previous/$directory ]]; then
            mv -- "$HOME/$previous/$directory" "$directory"
        fi
    done
elif [[ -n $seed ]]; then
    echo "[hako remote] seeding Cargo registry, Rust and tools from $seed" >&2
    mkdir -p .devhome/cargo
    cp -a --reflink=auto "$HOME/$seed/.devhome/cargo/registry" .devhome/cargo/
    cp -a --reflink=auto "$HOME/$seed/.devhome/"{rustup,tools} .devhome/
fi
printf '%s\n' "${workspace##*/}" >"$state/current.new"
mv "$state/current.new" "$state/current"
if [[ $1 != setup && ! -x .devhome/tools/x86_64/bin/just ]]; then
    ./hako setup
fi
exec ./hako "$@"
REMOTE
    } | ssh "$host" 'bash -s'
}

main "$@"
