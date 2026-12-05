#!/usr/bin/env bash
# Setup development dependencies for reify.
# Idempotent — safe to re-run; skips already-installed components.
#
# Usage: ./scripts/setup-dev.sh
set -euo pipefail

info()  { printf '\033[1;34m[info]\033[0m  %s\n' "$*"; }
ok()    { printf '\033[1;32m[ok]\033[0m    %s\n' "$*"; }
warn()  { printf '\033[1;33m[warn]\033[0m  %s\n' "$*"; }
err()   { printf '\033[1;31m[error]\033[0m %s\n' "$*"; }

for arg in "$@"; do
    case "$arg" in
        -h|--help)
            sed -n '2,5p' "$0"
            exit 0
            ;;
        *)
            err "Unknown flag: $arg"
            exit 2
            ;;
    esac
done

need_sudo=false

# ---------- OS preflight ----------
#
# This script targets Ubuntu 24.04 LTS specifically: it uses apt, the
# FreeCAD PPA for OCCT 7.8, and Ubuntu-24.04 package names. Fail fast
# with a clear message on anything else, rather than half-installing and
# leaving the user to debug apt errors.

if [ ! -f /etc/os-release ]; then
    err "This script supports Ubuntu 24.04 only (no /etc/os-release found)."
    exit 1
fi
# shellcheck disable=SC1091
. /etc/os-release
if [ "${ID:-}" != "ubuntu" ] || [ "${VERSION_ID:-}" != "24.04" ]; then
    err "This script supports Ubuntu 24.04 only. Detected: ${PRETTY_NAME:-unknown}"
    err "Other distros aren't supported yet — please file an issue at"
    err "  https://github.com/purposeshape/purposeshape/issues"
    err "describing your platform if you'd like to help port it."
    exit 1
fi
ok "Ubuntu 24.04 detected"

# ---------- rustup + stable toolchain ----------

if command -v rustup &>/dev/null; then
    ok "rustup $(rustup --version 2>/dev/null | head -1 | awk '{print $2}')"
else
    if [ -d "$HOME/.rustup/toolchains" ] && ! command -v rustup &>/dev/null; then
        info "Toolchains exist but rustup binary missing — installing rustup"
    fi
    info "Installing rustup (stable toolchain)..."
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable
    ok "rustup installed"
fi

# Ensure cargo/rustup are on PATH for the rest of this script
export PATH="$HOME/.cargo/bin:$PATH"
# shellcheck disable=SC1091
[ -f "$HOME/.cargo/env" ] && source "$HOME/.cargo/env"

# ---------- clippy ----------

if cargo clippy --version &>/dev/null; then
    ok "clippy $(cargo clippy --version 2>/dev/null | awk '{print $2}')"
else
    info "Installing clippy..."
    rustup component add clippy
    ok "clippy installed"
fi

# ---------- System packages (apt) ----------

check_apt() {
    dpkg -s "$1" &>/dev/null
}

APT_PACKAGES=()

# C compiler + headers (needed for bindgen / cxx builds)
if ! check_apt gcc || ! check_apt libc6-dev; then
    APT_PACKAGES+=(build-essential)
fi

# libslvs (SolveSpace constraint solver)
if ! check_apt libslvs1-dev; then
    APT_PACKAGES+=(libslvs1-dev)
fi

# pkg-config (used by several build.rs scripts)
if ! command -v pkg-config &>/dev/null; then
    APT_PACKAGES+=(pkg-config)
fi

# clang (needed by bindgen for tree-sitter-cli build)
if ! command -v clang &>/dev/null; then
    APT_PACKAGES+=(clang)
fi

# cmake (used by scripts/build-manifold-deps.sh to build manifold's C++ libs
# ONCE into /opt/reify-deps/manifold — see that step below. Cargo no longer
# cmake-builds manifold per-worktree: a links-override in .cargo/config.toml
# links the prebuilt static libs instead.)
if ! command -v cmake &>/dev/null; then
    APT_PACKAGES+=(cmake)
fi

# Tauri 2 webview deps — required to build reify-gui on Linux.
# Without these, `cargo build -p reify-gui` fails with cryptic linker errors.
TAURI_DEPS=(
    libwebkit2gtk-4.1-dev
    libsoup-3.0-dev
    libjavascriptcoregtk-4.1-dev
    librsvg2-dev
    libxdo-dev
    libayatana-appindicator3-dev
    libssl-dev
)
for pkg in "${TAURI_DEPS[@]}"; do
    if ! check_apt "$pkg"; then
        APT_PACKAGES+=("$pkg")
    fi
done

