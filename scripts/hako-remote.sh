#!/usr/bin/env bash
# Invoked by hako remote. Each run uses a private /tmp/agent.XXXXXX snapshot
# that is removed on exit; reusable caches live in a per-checkout directory
# under /opt/agent/herdr (or an explicitly configured cache root).
set -Eeuo pipefail

readonly DEFAULT_CACHE_ROOT=/opt/agent/herdr
readonly DEFAULT_REMOTE_MEMORY=4g

pending_host=''
pending_destination=''
pending_identity=''

cleanup_pending_snapshot() {
    local host=$pending_host workspace=$pending_destination identity=$pending_identity

    [[ -n $host && -n $workspace && -n $identity ]] || return 0
    if ! ssh -o BatchMode=yes -o ConnectTimeout=5 "$host" bash -s -- "$workspace" "$identity" <<'REMOTE'
set -Eeuo pipefail
workspace=$1
expected=$2
[[ $workspace =~ ^/tmp/agent\.[A-Za-z0-9]{6}$ && $expected =~ ^[0-9]+:[0-9]+$ ]] || {
    printf '[hako remote] refusing to clean unsafe workspace path: %s\n' "$workspace" >&2
    exit 1
}
[[ -e $workspace || -L $workspace ]] || exit 0
if [[ -L $workspace || ! -d $workspace || ! -O $workspace ]] ||
    [[ $(realpath -e -- "$workspace") != "$workspace" ]]; then
    printf '[hako remote] refusing to clean unsafe workspace path: %s\n' "$workspace" >&2
    exit 1
fi
exec 8<"$workspace"
if ! flock -n 8; then
    printf '[hako remote] workspace still in use: %s\n' "$workspace" >&2
    exit 0
fi
if [[ $(stat -c '%d:%i' -- "$workspace") != "$expected" ]]; then
    printf '[hako remote] workspace identity changed, left in place: %s\n' "$workspace" >&2
    exit 1
fi
if ! running=$(docker ps --quiet --filter "label=hako.repo=$workspace"); then
    printf '[hako remote] unable to check running containers; leaving workspace: %s\n' "$workspace" >&2
    exit 0
fi
if [[ -n $running ]]; then
    printf '[hako remote] workspace has a running container; left in place: %s\n' "$workspace" >&2
    exit 0
fi
cd /
if ! rm -rf -- "$workspace"; then
    printf '[hako remote] failed to remove workspace: %s\n' "$workspace" >&2
    exit 1
fi
REMOTE
    then
        printf '[hako remote] unable to confirm cleanup of workspace: %s\n' "$workspace" >&2
    fi
    return 0
}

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
    local root key destination identity command_status remote_info
    local seed=${HAKO_REMOTE_SEED:-}
    local remote_root=${HAKO_REMOTE_ROOT:-$DEFAULT_CACHE_ROOT}
    local remote_memory=${HAKO_REMOTE_MEMORY:-$DEFAULT_REMOTE_MEMORY}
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
    [[ $remote_memory =~ ^[1-9][0-9]*[mMgG]$ ]] || {
        echo 'HAKO_REMOTE_MEMORY must be a positive integer with a unit, for example 9g' >&2
        return 2
    }
    remote_memory=${remote_memory,,}
    [[ $remote_root =~ ^/opt/agent/herdr(/[a-zA-Z0-9_-][a-zA-Z0-9._-]*)*$ ||
        $remote_root =~ ^/opt/herdr-workspace(/[a-zA-Z0-9_-][a-zA-Z0-9._-]*)+$ ]] || {
        echo 'HAKO_REMOTE_ROOT must be /opt/agent/herdr[/subdir] or an explicit subdirectory below /opt/herdr-workspace' >&2
        return 2
    }
    key=$(printf '%s\0%s' "$(hostname)" "$root" | sha256sum | cut -c1-20)
    ssh -o BatchMode=yes -o ConnectTimeout=5 "$host" true
    actual=$(ssh "$host" 'test "$(uname -sm)" = "Linux x86_64" && hostname')
    if [[ -n $expected && $actual != "$expected" ]]; then
        printf 'Unexpected builder hostname: %s (expected %s)\n' "$actual" "$expected" >&2
        return 1
    fi
    remote_info=$(ssh "$host" bash -s -- "$remote_root" <<'REMOTE'
set -Eeuo pipefail
base=$1
workspace=''
workspace_id=''
output_ready=0
cleanup_created() {
    local status=$?
    if (( output_ready == 0 )) && [[ -n $workspace ]]; then
        if [[ $workspace =~ ^/tmp/agent\.[A-Za-z0-9]{6}$ && -n $workspace_id && ! -L $workspace && -d $workspace && -O $workspace ]] &&
            [[ $(realpath -e -- "$workspace") == "$workspace" ]] &&
            [[ $(stat -c '%d:%i' -- "$workspace") == "$workspace_id" ]]; then
            cd / || true
            if ! rm -rf -- "$workspace"; then
                printf '[hako remote] failed to remove workspace: %s\n' "$workspace" >&2
            fi
        else
            printf '[hako remote] unable to clean failed workspace: %s\n' "$workspace" >&2
        fi
    fi
    exit "$status"
}
trap cleanup_created EXIT
[[ $base =~ ^/opt/agent/herdr(/[a-zA-Z0-9_-][a-zA-Z0-9._-]*)*$ ||
    $base =~ ^/opt/herdr-workspace(/[a-zA-Z0-9_-][a-zA-Z0-9._-]*)+$ ]] || {
    echo 'HAKO_REMOTE_ROOT is not an allowed private cache root' >&2
    exit 2
}
if [[ -L $base || ! -d $base || ! -O $base ]] ||
    [[ $(realpath -e -- "$base") != "$base" || $(stat -c %a -- "$base") != 700 ]]; then
    echo 'HAKO_REMOTE_ROOT must exist, be owned by the builder, have mode 700 and contain no symlinks' >&2
    exit 2
fi
if [[ -L /tmp || ! -d /tmp || $(realpath -e -- /tmp) != /tmp ]]; then
    echo 'remote temporary directory /tmp is not a canonical directory' >&2
    exit 2
fi
workspace=$(mktemp -d /tmp/agent.XXXXXX)
workspace_id=$(stat -c '%d:%i' -- "$workspace")
chmod 700 -- "$workspace"
if [[ ! $workspace =~ ^/tmp/agent\.[A-Za-z0-9]{6}$ || -L $workspace || ! -d $workspace || ! -O $workspace ]] ||
    [[ $(stat -c %a -- "$workspace") != 700 || $(realpath -e -- "$workspace") != "$workspace" ]]; then
    echo 'Failed to create a private remote workspace under /tmp' >&2
    exit 1
fi
output_ready=1
printf '%s %s\n' "$workspace" "$workspace_id"
REMOTE
    ) || return $?
    read -r destination identity <<<"$remote_info"
    [[ $destination =~ ^/tmp/agent\.[A-Za-z0-9]{6}$ && $identity =~ ^[0-9]+:[0-9]+$ ]] || {
        printf 'Invalid remote workspace: %s\n' "${destination:-<empty>}" >&2
        return 1
    }
    pending_host=$host
    pending_destination=$destination
    pending_identity=$identity
    trap 'exit_status=$?; cleanup_pending_snapshot; exit "$exit_status"' EXIT
    trap 'exit 130' INT
    trap 'exit 143' TERM
    printf '[hako remote] syncing build inputs to %s (%s):%s\n' "$host" "$actual" "$destination" >&2
    sync_inputs "$host" "$destination" "$@"

    # Send Bash-quoted arguments over stdin, never in the SSH command or wrapper log.
    set +e
    {
        printf 'set --'
        printf ' %q' "$destination" "$identity" "$key" "$seed" "$remote_root" "$remote_memory" "$@"
        printf '\n'
        cat <<'REMOTE'
set -Eeuo pipefail
workspace=$1
expected=$2
key=$3
seed=$4
base=$5
remote_memory=$6
shift 6
umask 077

die() {
    printf '[hako remote] %s\n' "$*" >&2
    exit 2
}

cleanup_workspace() {
    [[ $workspace =~ ^/tmp/agent\.[A-Za-z0-9]{6}$ ]] || {
        printf '[hako remote] refusing to clean unsafe workspace path: %s\n' "$workspace" >&2
        return 0
    }
    [[ -e $workspace || -L $workspace ]] || return 0
    if [[ -L $workspace || ! -d $workspace || ! -O $workspace ]] ||
        [[ $(realpath -e -- "$workspace") != "$workspace" ]]; then
        printf '[hako remote] refusing to clean unsafe workspace path: %s\n' "$workspace" >&2
        return 0
    fi
    exec 8<"$workspace"
    if ! flock -n 8; then
        printf '[hako remote] workspace still in use: %s\n' "$workspace" >&2
        return 0
    fi
    if [[ $(stat -c '%d:%i' -- "$workspace") != "$expected" ]]; then
        printf '[hako remote] workspace identity changed, left in place: %s\n' "$workspace" >&2
        return 0
    fi
    if ! running=$(docker ps --quiet --filter "label=hako.repo=$workspace"); then
        printf '[hako remote] unable to check running containers; leaving workspace: %s\n' "$workspace" >&2
        return 0
    fi
    if [[ -n $running ]]; then
        printf '[hako remote] workspace has a running container; left in place: %s\n' "$workspace" >&2
        return 0
    fi
    cd / || true
    if ! rm -rf -- "$workspace"; then
        printf '[hako remote] failed to remove workspace: %s\n' "$workspace" >&2
    fi
    return 0
}
on_exit() {
    local status=$?
    # Release this shell's lock; a surviving child keeps its inherited lock.
    exec 9<&- || true
    cleanup_workspace
    exit "$status"
}
trap on_exit EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

[[ $workspace =~ ^/tmp/agent\.[A-Za-z0-9]{6}$ && $expected =~ ^[0-9]+:[0-9]+$ ]] ||
    die 'Invalid remote workspace identity'
[[ $base =~ ^/opt/agent/herdr(/[a-zA-Z0-9_-][a-zA-Z0-9._-]*)*$ ||
    $base =~ ^/opt/herdr-workspace(/[a-zA-Z0-9_-][a-zA-Z0-9._-]*)+$ ]] || die 'Invalid HAKO_REMOTE_ROOT'
if [[ -L $workspace || ! -d $workspace || ! -O $workspace ]] ||
    [[ $(stat -c %a -- "$workspace") != 700 || $(realpath -e -- "$workspace") != "$workspace" ]] ||
    [[ $(stat -c '%d:%i' -- "$workspace") != "$expected" ]]; then
    die 'Remote workspace identity check failed'
fi
if [[ -L $base || ! -d $base || ! -O $base ]] ||
    [[ $(realpath -e -- "$base") != "$base" || $(stat -c %a -- "$base") != 700 ]]; then
    die 'HAKO_REMOTE_ROOT must exist, be owned by the builder, have mode 700 and contain no symlinks'
fi
(( $# > 0 )) || die 'Missing remote command'

# Lock the snapshot directory before execution. Child processes inherit fd 9,
# so a cleanup attempt refuses to delete while any container still uses it.
exec 9<"$workspace"
flock -n 9 || die 'Remote workspace is already in use'

state=$base/.cache/herdr-hako/$key
for component in "$base/.cache" "$base/.cache/herdr-hako" "$state"; do
    [[ ! -L $component ]] || die "unexpected symlink in cache path: $component"
done
if [[ -e $state ]]; then
    [[ -d $state && -O $state && $(realpath -e -- "$state") == "$state" ]] ||
        die "invalid cache state directory: $state"
else
    mkdir -p -- "$state"
fi
chmod 700 -- "$state"
[[ ! -L $state/lock && ( ! -e $state/lock || ( -f $state/lock && -O $state/lock ) ) ]] ||
    die "invalid cache lock path: $state/lock"
exec 7>>"$state/lock"
flock 7

cache_names=(registry rustup tools target)
fresh_cache=1
for name in "${cache_names[@]}"; do
    cache_path=$state/$name
    if [[ -e $cache_path || -L $cache_path ]]; then
        fresh_cache=0
        if [[ -L $cache_path || ! -d $cache_path || ! -O $cache_path ]] ||
            [[ $(realpath -e -- "$cache_path") != "$cache_path" ]]; then
            die "invalid cache directory: $cache_path"
        fi
    fi
done
if (( fresh_cache )) && [[ -n $seed ]]; then
    seed_base=$HOME/$seed/.devhome
    [[ ! -L $seed_base && -d $seed_base ]] || die "invalid HAKO_REMOTE_SEED workspace: $seed_base"
    seed_root_real=$(realpath -e -- "$seed_base")
    echo "[hako remote] read-only seeding Cargo registry, Rust and tools from $seed" >&2
    for pair in registry:cargo/registry rustup:rustup tools:tools; do
        destination=$state/${pair%%:*}
        source_path=$seed_base/${pair#*:}
        if [[ -L $source_path || ! -d $source_path ]] ||
            [[ $(realpath -e -- "$source_path") != "$seed_root_real/${pair#*:}" ]]; then
            die "invalid HAKO_REMOTE_SEED cache path: $source_path"
        fi
        mkdir -p -- "$destination"
        cp -a --reflink=auto -- "$source_path/." "$destination/"
    done
fi
for name in "${cache_names[@]}"; do
    cache_path=$state/$name
    [[ ! -L $cache_path ]] || die "unexpected symlink in cache path: $cache_path"
    mkdir -p -- "$cache_path"
    [[ -d $cache_path && -O $cache_path && $(realpath -e -- "$cache_path") == "$cache_path" ]] ||
        die "invalid cache directory: $cache_path"
done

# The target directory is stable and survives snapshot cleanup so artifacts can be retrieved.
printf '[hako remote] target: %s\n' "$state/target" >&2
cd "$workspace"
mkdir -p -- .devhome/cargo/registry .devhome/rustup .devhome/tools target
for mountpoint in .devhome/cargo/registry .devhome/rustup .devhome/tools target; do
    [[ -d $mountpoint && ! -L $mountpoint && -O $mountpoint ]] ||
        die "invalid workspace mountpoint: $mountpoint"
done

setup_ready() {
    [[ -f $state/setup.ok && ! -L $state/setup.ok && -O $state/setup.ok ]]
}
run_setup() {
    local status=0
    rm -f -- "$state/setup.ok"
    ./hako "$@" || status=$?
    if (( status == 0 )); then
        : >"$state/setup.ok"
    fi
    return "$status"
}

export HAKO_MEMORY=$remote_memory
export HAKO_CACHE_ROOT=$state
if [[ $1 == setup ]]; then
    run_setup "$@" || exit $?
    exit 0
fi
if ! setup_ready; then
    run_setup setup || exit $?
fi
./hako "$@"
REMOTE
    } | ssh "$host" 'bash -s'
    command_status=$?
    set -e
    if (( command_status != 0 )); then
        cleanup_pending_snapshot
    fi
    pending_host=''
    pending_destination=''
    pending_identity=''
    return "$command_status"
}

main "$@"
