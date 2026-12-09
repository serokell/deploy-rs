# SPDX-FileCopyrightText: 2026 Serokell <https://serokell.io/>
#
# SPDX-License-Identifier: MPL-2.0

set -euo pipefail

export REAL_NIX
REAL_NIX=$(command -v nix)
export PIN=github:example/deploy/0123456789abcdef0123456789abcdef01234567
export STORE=/nix/store/00000000000000000000000000000000
export EVENTS="$PWD/events"
export ROOTS="$PWD/roots"
export LOCAL_CLOSURE="$PWD/local-closure"
mkdir -p mock-bin "$ROOTS" "$LOCAL_CLOSURE"
touch "$LOCAL_CLOSURE/deploy-rs-activate" "$LOCAL_CLOSURE/activate-rs"

{
    printf '#!%s\n' "$BASH"
    cat <<'MOCK'
set -euo pipefail

case ${1:-} in
    eval)
        if [[ $2 == --json ]]; then
            [[ $3 == *"#deploy" && $4 == --apply ]]
            shift 3
            exec "$REAL_NIX" eval --offline --store dummy:// --json --expr '
              {
                remoteEval = true;
                nodes.node = {
                  hostname = "target";
                  sshUser = "builder";
                  user = "owner";
                  sshOpts = [ "-p" "2222" ];
                  profilesOrder = [ "local" "remote" "later" ];
                  profiles = {
                    local = {
                      remoteEval = false;
                      groups = [ "local" ];
                      path = "/nix/store/00000000000000000000000000000000-local";
                      drvPath = "/nix/store/00000000000000000000000000000000-local.drv";
                    };
                    remote.path = throw "controller forced remote path";
                    later.path = throw "controller forced later path";
                  };
                };
                nodes."example.com" = {
                  hostname = "target";
                  sshUser = "builder";
                  user = "owner";
                  sshOpts = [ "-p" "2222" ];
                  profilesOrder = [ "system" ];
                  profiles = {
                    system.path = throw "controller forced dotted path";
                  };
                };
              }
            ' "$@"
        fi
        exec "$REAL_NIX" --offline --store dummy:// "$@"
        ;;
    --experimental-features)
        [[ $# == 4 && $2 == nix-command && $3 == path-info ]]
        printf '%s\n' "$4"
        ;;
    build) printf '%s\n' "$LOCAL_CLOSURE" ;;
    copy) echo pushed-local >>"$EVENTS" ;;
    flake) [[ $2 == check ]] ;;
    --extra-experimental-features)
        [[ ${REMOTE_SHELL:-} == yes && $2 == 'nix-command flakes' ]]
        shift 2
        [[ $# == 6 && $1 == build && $2 == --out-link && $4 == --print-out-paths ]]
        [[ $5 == --no-update-lock-file ]]
        [[ $3 =~ ^/tmp/deploy-rs-root\.([0-9]{10})/result$ ]]
        reservation="$ROOTS/${BASH_REMATCH[1]}"
        test -d "$reservation"
        case $6 in
            "$PIN#deploy.nodes.\"node\".profiles.\"remote\".path") profile=remote ;;
            "$PIN#deploy.nodes.\"node\".profiles.\"later\".path") profile=later ;;
            "$PIN#deploy.nodes.\"example.com\".profiles.\"system\".path") profile=dotted ;;
            *) exit 96 ;;
        esac
        if [[ $profile == later && ${FAIL_BUILD:-} == yes ]]; then
            grep -qx built-remote "$EVENTS"
            echo "intentional remote build failure" >&2
            exit 1
        fi
        touch "$reservation/$profile"
        echo "built-$profile" >>"$EVENTS"
        printf '%s\n' "$STORE-$profile"
        ;;
    *) echo "Unexpected nix invocation: $*" >&2; exit 98 ;;
esac
MOCK
} >mock-bin/nix