# ---------- OCCT 7.8 (via FreeCAD PPA) ----------

occt_version_ok=false
if check_apt libocct-foundation-dev; then
    installed_ver=$(dpkg -s libocct-foundation-dev 2>/dev/null | grep '^Version:' | grep -oP '\d+\.\d+' | head -1)
    if [ "$installed_ver" = "7.8" ]; then
        occt_version_ok=true
        ok "OCCT $installed_ver"
    else
        warn "OCCT $installed_ver installed, need 7.8 — will upgrade via PPA"
    fi
fi

if ! $occt_version_ok; then
    # Add PPA if not already present
    if ! grep -rq "freecad-maintainers/occt-releases" /etc/apt/sources.list.d/ 2>/dev/null; then
        info "Adding FreeCAD OCCT PPA..."
        need_sudo=true
        sudo add-apt-repository -y ppa:freecad-maintainers/occt-releases
    fi
    APT_PACKAGES+=(
        libocct-foundation-dev
        libocct-modeling-algorithms-dev
        libocct-modeling-data-dev
        libocct-data-exchange-dev
    )
fi

if [ ${#APT_PACKAGES[@]} -gt 0 ]; then
    info "Installing apt packages: ${APT_PACKAGES[*]}"
    need_sudo=true
    sudo apt-get update -qq
    sudo apt-get install -y -qq "${APT_PACKAGES[@]}"
    ok "apt packages installed"
else
    ok "all apt packages present"
fi

# ---------- conda-forge env: gmsh + openvdb ----------
#
# Reify links libgmsh (FEA tet meshing, reify-kernel-gmsh) and libopenvdb
# (sparse SDF / voxel grids, reify-kernel-openvdb). Ubuntu's apt has stale
# versions (gmsh 4.12.1, openvdb 10.0.1); upstream is much fresher
# (4.15.2 / 13.0.0). conda-forge ships pre-built binaries at upstream-
# current with multi-platform support, so we use it for these two even
# on Ubuntu.
#
# Strategy:
#   - Probe for an existing conda-family installer (micromamba, mamba,
#     conda). If found, use it.
#   - Otherwise, install micromamba (single static binary, ~13 MB) into
#     /usr/local/bin.
#   - Create the env at /opt/reify-deps from environment.yml.
#   - Per-crate build.rs in reify-kernel-{gmsh,openvdb} embeds RPATH to
#     /opt/reify-deps/lib so libgmsh + libopenvdb + their transitive deps
#     (TBB, Imath, Blosc) resolve at runtime, scoped to just the crates that
#     need them (no global linker-cache change).
#   - build.rs scripts in reify-kernel-{gmsh,openvdb} probe
#     /opt/reify-deps/include for headers.

CONDA_BIN=""
for cmd in micromamba mamba conda; do
    if command -v "$cmd" &>/dev/null; then
        CONDA_BIN="$(command -v $cmd)"
        ok "$cmd $($cmd --version 2>/dev/null | head -1 | awk '{print $NF}')"
        break
    fi
done

if [ -z "$CONDA_BIN" ]; then
    info "Installing micromamba to /usr/local/bin..."
    need_sudo=true
    micromamba_tar="/tmp/micromamba.tar.bz2"
    if [ ! -f "$micromamba_tar" ]; then
        curl -fsSL "https://micro.mamba.pm/api/micromamba/linux-64/latest" -o "$micromamba_tar"
    fi
    sudo tar -xjf "$micromamba_tar" -C /usr/local bin/micromamba
    CONDA_BIN="/usr/local/bin/micromamba"
    ok "micromamba installed"
fi

# /opt/reify-deps owned by current user so env install doesn't need sudo.
if [ ! -d /opt/reify-deps ]; then
    info "Creating /opt/reify-deps (owned by $USER)..."
    need_sudo=true
    sudo mkdir -p /opt/reify-deps
    sudo chown -R "$USER:$USER" /opt/reify-deps
fi

# Detect whether the env already has the required versions.
if [ -f /opt/reify-deps/lib/libgmsh.so.4.15.2 ] \
    && [ -f /opt/reify-deps/lib/libopenvdb.so.13.0.0 ]; then
    ok "reify-deps env: gmsh 4.15.2 + openvdb 13.0.0"
else
    info "Creating reify-deps conda-forge env (gmsh=4.15.2 + openvdb=13.0.0)..."
    info "  This downloads ~150 MB on first install (~3-5 min)."
    "$CONDA_BIN" create -y -p /opt/reify-deps -f environment.yml
    ok "reify-deps env created"
fi

# Note: libgmsh + libopenvdb resolution is handled by per-crate RPATH (see
# crates/reify-kernel-{gmsh,openvdb}/build.rs); no global ld.so.conf.d wiring
# needed.

# ---------- sccache ----------

if command -v sccache &>/dev/null; then
    ok "sccache $(sccache --version 2>/dev/null | awk '{print $2}')"
else
    info "Installing sccache..."
    cargo install sccache --locked
    ok "sccache installed"
fi

# ---------- manifold prebuilt C++ libs ----------
#
# manifold is the one native kernel built from C++ source. Building it inside
# every worktree (clone + cmake + ~227 MB OUT_DIR, ~4× per worktree) made cold
# merge verifies overrun their timeouts. Instead, build it ONCE here into
# /opt/reify-deps/manifold/lib; a links-override in .cargo/config.toml then
# links the prebuilt static libs and skips the from-source build entirely —
# the same prebuilt contract OCCT / OpenVDB / gmsh already use. Idempotent;
# re-run after a `manifold-csg-sys` pin bump (the verify guard catches drift).

info "Building manifold prebuilt C++ libs (one-time; ~5-10 min cold, fast on re-run)..."
"$(dirname "${BASH_SOURCE[0]}")/build-manifold-deps.sh"
ok "manifold prebuilt libs ready at /opt/reify-deps/manifold/lib"

# ---------- warm-lane CoW pool volume (opt-in, orchestrator host only) ----------
#
# The warm-lane pool (docs/prds/warm-lane-pool-cow-seeding.md) is a 4096 GiB
# XFS-reflink loopback volume used by the orchestrator to reset worktrees via
# CoW clones rather than full git checkouts.  It is NOT a build dependency —
# every contributor build works without it — so provisioning is NEVER run
# unconditionally.  The orchestrator host opts in once by setting:
#
#   REIFY_PROVISION_WARM_LANES=1 ./scripts/setup-dev.sh
#
# Failure is non-fatal: a warn is printed and setup-dev continues.
# The script is idempotent and safe to re-run.

if [ "${REIFY_PROVISION_WARM_LANES:-}" = "1" ]; then
    info "Provisioning warm-lane CoW pool volume (REIFY_PROVISION_WARM_LANES=1)..."
    if "$(dirname "${BASH_SOURCE[0]}")/provision-warm-lane-fs.sh"; then
        ok "warm-lane volume provisioned"
    else
        warn "warm-lane provisioning failed (see above) — non-fatal, continuing setup"
    fi
    # Boot-persistence: install the oneshot systemd unit + orchestrator drop-in so
    # provisioning is re-run at boot and the orchestrator is ordered after it
    # (DA5: Wants=reify-warm-lane.service + After=reify-warm-lane.service in the
    # drop-in, fail-open — a missing/failed mount degrades to the cold path).
    if "$(dirname "${BASH_SOURCE[0]}")/install-warm-lane-units.sh"; then
        ok "warm-lane boot-persistence units installed"
    else
        warn "warm-lane unit install failed (see above) — non-fatal, continuing setup"
    fi
else
    info "Skipping warm-lane volume provisioning (set REIFY_PROVISION_WARM_LANES=1 to enable)"
fi

# ---------- git-hooks gate: core.hooksPath flap immunity ----------
#
# The landing gate (hooks/reference-transaction tripwire + hooks/pre-commit
# .task stripper + hooks/pre-merge-commit verify) is reached via
# `core.hooksPath = hooks` (relative — dark-factory's create_worktree asserts
# it). Two actors fight over that one key in the SHARED .git/config: dark-factory
# writes `hooks`, while Claude Code's worktree feature rewrites it to the
# absolute <repo>/.git/hooks (git's inert samples dir) on every worktree enter
# and never restores it — silently darkening the gate until the next worktree
# creation flips it back. Rather than police the value, make it irrelevant:
# point the common .git/hooks at the versioned hooks/ dir, so BOTH `hooks`
# (relative, per-worktree) and `<repo>/.git/hooks` (absolute) resolve to the
# real gate. Idempotent. See CLAUDE.md "Landing on main".

info "Wiring .git/hooks -> hooks/ (core.hooksPath flap immunity)..."
if git rev-parse --git-common-dir &>/dev/null; then
    _common_dir="$(cd "$(git rev-parse --git-common-dir)" && pwd)"
    _hooks_link="$_common_dir/hooks"
    if [ -L "$_hooks_link" ] && [ "$(readlink "$_hooks_link")" = "../hooks" ]; then
        ok ".git/hooks already linked to ../hooks"
    else
        if [ -L "$_hooks_link" ]; then
            rm -f "$_hooks_link"
        elif [ -d "$_hooks_link" ]; then
            rm -rf "$_hooks_link.sample-bak"
            mv "$_hooks_link" "$_hooks_link.sample-bak"
        else
            # Stray non-symlink, non-directory file (e.g. a plain file left behind).
            # Remove it gracefully rather than letting ln fail and abort all of setup-dev.sh.
            warn ".git/hooks is a stray non-symlink file — removing it to relink"
            rm -f "$_hooks_link"
        fi
        ln -s ../hooks "$_hooks_link"
        ok ".git/hooks -> ../hooks (gate immune to core.hooksPath value)"
    fi
    unset _common_dir _hooks_link
else
    warn "not a git work tree — skipping .git/hooks wiring"
fi

# ---------- main-gate worktree config isolation ----------
#
# Enables extensions.worktreeConfig and seeds this worktree's config.worktree
# with core.hooksPath=hooks so the landing gate (hooks/reference-transaction,
# hooks/pre-commit, hooks/pre-merge-commit) stays live even when Claude Code
# rewrites the SHARED .git/config core.hooksPath on every worktree enter.
# Idempotent. See CLAUDE.md "Landing on main" for rationale.

info "Seeding per-worktree core.hooksPath via extensions.worktreeConfig..."
"$(dirname "${BASH_SOURCE[0]}")/setup-main-gate-worktree-config.sh"
ok "main-gate worktree config seeded (config.worktree core.hooksPath=hooks)"

# ---------- git rerere disarm ----------
#
# Every warm lane shares ONE unlocked rr-cache, so a resolution recorded by one
# task can be auto-staged into an unrelated task's merge.  Re-run every setup:
# git's rerere.enabled default is -1 ("enabled iff rr-cache/ exists"), so LOSING
# the explicit false silently re-arms the fleet.  Idempotent; never prunes
# rr-cache.  Mechanism and recovery:
# docs/notes/git-rerere-shared-worktree-hazard.md.
#
# EXIT-CODE CONTRACT — normative in the header of scripts/git-rerere-guard.sh;
# read it there before touching the branch below.  In short: the shared-config
# write is the success criterion here, not a globally clean verdict, so 2 is
# advisory (something out of `arm`'s --local reach) and must not abort the rest
# of setup — and the branch is `0 | 2 | *`, never a closed set {0,1,2}.

info "Disabling git rerere repo-wide (shared rr-cache hazard)..."
_rerere_arm_rc=0
"$(dirname "${BASH_SOURCE[0]}")/git-rerere-guard.sh" arm || _rerere_arm_rc=$?
if [ "$_rerere_arm_rc" -eq 0 ]; then
    ok "git rerere disarmed (rerere.enabled=false, rerere.autoupdate=false)"
elif [ "$_rerere_arm_rc" -eq 2 ]; then
    warn "shared config pinned, but rerere is still armed — or unverifiable — in a scope"
    warn "  'arm' cannot reach (another lane's config.worktree, or one it cannot read)"
    warn "  run 'scripts/git-rerere-guard.sh check' — it names the worktree either way"
    warn "  see docs/notes/git-rerere-shared-worktree-hazard.md"
else
    err "git-rerere-guard.sh arm failed (exit $_rerere_arm_rc)"
    exit 1
fi
unset _rerere_arm_rc

# ---------- build-accelerator systemd --user services ----------
#
# Build infra installed as systemd --user units so it survives reboots and
# does NOT silently revert to defaults (a depleted/un-tuned default once pinned
# the orchestrator's merge verifies to -j1 with idle cores):
#   * sccache.service              — sccache server with a tuned cache cap. The
#                                    10 GiB default is far too small for the
#                                    orchestrator's back-to-back full-workspace
#                                    verifies across worktrees; a single
#                                    target/debug is ~60-80 GiB.
#   * reify-jobserver.service      — shared 32-token cargo jobserver FIFO so
#                                    concurrent verifies don't oversubscribe
#                                    cores. PartOf=orchestrator-reify.service
#                                    re-seeds it whenever the orchestrator
#                                    restarts (a restart SIGKILLs in-flight
#                                    rustc, each permanently leaking its token).
#   * reify-jobserver-canary.{service,timer} — generated but NOT auto-enabled;
#                                    the legacy canary targets the defunct single
#                                    /tmp/reify-jobserver FIFO and would
#                                    restart-loop the dual-pool daemon each tick.
#                                    The gamma task will rewrite and re-enable it
#                                    for the dual-FIFO (/tmp/reify-jobserver-merge
#                                    + /tmp/reify-jobserver-task) pools.
#
# Cache size overridable via REIFY_SCCACHE_SIZE (default 500G; raised from 100G
# per task 7425 — the workstation's 100G cap was continuously LRU-evicting
# across ~240 worktrees with 1.8 TB free on the volume). Skipped when no
# systemd --user bus is available (e.g. CI).

install_build_services() {
    local unit_dir="$HOME/.config/systemd/user"
    local sccache_bin="$HOME/.cargo/bin/sccache"
    local repo_dir size jobserver_dir main_checkout
    repo_dir="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
    size="${REIFY_SCCACHE_SIZE:-500G}"
    mkdir -p "$unit_dir"

    # ---- HOST-GLOBAL ExecStart pinning (task 5888) --------------------------
    # $unit_dir is host-global: a unit written here outlives whatever checkout
    # installed it.  setup-dev.sh is routinely run from a warm-lane worktree
    # (/home/leo/src/warm-lanes/worktrees/_lane-N), so a ${repo_dir}-derived
    # ExecStart pins the jobserver units at a path that vanishes the moment
    # that lane is reclaimed and re-seeded: every subsequent start then fails
    # with status=203/EXEC, the dual-pool jobserver never comes up, and every
    # verify silently fails open to a private -j(nproc) — silently, because
    # nothing Requires= these units.  Host convention is therefore that a
    # host-global unit names the stable MAIN checkout; see the inline notes on
    # deploy/systemd/reify-warm-lane{,-gc}.service (#4720) and the identical
    # fix shape in scripts/setup-agent-cache-redirect.sh's install_boot_unit().
    #
    # ONLY the two jobserver ExecStarts (and the chmod that makes exactly those
    # two executables runnable) are pinned.  sccache.service's ExecStart is
    # $HOME/.cargo/bin/sccache — already checkout-independent — and every
    # PER-WORKTREE call site in this script (hooks wiring, the debug port, the
    # .cargo config, the warm-lane FS, the agent cache redirect) must stay
    # relative to the INVOKING checkout or running from a lane would provision
    # the wrong tree.  Do not widen this.
    jobserver_dir="$repo_dir"
    main_checkout=""
    if [ -r "$repo_dir/scripts/lib_main_checkout.sh" ]; then
        # shellcheck source=scripts/lib_main_checkout.sh
        . "$repo_dir/scripts/lib_main_checkout.sh" || true
    fi
    if declare -F reify_main_checkout >/dev/null 2>&1; then
        main_checkout="$(reify_main_checkout "$repo_dir" 2>/dev/null || true)"
    fi
    # A resolved path is not enough: it must actually HOLD the executables, or
    # we would pin a unit at a silently dead ExecStart.  Falling back to the
    # invoking copy (and saying so) keeps a contributor clone with no main
    # checkout working — same posture as install_boot_unit() in
    # scripts/setup-agent-cache-redirect.sh.
    if [ -n "$main_checkout" ] \
        && [ -x "$main_checkout/scripts/jobserver-balancer.py" ] \
        && [ -x "$main_checkout/scripts/jobserver-canary.sh" ]; then
        jobserver_dir="$main_checkout"
    else
        # Deliberately NOT gated on `[ "$main_checkout" != "$repo_dir" ]`.  When
        # the invoking checkout IS the main one but the two scripts are missing
        # or non-executable there, the units are still about to be pinned at a
        # tree that cannot run them — the exact 203/EXEC failure this block
        # exists to prevent — so it must be reported, not silently fallen
        # through.  This is also the ONE branch whose guard being wrong
        # re-creates the original defect, so it says so out loud; B6 in
        # tests/infra/test_host_global_unit_pinning.sh asserts both the pin and
        # this warn.
        warn "no executable jobserver scripts at the stable main checkout (${main_checkout:-<unresolved>})"
        warn "  — pinning the host-global jobserver units at the invoking checkout: $repo_dir"
    fi

    cat > "$unit_dir/sccache.service" <<EOF
[Unit]
Description=sccache build cache server (${size} cap, systemd-monitored) for reify verify/builds
Documentation=https://github.com/mozilla/sccache
After=network.target
Before=orchestrator-reify.service

[Service]
# Type=simple + Restart=always: systemd OWNS the foreground server process, so a
# crashed/OOM'd server is restarted BY SYSTEMD carrying this Environment (the ${size}
# cap + no idle timeout) — NOT silently respawned at sccache's 10G default by the next
# cargo client. That respawn-at-default was the 2026-06-08 regression: the old
# Type=oneshot daemon died, a client started a replacement without SCCACHE_CACHE_SIZE,
# and the cap sat at 10G for days (LRU-thrashing the debug+release working set).
# SCCACHE_START_SERVER=1 + SCCACHE_NO_DAEMON=1 run the server in the FOREGROUND so
# systemd can monitor it; a daemonized \`--start-server\` detaches and escapes Restart=.
Type=simple
Environment=SCCACHE_CACHE_SIZE=${size}
Environment=SCCACHE_IDLE_TIMEOUT=0
Environment=SCCACHE_START_SERVER=1
Environment=SCCACHE_NO_DAEMON=1
ExecStartPre=-${sccache_bin} --stop-server
ExecStart=${sccache_bin}
Restart=always
RestartSec=2

[Install]
WantedBy=default.target
EOF

    cat > "$unit_dir/reify-jobserver.service" <<EOF
[Unit]
Description=Dual-pool cargo jobserver custodian (merge + task FIFOs, pressure-reactive load-aware admission) for reify orchestrator
# PartOf= re-seeds both pools when the orchestrator restarts (a restart SIGKILLs
# in-flight verify rustc, each permanently losing the FIFO token it held).
# Inert if orchestrator-reify.service isn't installed.
PartOf=orchestrator-reify.service

[Service]
Type=simple
# Remove stale FIFOs, owner stamps, and the pressure-reservoir state file so
# the daemon starts clean (it recreates the FIFOs and stamps and publishes
# held_back=0 on startup).  Stale held_back must not mask a real token leak
# on restart (PRD canary §C2); a stale owner stamp must not survive a clean
# restart either, or verify.sh's liveness probe (task 5146) would trust a
# leftover pid from the previous incarnation.  The ".owner.tmp" paths catch
# write_owner_stamp()'s tmp+rename sidecar in case a prior incarnation
# crashed mid-write (rare, best-effort — see jobserver-balancer.py).
ExecStartPre=-/bin/rm -f /tmp/reify-jobserver-merge /tmp/reify-jobserver-task /tmp/reify-jobserver-held-back /tmp/reify-jobserver-merge.owner /tmp/reify-jobserver-task.owner /tmp/reify-jobserver-merge.owner.tmp /tmp/reify-jobserver-task.owner.tmp
ExecStart=${jobserver_dir}/scripts/jobserver-balancer.py
ExecStopPost=/bin/rm -f /tmp/reify-jobserver-merge /tmp/reify-jobserver-task /tmp/reify-jobserver-held-back /tmp/reify-jobserver-merge.owner /tmp/reify-jobserver-task.owner /tmp/reify-jobserver-merge.owner.tmp /tmp/reify-jobserver-task.owner.tmp
Restart=on-failure
RestartSec=2

[Install]
WantedBy=default.target
EOF

    cat > "$unit_dir/reify-jobserver-canary.service" <<EOF
[Unit]
Description=Re-seed the dual-pool cargo jobserver (merge+task FIFOs) if tokens have leaked — idle-only, C2 sum<nproc check

[Service]
Type=oneshot
ExecStart=${jobserver_dir}/scripts/jobserver-canary.sh
StandardOutput=journal
StandardError=journal
EOF

    cat > "$unit_dir/reify-jobserver-canary.timer" <<'EOF'
[Unit]
Description=Periodic cargo jobserver depletion check (every 5 min)

[Timer]
OnBootSec=300
OnUnitActiveSec=300
AccuracySec=15s

[Install]
WantedBy=timers.target
EOF

    # Same tree the two ExecStarts above name — not necessarily the invoking one.
    # When the main-checkout pin was taken this is a MODE-BIT no-op by
    # construction (the -x guard above already required both executable there),
    # so it never silently mutates another worktree.
    #
    # NON-FATAL on purpose.  "No-op" covers the mode bits, NOT chmod(2)'s
    # ownership requirement: chmod fails EPERM if $jobserver_dir is owned by
    # another uid, and EROFS on a read-only mount.  This file runs under
    # `set -euo pipefail`, so an unguarded failure here would abort
    # install_build_services AFTER all four units are already written but
    # BEFORE daemon-reload/enable — leaving stale, unreloaded units on disk,
    # which is a worse end state than a warned-about un-chmod'ed script.
    chmod +x "$jobserver_dir/scripts/jobserver-canary.sh" \
             "$jobserver_dir/scripts/jobserver-balancer.py" \
        || warn "could not chmod +x the jobserver scripts under $jobserver_dir — leaving their existing modes"
    systemctl --user daemon-reload
    # γ/4517 rewrote jobserver-canary.sh for the dual-FIFO pools; η/4521
    # validated the end-to-end acceptance criteria before landing.  The C2
    # canary timer is now live.
    systemctl --user enable --now sccache.service reify-jobserver.service reify-jobserver-canary.timer
}

if systemctl --user show-environment &>/dev/null; then
    info "Installing build-accelerator services (sccache ${REIFY_SCCACHE_SIZE:-500G} + cargo jobserver + leak canary)..."
    if install_build_services; then
        ok "build-accelerator services installed, enabled & started"
    else
        warn "build-accelerator service install hit an error (see above) — non-fatal"
    fi
else
    warn "no systemd --user bus — skipping build-accelerator service install"
fi

# ---------- jcodemunch index-warming units ----------
#
# A daily oneshot + timer that keeps the reify code index current with the
# canonical checkout, so jcodemunch queries never answer from a stale tree.
#
# Deliberately OUTSIDE the REIFY_PROVISION_WARM_LANES block above, and installed
# by its own script rather than by install-warm-lane-units.sh: index freshness is
# wanted on every dev host, not only on hosts that provision warm lanes, and
# gating it behind that flag would leave a developer who never sets it querying a
# silently stale index.
#
# No bus guard needed here — the installer fail-opens on a bus-less host itself.
if "$(dirname "${BASH_SOURCE[0]}")/install-jcodemunch-index-units.sh"; then
    ok "jcodemunch index-warming units installed"
else
    warn "jcodemunch index-unit install failed (see above) — non-fatal, continuing setup"
fi

# ---------- cargo-nextest ----------
#
# scripts/verify.sh runs the non-OCCT workspace test tail through nextest (one
# global pool over hundreds of test binaries). verify.sh falls back to plain
# `cargo test` when nextest is absent, so this is a performance dependency, not
# a hard one — but the orchestrator/hook fast path expects it present.

if cargo nextest --version &>/dev/null; then
    ok "cargo-nextest $(cargo nextest --version 2>/dev/null | head -1 | awk '{print $2}')"
else
    info "Installing cargo-nextest..."
    cargo install cargo-nextest --locked
    ok "cargo-nextest installed"
fi

# ---------- tree-sitter-cli ----------
# Tested with tree-sitter-cli 0.26.8 (tests/infra/test_tree_sitter_abi_pin.sh).
# The install below deliberately carries NO version pin: both generators
# (scripts/tree-sitter-generate.sh and tree-sitter-reify/build.rs) pass
# `--abi 14`, the newest ABI the workspace's tree-sitter = "0.24" runtime loads,
# so a newer CLI that defaults to ABI 15 (0.25+, issue #1) still emits a
# loadable parser.

if command -v tree-sitter &>/dev/null; then
    ok "tree-sitter $(tree-sitter --version 2>/dev/null | awk '{print $2}')"
else
    info "Installing tree-sitter-cli..."
    # bindgen needs gcc include path for stdbool.h on some systems
    gcc_include=$(find /usr/lib/gcc -name stdbool.h -printf '%h\n' 2>/dev/null | head -1)
    if [ -n "$gcc_include" ]; then
        BINDGEN_EXTRA_CLANG_ARGS="-I$gcc_include" cargo install tree-sitter-cli --locked
    else
        cargo install tree-sitter-cli --locked
    fi
    ok "tree-sitter-cli installed"
fi

# ---------- Node.js + npm ----------

if command -v node &>/dev/null && command -v npm &>/dev/null; then
    ok "node $(node --version), npm $(npm --version)"
else
    err "node/npm not found. Install Node.js 20+ (e.g. via nvm or nodesource)."
    exit 1
fi

# ---------- GUI dependencies (npm ci) ----------

if [ -d gui ] && [ -f gui/package-lock.json ]; then
    info "Installing GUI npm dependencies..."
    (cd gui && npm ci --ignore-scripts)
    ok "gui npm packages"
fi

# gui/sidecar is its own package (gui/'s workspaces cover only packages/*); build-sidecar.sh refuses without it.
if [ -f gui/sidecar/package-lock.json ]; then
    info "Installing GUI sidecar npm dependencies..."
    (cd gui/sidecar && npm ci --ignore-scripts)
    ok "gui/sidecar npm packages"
fi

# ---------- canonical-build-path cargo trampoline ----------
#
# Puts the cargo trampoline first on login shells' and systemd --user units'
# PATH (see the installer's header and CLAUDE.md "Canonical build path").
# Non-fatal: without it cargo simply builds at the real path.
if "$(dirname "${BASH_SOURCE[0]}")/install-canon-trampoline.sh"; then
    ok "canonical-build-path cargo trampoline installed"
else
    warn "cargo trampoline install failed (see above) — non-fatal, continuing setup"
fi

# ---------- Verification ----------

info "Running verification build (cargo check)..."
"$(dirname "${BASH_SOURCE[0]}")/canon_run.py" cargo check --workspace 2>&1
ok "cargo check passed"

# ---------- agent toolchain-cache redirect (landlock sandbox) ----------
#
# Task 5332 sandboxes three orchestrator agent roles (implementer, debugger,
# simple_task) with landlock and redirects their CARGO_HOME / npm_config_cache
# to /tmp/reify-agent-cargo-home and /tmp/reify-agent-npm-cache via a
# `role_env_overrides` block in dark-factory-orchestrator.yaml.  /tmp is forced,
# not chosen: dark-factory's compute_write_set() grants no ~/.cargo / ~/.npm
# carve-out, so /tmp is the one host-global writable root a static yaml value
# can name.  That upstream gap is dark_factory:3162.
#
# Left unprovisioned, those redirect dirs start EMPTY, which costs twice: the
# first dependency-touching agent run after every boot re-downloads the
# crates.io index and the whole dep tree on a live task's critical path, and a
# second full copy of both caches then accumulates under /tmp alongside the
# never-shared ~/.cargo / ~/.npm originals.
#
# setup-agent-cache-redirect.sh closes that with three steps, of which the last
# two cover DIFFERENT systemd-tmpfiles mechanisms and neither substitutes for
# the other: a hardlink pre-seed; `x` lines in /etc/tmpfiles.d that exclude the
# dirs from the AGE-CLEAN pass (systemd-tmpfiles-clean.timer, which otherwise
# deletes individual files out of a live cache while the orchestrator stays up);
# and a --user oneshot that re-seeds after the boot-time `D /tmp` REMOVE pass,
# which `x` does not cover.
#
# Invoked unconditionally rather than behind an opt-in: the point of the
# exclusion is that a rebuilt host does not silently lose it, and an env var is
# exactly what a rebuilt host forgets to set.  Every failure path inside the
# script is a warn-and-continue (no source caches on a fresh contributor
# machine, no sudo, no --user bus, cross-device /tmp), and the call site is
# non-fatal too.
#
# PLACEMENT IS LOAD-BEARING: this script SEEDS FROM ~/.cargo and ~/.npm, so it
# must run after the steps that populate them, not merely after the ones that
# mention cargo.  On a fresh contributor machine or a rebuilt host `~/.npm` does
# not exist at all until the `npm ci` above creates it, and ~/.cargo holds only
# the toolchain until `cargo check --workspace` has fetched the dep tree.  Run
# any earlier and the one invocation whose whole job is to make the redirect
# warm seeds almost nothing and warns "NOTHING was seeded" — invisibly on this
# host, where both caches are already warm, and only on a host rebuild.  The two
# steps it depends on are therefore directly above it: `GUI dependencies (npm
# ci)` (populates ~/.npm/_cacache) and `Verification` (cargo check --workspace,
# which populates ~/.cargo/registry).  It sits BEFORE the smoke test rather than
# at the very end so a smoke-test failure's `exit 1` cannot skip it.

info "Provisioning the agent toolchain-cache redirect (/tmp pre-seed + tmpfiles exclusion)..."
if "$(dirname "${BASH_SOURCE[0]}")/setup-agent-cache-redirect.sh"; then
    ok "agent toolchain-cache redirect provisioned"
else
    warn "agent cache redirect provisioning failed (see above) — non-fatal, continuing setup"
fi

# ---------- Smoke test ----------
#
# Build the release CLI and run it against the simplest example. This
# catches link-time problems (OCCT, tree-sitter) that `cargo check` misses,
# and gives the user a known-good first command to copy.

info "Building release CLI for smoke test (this may take 5-15 min on first run)..."
"$(dirname "${BASH_SOURCE[0]}")/canon_run.py" cargo build --release -p reify-cli
ok "release binary at target/release/reify"

info "Smoke test: reify check examples/m5_geometry.ri"
if ./target/release/reify check examples/m5_geometry.ri; then
    ok "smoke test passed"
else
    err "smoke test FAILED — please file an issue at"
    err "  https://github.com/purposeshape/purposeshape/issues"
    err "with the output above and your platform info (uname -a, lsb_release -a)."
    exit 1
fi

echo
ok "Development environment ready."
echo
echo "Try these next:"
echo "  ./target/release/reify build examples/m5_geometry.ri -o /tmp/flange.step"
echo "  scripts/run-gui.sh examples/m5_geometry.ri"
echo
echo "More: docs/getting-started.md"
