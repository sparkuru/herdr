#!/usr/bin/env bash
set -Eeuo pipefail

test_work_dir=

cleanup() {
    case $test_work_dir in
        "${TMPDIR:-/tmp}"/herdr-hako-test.*) rm -rf -- "$test_work_dir" ;;
    esac
}

main() {
    local project_root work_dir fixture_root secret user_group
    project_root=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd -P)
    test_work_dir=$(mktemp -d "${TMPDIR:-/tmp}/herdr-hako-test.XXXXXXXXXX")
    trap cleanup EXIT
    work_dir=$test_work_dir
    fixture_root="$work_dir/repo"
    mkdir -p -- "$fixture_root" "$work_dir/bin"
    cp -- "$project_root/hako" "$fixture_root/hako"
    mkdir -p "$fixture_root/scripts"
    cp -- "$project_root/scripts/hako-remote.sh" "$fixture_root/scripts/"

    cat >"$work_dir/bin/docker" <<'DOCKER'
#!/usr/bin/env bash
set -Eeuo pipefail
printf '%s\n' "$@" >"$TEST_DOCKER_ARGS"
DOCKER
    cat >"$work_dir/bin/ssh" <<'SSH'
#!/usr/bin/env bash
set -Eeuo pipefail
printf '%s\n' "$@" >"$TEST_SSH_ARGS"
SSH
    chmod +x "$work_dir/bin/docker" "$work_dir/bin/ssh"
    export PATH="$work_dir/bin:$PATH"
    export TEST_DOCKER_ARGS="$work_dir/docker-args.txt"
    export TEST_SSH_ARGS="$work_dir/ssh-args.txt"

    secret='hako-test-private-argument'
    user_group="$(id -u):$(id -g)"
    "$fixture_root/hako" printf '%s' "$secret" >"$work_dir/stdout" 2>"$work_dir/stderr"
    grep -Fx -- "$secret" "$TEST_DOCKER_ARGS" >/dev/null || {
        printf '%s\n' 'hako did not forward the caller argument' >&2
        return 1
    }
    if grep -F -- "$secret" "$work_dir/stdout" "$work_dir/stderr" >/dev/null; then
        printf '%s\n' 'hako logged a caller argument' >&2
        return 1
    fi
    if ! grep -Fx -- '--user' "$TEST_DOCKER_ARGS" >/dev/null ||
        ! grep -Fx -- "$user_group" "$TEST_DOCKER_ARGS" >/dev/null; then
        printf '%s\n' 'hako omitted the UID/GID mapping' >&2
        return 1
    fi
    if grep -Eq -- '^(-p|--publish|--publish=)' "$TEST_DOCKER_ARGS"; then
        printf '%s\n' 'hako unexpectedly published a port' >&2
        return 1
    fi
    grep -Fx -- '--init' "$TEST_DOCKER_ARGS" >/dev/null || {
        printf '%s\n' 'hako omitted the container init process' >&2
        return 1
    }

    "$fixture_root/hako" setup >"$work_dir/stdout" 2>"$work_dir/stderr"
    grep -Fx -- '/app/scripts/hako-setup.sh' "$TEST_DOCKER_ARGS" >/dev/null || {
        printf '%s\n' 'hako setup did not use the setup script' >&2
        return 1
    }
    rm -f -- "$TEST_DOCKER_ARGS"
    if "$fixture_root/hako" release --help >"$work_dir/stdout" 2>"$work_dir/stderr"; then
        printf '%s\n' 'retired hako release unexpectedly succeeded' >&2
        return 1
    fi
    if [[ -e $TEST_DOCKER_ARGS ]] || ! grep -F 'no longer available' "$work_dir/stderr" >/dev/null; then
        printf '%s\n' 'retired hako release did not fail before Docker with guidance' >&2
        return 1
    fi

    assert_remote_rejected() {
        local label=$1
        shift
        rm -f -- "$TEST_DOCKER_ARGS" "$TEST_SSH_ARGS"
        if "$fixture_root/hako" "$@" >"$work_dir/stdout" 2>"$work_dir/stderr"; then
            printf 'hako %s unexpectedly succeeded\n' "$label" >&2
            return 1
        fi
        if [[ -e $TEST_DOCKER_ARGS || -e $TEST_SSH_ARGS ]]; then
            printf 'hako %s reached Docker or SSH before validating arguments\n' "$label" >&2
            return 1
        fi
        if [[ ! -s $work_dir/stderr ]]; then
            printf 'hako %s failed without guidance\n' "$label" >&2
            return 1
        fi
    }

    unset HAKO_REMOTE_HOST HAKO_REMOTE_SEED HAKO_REMOTE_ROOT HAKO_REMOTE_MEMORY HAKO_REMOTE_HOSTNAME
    assert_remote_rejected 'missing host' remote just test
    HAKO_REMOTE_HOST=-bad assert_remote_rejected 'invalid host' remote just test
    export HAKO_REMOTE_HOST=builder
    assert_remote_rejected 'remote without a subcommand' remote
    assert_remote_rejected 'remote release' remote release
    assert_remote_rejected 'remote remote' remote remote

    for memory in 0g 0m -1g 4 4gb g 1.5g; do
        (export HAKO_REMOTE_MEMORY=$memory; assert_remote_rejected "invalid memory $memory" remote just test)
    done
    rm -f -- "$TEST_DOCKER_ARGS" "$TEST_SSH_ARGS"
    HAKO_REMOTE_MEMORY=4G "$fixture_root/hako" remote just test >"$work_dir/stdout" 2>"$work_dir/stderr" || true
    [[ -e $TEST_SSH_ARGS ]] || {
        printf '%s\n' 'HAKO_REMOTE_MEMORY=4G was rejected' >&2
        return 1
    }

    for remote_root in \
        /opt/herdr-workspace /opt/herdr-workspace/ /opt/herdr-workspace/.. \
        /opt/herdr-workspace/cache/../other /opt/herdr-workspace/cache/ \
        /opt/agent/herdr/../other /opt/agent/other /tmp/agent.abc123 relative/cache; do
        (export HAKO_REMOTE_ROOT=$remote_root; assert_remote_rejected "unsafe cache root $remote_root" remote just test)
    done

    cache_root=$(cd -- "$work_dir" && pwd -P)/cache
    mkdir -p -- "$cache_root"
    rm -f -- "$TEST_DOCKER_ARGS"
    HAKO_CACHE_ROOT=$cache_root "$fixture_root/hako" printf ok >"$work_dir/stdout" 2>"$work_dir/stderr"
    for mount in \
        "$cache_root/registry:/app/.devhome/cargo/registry" \
        "$cache_root/rustup:/app/.devhome/rustup" \
        "$cache_root/tools:/app/.devhome/tools" \
        "$cache_root/target:/app/target"; do
        grep -Fx -- "$mount" "$TEST_DOCKER_ARGS" >/dev/null || {
            printf 'hako omitted cache mount: %s\n' "$mount" >&2
            return 1
        }
    done

    mkdir -p -- "$work_dir/real-cache" "$work_dir/nested-cache" "$work_dir/outside"
    ln -s -- "$work_dir/real-cache" "$work_dir/link-cache"
    ln -s -- "$work_dir/outside" "$work_dir/nested-cache/tools"
    for bad_cache in "$work_dir/link-cache" "$work_dir/nested-cache"; do
        rm -f -- "$TEST_DOCKER_ARGS"
        if HAKO_CACHE_ROOT=$bad_cache "$fixture_root/hako" printf ok >"$work_dir/stdout" 2>"$work_dir/stderr"; then
            printf '%s\n' 'hako accepted a symlinked cache path' >&2
            return 1
        fi
        [[ ! -e $TEST_DOCKER_ARGS ]] || {
            printf '%s\n' 'hako reached Docker with a symlinked cache path' >&2
            return 1
        }
    done
    printf '%s\n' 'hako wrapper checks passed.'
}

main "$@"