{
    printf '#!%s\n' "$BASH"
    cat <<'MOCK'
set -euo pipefail

if [[ $1 == -o ]]; then
    [[ $# == 8 && $2 == RequestTTY=no && $3 == -T && $4 == -p && $5 == 2222 && $6 == -- && $7 == builder@target ]]
    if [[ $8 == "mktemp -d /tmp/deploy-rs-root.XXXXXXXXXX" ]]; then
        id=$(printf '%010d' "$(grep -c '^reserve-' "$EVENTS" || true)")
        mkdir "$ROOTS/$id"
        echo "reserve-$id" >>"$EVENTS"
        printf '/tmp/deploy-rs-root.%s\n' "$id"
    elif [[ $8 =~ ^test\ !\ -L\ /tmp/deploy-rs-root\.([0-9]{10})\  ]]; then
        id=${BASH_REMATCH[1]}
        [[ $8 == "test ! -L /tmp/deploy-rs-root.$id && rm -f -- /tmp/deploy-rs-root.$id/result && rmdir -- /tmp/deploy-rs-root.$id" ]]
        rm -f -- "$ROOTS/$id/remote" "$ROOTS/$id/later" "$ROOTS/$id/dotted"
        rmdir -- "$ROOTS/$id"
        echo "release-$id" >>"$EVENTS"
    else
        REMOTE_SHELL=yes bash -c "$8"
    fi
else
    [[ $# == 4 && $1 == builder@target && $2 == -p && $3 == 2222 ]]
    [[ $4 == "sudo -u owner "* ]]
    if grep -qx built-remote "$EVENTS"; then
        grep -qx pushed-local "$EVENTS"
        grep -qx built-later "$EVENTS"
        test -f "$ROOTS/0000000000/remote"
        test -f "$ROOTS/0000000001/later"
    fi
    if grep -qx built-dotted "$EVENTS"; then
        test -f "$ROOTS/0000000000/dotted"
    fi
    if [[ $4 == *" revoke "* ]]; then
        case $4 in
            *"$LOCAL_CLOSURE/activate-rs"*) echo revoke-local >>"$EVENTS" ;;
            *"$STORE-remote/activate-rs"*) echo revoke-remote >>"$EVENTS" ;;
            *) exit 97 ;;
        esac
    else
        [[ $4 == *" activate "* ]]
        case $4 in
            *"$LOCAL_CLOSURE/activate-rs"*) echo activate-local >>"$EVENTS" ;;
            *"$STORE-remote/activate-rs"*) echo activate-remote >>"$EVENTS" ;;
            *"$STORE-dotted/activate-rs"*) echo activate-dotted >>"$EVENTS" ;;
            *"$STORE-later/activate-rs"*)
                echo activate-later >>"$EVENTS"
                exit "${ACTIVATION_STATUS:-0}"
                ;;
            *) exit 97 ;;
        esac
    fi
fi
MOCK
} >mock-bin/ssh
chmod +x mock-bin/nix mock-bin/ssh
export PATH="$PWD/mock-bin:$PATH"

: >"$EVENTS"
if FAIL_BUILD=yes deploy --dry-activate --skip-checks --no-progress "$PIN#node" >fail.log 2>&1; then
    echo "Expected the remote build to fail" >&2
    exit 1
fi
grep 'intentional remote build failure' fail.log
grep 'Failed to build profile later on node node' fail.log
if grep -q '^activate-' "$EVENTS"; then
    echo "Activation ran before a successful build" >&2
    exit 1
fi
diff -u <(printf 'release-0000000000\nrelease-0000000001\n') <(grep '^release-' "$EVENTS")
test -z "$(ls -A "$ROOTS")"

: >"$EVENTS"
deploy --dry-activate --skip-checks --no-progress "$PIN#node" >success.log 2>&1
grep 'will be executed via sudo as' success.log
diff -u <(printf 'activate-local\nactivate-remote\nactivate-later\nrelease-0000000000\nrelease-0000000001\n') \
    <(grep -E '^(activate|release)-' "$EVENTS")
