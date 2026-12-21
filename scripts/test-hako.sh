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

    unset HAKO_REMOTE_HOST HAKO_REMOTE_SEED
    assert_remote_rejected 'missing host' remote just test
    HAKO_REMOTE_HOST=-bad assert_remote_rejected 'invalid host' remote just test
    export HAKO_REMOTE_HOST=builder
    assert_remote_rejected 'remote without a subcommand' remote
    assert_remote_rejected 'remote release' remote release
    assert_remote_rejected 'remote remote' remote remote
    printf '%s\n' 'hako wrapper checks passed.'
}

main "$@"
