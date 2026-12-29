#!/usr/bin/env bash
# Drives the release build of hord in a private tmux server, so that screens can be captured.
set -euo pipefail

SESSION=hord-test
REPOSITORY=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
BINARY="$REPOSITORY/target/release/hord"
# A fixed place, so that a test can put hord/config.toml in it before `start`. It outlives `stop`,
# so that a test can check what is remembered between runs.
TEMPORARY="${TMPDIR:-/tmp}"
TEST_HOME="${TEMPORARY%/}/hord-tui-test-$(id -u)"

usage() {
    cat >&2 <<EOF
Usage:
  scripts/tui.sh start [hord args…]   start the release build, 120x40
  scripts/tui.sh keys Enter C-c j     send named keys
  scripts/tui.sh type 'select 1;'     send literal text
  scripts/tui.sh screen               print the current screen
  scripts/tui.sh stop                 end the session

XDG_CONFIG_HOME is $TEST_HOME/config
XDG_STATE_HOME  is $TEST_HOME/state
EOF
    exit 2
}

run_tmux() {
    tmux -L "$SESSION" "$@"
}

start() {
    if [[ ! -x $BINARY ]]; then
        echo "$BINARY does not exist; run: cargo build --release" >&2
        exit 1
    fi
    stop
    mkdir -p "$TEST_HOME/config/hord" "$TEST_HOME/state"
    chmod 700 "$TEST_HOME"
    # Replaces the user's tmux.conf. The pane stays after hord exits, to show what it printed. The
    # format is empty because tmux scrolls the first line away to make room for its own message.
    printf '%s\n' \
        'set -g status off' \
        'set -g remain-on-exit on' \
        "set -g remain-on-exit-format ''" \
        'set -g default-terminal tmux-256color' \
        'set -s escape-time 0' >"$TEST_HOME/tmux.conf"
    run_tmux -f "$TEST_HOME/tmux.conf" new-session -d -s "$SESSION" -x 120 -y 40 \
        env XDG_CONFIG_HOME="$TEST_HOME/config" XDG_STATE_HOME="$TEST_HOME/state" \
        "$BINARY" "$@"
}

stop() {
    run_tmux kill-server 2>/dev/null || true
}

send_text() {
    local text=$1
    # tmux reads a trailing `;` as its own command separator, even with -l.
    if [[ $text == *';' ]]; then
        text="${text%;}\\;"
    fi
    run_tmux send-keys -t "$SESSION" -l -- "$text"
}

command=${1:-}
[[ $# -gt 0 ]] && shift
case $command in
    start) start "$@" ;;
    keys) [[ $# -gt 0 ]] || usage; run_tmux send-keys -t "$SESSION" "$@" ;;
    type) [[ $# -eq 1 ]] || usage; send_text "$1" ;;
    screen) run_tmux capture-pane -p -t "$SESSION" ;;
    stop) stop ;;
    *) usage ;;
esac
