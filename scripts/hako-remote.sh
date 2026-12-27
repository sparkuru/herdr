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
    local remote_root=${HAKO_REMOTE_ROOT:-}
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
    # SSH joins command arguments into a shell command. Allow only simple path components.
    [[ -z $remote_root || $remote_root =~ ^/opt/herdr-workspace(/[a-zA-Z0-9_-][a-zA-Z0-9._-]*)+$ ]] || {
        echo 'HAKO_REMOTE_ROOT must be a private directory below /opt/herdr-workspace' >&2
        return 2
    }
    key=$(printf '%s\0%s' "$(hostname)" "$root" | sha256sum | cut -c1-20)
    ssh -o BatchMode=yes -o ConnectTimeout=5 "$host" true
    actual=$(ssh "$host" 'test "$(uname -sm)" = "Linux x86_64" && hostname')
    if [[ -n $expected && $actual != "$expected" ]]; then
        printf 'Unexpected builder hostname: %s (expected %s)\n' "$actual" "$expected" >&2
        return 1
    fi
    destination=$(ssh "$host" bash -s -- "${remote_root:-home}" <<'REMOTE'
set -Eeuo pipefail
if [[ $1 == home ]]; then
    base=$HOME
else
    base=$1
    [[ -d $base && -O $base && ! $base -ef $HOME && $(realpath -e -- "$base") == "$base" &&
        $(stat -c %a -- "$base") == 700 ]] || {
        echo 'HAKO_REMOTE_ROOT must exist, be owned by the builder, have mode 700 and contain no symlinks' >&2
        exit 2
    }
fi
mktemp -d "$base/herdr-build.XXXXXXXX"
REMOTE
    )
    [[ $destination =~ ^(/[a-zA-Z0-9._-]+)+/herdr-build\.[a-zA-Z0-9]{8}$ &&
        ( -z $remote_root || ${destination%/*} == "$remote_root" ) ]] || {
        echo 'Invalid remote workspace' >&2
        return 1
    }
    printf '[hako remote] syncing build inputs to %s (%s):%s\n' "$host" "$actual" "$destination" >&2
    sync_inputs "$host" "$destination" "$@"

    # Send Bash-quoted arguments over stdin, never in the SSH command or wrapper log.
    {
        printf 'set --'
        printf ' %q' "$destination" "$key" "$seed" "$remote_root" "$@"
        printf '\n'
        cat <<'REMOTE'
set -Eeuo pipefail
workspace=$1
remote_root=$4
base=${remote_root:-$HOME}
state=$base/.cache/herdr-hako/$2
seed=$3
shift 4
umask 077
check_cache_paths() {
    local path
    [[ -n $remote_root ]] || return 0
    for path in "$@"; do
        while [[ $path == /* ]]; do
            if [[ -L $path ]]; then
                echo "Unexpected symlink in remote cache path: $path" >&2
                exit 1
            fi
            path=${path%/*}
        done
    done
}
[[ ${workspace%/*} == "$base" ]]
check_cache_paths "$workspace" "$state"/{lock,current,current.new}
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
    caches=(.devhome/cargo/registry .devhome/rustup .devhome/tools target)
    # Check all sources before moving any cache out of the previous snapshot.
    for directory in "${caches[@]}"; do
        check_cache_paths "$base/$previous/$directory"
    done
    for directory in "${caches[@]}"; do
        if [[ -d $base/$previous/$directory ]]; then
            mv -- "$base/$previous/$directory" "$directory"
        fi
    done
elif [[ -n $seed ]]; then
    check_cache_paths "$HOME/$seed/.devhome/"{cargo/registry,rustup,tools}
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