test -z "$(ls -A "$ROOTS")"

: >"$EVENTS"
if ACTIVATION_STATUS=1 deploy --magic-rollback false --skip-checks --no-progress "$PIN#node" >rollback.log 2>&1; then
    echo "Expected the last activation to fail" >&2
    exit 1
fi
grep 'rolled back to previous generation' rollback.log
diff -u <(printf 'activate-local\nactivate-remote\nactivate-later\nrevoke-local\nrevoke-remote\nrelease-0000000000\nrelease-0000000001\n') \
    <(grep -E '^(activate|revoke|release)-' "$EVENTS")
test -z "$(ls -A "$ROOTS")"

# An SSH transport failure leaves the affected root for inspection.
: >"$EVENTS"
if ACTIVATION_STATUS=255 deploy --dry-activate --skip-checks --no-progress "$PIN#node" >disconnect.log 2>&1; then
    echo "Expected the SSH connection to fail" >&2
    exit 1
fi
grep 'Retaining remote evaluation GC root /tmp/deploy-rs-root.0000000001' disconnect.log
diff -u <(printf 'release-0000000000\n') <(grep '^release-' "$EVENTS")
test -f "$ROOTS/0000000001/later"
rm -- "$ROOTS/0000000001/later"
rmdir -- "$ROOTS/0000000001"

: >"$EVENTS"
if deploy --dry-activate --no-progress "$PIN#node" >checks.log 2>&1; then
    echo "Expected remote evaluation without --skip-checks to fail" >&2
    exit 1
fi
grep 'remoteEval requires --skip-checks' checks.log
test ! -s "$EVENTS"

if deploy --dry-activate --skip-checks --remote-eval=false "$PIN#node.remote" >override.log 2>&1; then
    echo "Expected the CLI override to evaluate the remote profile on the controller" >&2
    exit 1
fi
grep 'controller forced remote path' override.log
test ! -s "$EVENTS"

# --groups filtering happens before the --skip-checks gate: a local-only
# group deployment must not be blocked by unrelated remoteEval profiles,
# and must not run any remote build.
: >"$EVENTS"
deploy --dry-activate --no-progress --groups local "$PIN#node" >groups.log 2>&1
diff -u <(printf 'activate-local\n') <(grep -E '^(activate|release)-' "$EVENTS")
if grep -q 'built-remote' "$EVENTS"; then
    echo "Remote profile was built during a local-only group deployment" >&2
    exit 1
fi
test -z "$(ls -A "$ROOTS")"

# Dotted (FQDN) node names are valid remoteEval selectors.
: >"$EVENTS"
deploy --dry-activate --skip-checks --no-progress "$PIN#\"example.com\".system" >dotted.log 2>&1
grep 'will be executed via sudo as' dotted.log
diff -u <(printf 'activate-dotted\nrelease-0000000000\n') \
    <(grep -E '^(activate|release)-' "$EVENTS")
test -z "$(ls -A "$ROOTS")"

# Uppercase hex is a ref, not a pinned rev, for Nix's github: fetcher.
UPPER_PIN='github:example/deploy/0123456789ABCDEF0123456789ABCDEF01234567'
: >"$EVENTS"
if deploy --dry-activate --skip-checks --no-progress "$UPPER_PIN#node" >uppercase.log 2>&1; then
    echo "Expected an uppercase-hex GitHub reference to be rejected" >&2
    exit 1
fi
grep 'remoteEval requires a github:OWNER/REPO/COMMIT' uppercase.log
test ! -s "$EVENTS"

# CLI-forced --remote-eval is validated before controller evaluation.
: >"$EVENTS"
if deploy --remote-eval --dry-activate --skip-checks --no-progress ".#node" >forced-unpinned.log 2>&1; then
    echo "Expected CLI-forced remoteEval with an unpinned flake to fail" >&2
    exit 1
fi
grep 'remoteEval requires a github:OWNER/REPO/COMMIT' forced-unpinned.log
test ! -s "$EVENTS"
