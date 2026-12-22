#!/usr/bin/env bash
#
# hs-shots.sh - take real screenshots of gitextrust in a PRIVATE headless sway.
# Runs ON the desktop machine (nobara-pc) over ssh; never touches the user's real session.
# Copy it there with scp, run it with ./hs-shots.sh run (see CLAUDE.md, "Visual testing").
#
# Modelled on the user's own headless sway rig in ~/GIT/simple-screensharing/client/scripts/
# (hs-lib.sh, hs-rig.sh, hs-drive.sh, hs-vptr.c): a private XDG_RUNTIME_DIR, sway with WLR_BACKENDS=headless, absolute
# WAYLAND_DISPLAY, wtype with an F13 warm-up key, a held virtual keyboard, clicks through sway's
# own seat cursor (`swaymsg seat - cursor set/press`) plus hs-vptr.c (a virtual pointer so the seat
# grows a pointer capability). Nothing from the real desktop (WAYLAND_DISPLAY, DISPLAY, D-Bus) is
# reused.
#
# Usage (on nobara):   hs-shots.sh run            full capture sequence, then tear down
#                      hs-shots.sh up             start sway and the held keyboard (no app)
#                      hs-shots.sh app [PATH]     start gitextrust (kills a previous one)
#                      hs-shots.sh shot NAME [WINDOW]   window-only grab -> $SHOTS/NAME.png
#                      hs-shots.sh full NAME      whole-output grab
#                      hs-shots.sh key ...        wtype args (F13 warm-up added)
#                      hs-shots.sh rep KEY N      press KEY N times, 250 ms apart
#                      hs-shots.sh click X Y [WINDOW]   focus the window, click, window-relative
#                      hs-shots.sh drag X1 Y1 X2 Y2 [WINDOW]   press at 1, move to 2, release
#                      hs-shots.sh kbd up|down    the held virtual keyboard (`up` starts it)
#                      hs-shots.sh info           list the windows: index, size, title
#                      hs-shots.sh down           tear everything down
# WINDOW: an index from `info` (0, the default, is the main window; then in the order they opened)
# or a part of the title, e.g. "File History" or "Blame". All windows share the app_id.
# Env: GX_HS_NAME (instance name, default gx-hs: runs with different names do not collide),
#      GX_BIN (default ~/.local/bin/gitextrust), GX_REPO, SCRATCH (~/.cache/gitextrust-$GX_HS_NAME),
#      SHOTS (default $SCRATCH/shots), VPTR_SRC (dir with hs-vptr.c + hs-vptr-protocol.xml),
#      GX_CLICK_START / GX_CLICK_HELP / GX_CLICK_ABOUT: "x y" window-relative click points.
set -u
GX_HS_NAME="${GX_HS_NAME:-gx-hs}"
# It names directories that get removed: no slashes, no dots.
[[ "$GX_HS_NAME" =~ ^[A-Za-z0-9_-]+$ ]] || { echo "[hs-shots] ERROR: bad GX_HS_NAME: $GX_HS_NAME" >&2; exit 2; }
SCRATCH="${SCRATCH:-$HOME/.cache/gitextrust-$GX_HS_NAME}"
SHOTS="${SHOTS:-$SCRATCH/shots}"
GX_BIN="${GX_BIN:-$HOME/.local/bin/gitextrust}"
GX_REPO="${GX_REPO:-$HOME/GIT/stGeoARgen}"
VPTR_SRC="${VPTR_SRC:-$HOME/GIT/simple-screensharing/client/scripts}"
RT="/run/user/$(id -u)/$GX_HS_NAME"
ENVF="$SCRATCH/hs.env"
PIDS="$SCRATCH/hs.pids"
log() { echo "[hs-shots] $*" >&2; }
die() { log "ERROR: $*"; exit 1; }
mkdir -p "$SCRATCH/tmp" "$SHOTS"
export TMPDIR="$SCRATCH/tmp"   # gcc's and the shell's temporary files stay out of /tmp
# Without a terminal on stdin, rm never asks.
remove_dirs() { local d; for d in "$@"; do [ -d "$d" ] && rm -r -- "$d" </dev/null; done; return 0; }

rig_env() {   # point every tool at the PRIVATE desktop
  export XDG_RUNTIME_DIR="$RT" SWAYSOCK="$RT/sway.sock" WINIT_UNIX_BACKEND=wayland
  export WAYLAND_DISPLAY="$(compgen -G "$RT/wayland-[0-9]" | head -1)"
  export XDG_CONFIG_HOME="$SCRATCH/config" XDG_DATA_HOME="$SCRATCH/data" XDG_CACHE_HOME="$SCRATCH/cache"
  unset DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
  [[ "$WAYLAND_DISPLAY" == "$RT"/wayland-* && -S "$WAYLAND_DISPLAY" ]] || die "not pointed at the private sway"
}
spawn() { local n="$1"; shift; setsid "$@" >"$SCRATCH/$n.log" 2>&1 </dev/null & echo "$n $!" >>"$PIDS"; }
pid_of() { awk -v n="$1" '$1==n{p=$2} END{print p}' "$PIDS" 2>/dev/null; }
kill_group() {   # kill_group NAME: only the process group we started (pgid == setsid leader pid)
  local p; p="$(pid_of "$1")"; [[ -n "$p" ]] || return 0
  kill -TERM -- "-$p" 2>/dev/null; for _ in 1 2 3 4 5 6 7 8; do kill -0 "$p" 2>/dev/null || break; sleep 0.25; done
  kill -KILL -- "-$p" 2>/dev/null; return 0
}
down() {
  [[ -f "$PIDS" ]] && for n in app kbd vptr sway; do kill_group $n; done
  : >"$PIDS" 2>/dev/null; remove_dirs "$RT"; return 0
}
wait_for() { local s="$1"; shift; for ((i=0;i<s*5;i++)); do "$@" >/dev/null 2>&1 && return 0; sleep 0.2; done; return 1; }

# Headless sway has a keyboard only while a wtype runs, so between runs no window has the keyboard
# focus and the app sees no focus changes. This one is held for an hour (restart: kbd down, kbd up).
kbd() {   # kbd up|down
  case "$1" in
    up) rig_env
        [[ -n "$(pid_of kbd)" ]] && kill -0 "$(pid_of kbd)" 2>/dev/null && return 0
        sed -i '/^kbd /d' "$PIDS"; spawn kbd wtype -k F13 -s 3600000; sleep 1 ;;
    down) kill_group kbd; sed -i '/^kbd /d' "$PIDS" ;;
    *) die "kbd up|down" ;;
  esac
}

# A drag needs its own pointer client: press, move in steps, release (output coordinates).
build_drag() {
  cat >"$SCRATCH/bin/hs-drag.c" <<'C'
#include <stdlib.h>
#include <string.h>
#include <unistd.h>
#include <wayland-client.h>
#include "hs-vptr-protocol.h"
static struct zwlr_virtual_pointer_manager_v1 *mgr;
static struct wl_seat *seat;
static void on_global(void *d, struct wl_registry *r, uint32_t name, const char *iface, uint32_t ver) {
  (void)d; (void)ver;
  if (!strcmp(iface, zwlr_virtual_pointer_manager_v1_interface.name))
    mgr = wl_registry_bind(r, name, &zwlr_virtual_pointer_manager_v1_interface, 1);
  else if (!strcmp(iface, "wl_seat") && !seat) seat = wl_registry_bind(r, name, &wl_seat_interface, 1);
}
static void on_remove(void *d, struct wl_registry *r, uint32_t name) { (void)d; (void)r; (void)name; }
static const struct wl_registry_listener rl = { on_global, on_remove };
int main(int argc, char **argv) {
  if (argc != 5) return 2;
  int x1 = atoi(argv[1]), y1 = atoi(argv[2]), x2 = atoi(argv[3]), y2 = atoi(argv[4]);
  struct wl_display *dpy = wl_display_connect(NULL);
  if (!dpy) return 1;
  struct wl_registry *reg = wl_display_get_registry(dpy);
  wl_registry_add_listener(reg, &rl, NULL);
  wl_display_roundtrip(dpy);
  if (!mgr || !seat) return 1;
  struct zwlr_virtual_pointer_v1 *vp = zwlr_virtual_pointer_manager_v1_create_virtual_pointer(mgr, seat);
  uint32_t t = 1;
#define STEP() do { zwlr_virtual_pointer_v1_frame(vp); wl_display_roundtrip(dpy); usleep(120000); t += 120; } while (0)
  zwlr_virtual_pointer_v1_motion_absolute(vp, t, x1, y1, 1920, 1080); STEP();
  zwlr_virtual_pointer_v1_button(vp, t, 272, 1); STEP();
  for (int i = 1; i <= 8; i++) {
    zwlr_virtual_pointer_v1_motion_absolute(vp, t, x1 + (x2 - x1) * i / 8, y1 + (y2 - y1) * i / 8, 1920, 1080); STEP();
  }
  usleep(300000);
  zwlr_virtual_pointer_v1_button(vp, t, 272, 0); STEP();
  zwlr_virtual_pointer_v1_destroy(vp);
  wl_display_roundtrip(dpy);
  return 0;
}
C
  gcc -O1 -I"$SCRATCH/bin" -o "$SCRATCH/bin/hs-drag" "$SCRATCH/bin/hs-drag.c" "$SCRATCH/bin/hs-vptr-protocol.c" -lwayland-client
}

up() {
  [[ -n "$(pid_of sway)" ]] && kill -0 "$(pid_of sway)" 2>/dev/null && return 0
  mkdir -p "$RT" "$SCRATCH/config"; chmod 700 "$RT"; : >"$PIDS"
  cat >"$SCRATCH/sway.conf" <<CONF
xwayland disable
default_border none
default_floating_border none
focus_follows_mouse no
swaybg_command /usr/bin/true
for_window [app_id=".*"] floating enable
CONF
  # sway's own env: no real WAYLAND_DISPLAY/DISPLAY, private runtime dir, headless backend
  spawn sway env -u WAYLAND_DISPLAY -u DISPLAY XDG_RUNTIME_DIR="$RT" SWAYSOCK="$RT/sway.sock" \
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c "$SCRATCH/sway.conf"
  wait_for 20 bash -c "compgen -G '$RT/wayland-[0-9]'" || die "sway socket never appeared (see $SCRATCH/sway.log)"
  rig_env
  wait_for 20 swaymsg -t get_version || die "sway IPC not up"
  swaymsg "output HEADLESS-1 mode 1920x1080@60Hz scale 1" >/dev/null
  # virtual pointer so the seat has a pointer capability (clicks)
  if [[ -f "$VPTR_SRC/hs-vptr.c" ]]; then
    mkdir -p "$SCRATCH/bin"
    wayland-scanner client-header "$VPTR_SRC/hs-vptr-protocol.xml" "$SCRATCH/bin/hs-vptr-protocol.h" &&
    wayland-scanner private-code "$VPTR_SRC/hs-vptr-protocol.xml" "$SCRATCH/bin/hs-vptr-protocol.c" &&
    gcc -O1 -I"$SCRATCH/bin" -o "$SCRATCH/bin/hs-vptr" "$VPTR_SRC/hs-vptr.c" "$SCRATCH/bin/hs-vptr-protocol.c" -lwayland-client \
      && spawn vptr "$SCRATCH/bin/hs-vptr" \
      && wait_for 10 bash -c "swaymsg -t get_seats | jq -e '(.[0].capabilities % 2) == 1'" \
      || log "WARNING: no virtual pointer: clicks will not work"
    build_drag || log "WARNING: no drag helper: drag will not work"
  else log "WARNING: $VPTR_SRC/hs-vptr.c missing: clicks will not work"; fi
  kbd up
  log "sway up: $(swaymsg -t get_outputs | jq -r '.[0] | "\(.name) \(.current_mode.width)x\(.current_mode.height)"')"
}

# The app's windows, in the order they were opened (sway numbers containers upwards).
wins_json() { swaymsg -t get_tree | jq -c --argjson p "$1" '[.. | objects | select((.type?=="con" or .type?=="floating_con") and .pid?==$p)] | sort_by(.id)'; }
# win_json PID [WINDOW]: one of them, by index or by a part of its title (default: the first).
win_json() {
  wins_json "$1" | jq -c --arg w "${2:-0}" 'if ($w | test("^[0-9]+$")) then .[$w | tonumber] // empty
    else first(.[] | select((.name // "") | contains($w))) // empty end'
}
win_rect() { local j; j="$(win_json "$(pid_of app)" "${1:-}")"; [[ -n "$j" ]] || return 1
  jq -r '"\(.rect.x + .window_rect.x) \(.rect.y + .window_rect.y) \(.window_rect.width) \(.window_rect.height)"' <<<"$j"; }
# Raise and focus a window, so that nothing covers it and keys reach it.
focus() {
  local j; j="$(win_json "$(pid_of app)" "$1")"; [[ -n "$j" ]] || die "no window '$1'"
  swaymsg "[con_id=$(jq -r .id <<<"$j")] focus" >/dev/null; sleep 0.3
}

app() {   # app [PATH]: start gitextrust (cwd = $SCRATCH so no repo is auto-detected)
  rig_env; kill_group app; sed -i '/^app /d' "$PIDS"
  local t0; t0=$(date +%s.%N)
  ( cd "$SCRATCH" && spawn app "$GX_BIN" ${1:+"$1"} )
  # spawn ran in a subshell: re-read the pid
  for ((i=0;i<150;i++)); do [[ -n "$(pid_of app)" && -n "$(win_json "$(pid_of app)")" ]] && break; sleep 0.2; done
  [[ -n "$(win_json "$(pid_of app)")" ]] || die "gitextrust opened no window in 30 s (see $SCRATCH/app.log)"
  log "window up after $(echo "$(date +%s.%N) - $t0" | bc) s: $(win_rect)"
  sleep 2
}
grab() {   # grab NAME [WINDOW]
  rig_env; [[ -z "${2:-}" ]] || focus "$2"
  local r x y w h; r="$(win_rect "${2:-}")" || die "no window '${2:-0}'"; read -r x y w h <<<"$r"
  grim -g "$x,$y ${w}x${h}" "$SHOTS/$1.png"; log "shot $1 (${w}x${h})"; }
fullgrab() { rig_env; grim -o HEADLESS-1 "$SHOTS/$1.png"; log "full $1"; }
# Plain wtype drops its first key in headless sway, so F13 goes first. Not Shift_L: wtype's first
# key gets evdev code 1, which the app reads as Escape when the key itself means nothing to it.
key() { rig_env; wtype -k F13 -s 300 "$@"; sleep 1.2; }
rep() {   # rep KEY N: N presses of KEY, 250 ms apart (egui coalesces keys sent in one frame)
  rig_env; local a=(-k F13 -s 300) i; for ((i=0;i<$2;i++)); do a+=(-k "$1" -s 250); done
  wtype "${a[@]}"; sleep 1.2; }
click() {   # click X Y [WINDOW] (window-relative)
  rig_env; [[ -z "${3:-}" ]] || focus "$3"
  local r x y w h; r="$(win_rect "${3:-}")" || die "no window '${3:-0}'"; read -r x y w h <<<"$r"
  swaymsg "seat - cursor set $((x+$1)) $((y+$2))" >/dev/null; sleep 0.3
  swaymsg "seat - cursor press button1" >/dev/null; sleep 0.1
  swaymsg "seat - cursor release button1" >/dev/null; sleep 1.2
}
drag() {   # drag X1 Y1 X2 Y2 [WINDOW] (window-relative)
  rig_env; [[ -z "${5:-}" ]] || focus "$5"
  local r x y w h; r="$(win_rect "${5:-}")" || die "no window '${5:-0}'"; read -r x y w h <<<"$r"
  "$SCRATCH/bin/hs-drag" $((x+$1)) $((y+$2)) $((x+$3)) $((y+$4)) || die "drag failed"; sleep 1; }
tree_info() { rig_env; wins_json "$(pid_of app)" | jq -r 'to_entries[] | "\(.key): app_id=\(.value.app_id) name=\(.value.name) window_rect=\(.value.window_rect.width)x\(.value.window_rect.height) floating=\(.value.type)"'; }

run() {
  trap down EXIT INT TERM
  remove_dirs "$SCRATCH/config" "$SCRATCH/data" "$SCRATCH/cache"   # fresh app state: empty recent list
  up; rig_env
  app;                         grab 01-start-page; tree_info >"$SHOTS/window-info.txt"
  app "$GX_REPO"
  grab 02-loaded;              fullgrab 03-full-1920
  rep Down 5; grab 04-down5
  rep Next 3; grab 05-pagedown
  key -k End;                   sleep 1; grab 06-end
  key -k Home
  click ${GX_CLICK_START:-20 14};  grab 07-menu-start; key -k Escape
  rig_env; wtype -k F13 -s 300 -M ctrl -k o -m ctrl; sleep 2; grab 08-open-dialog; key -k Escape
  click ${GX_CLICK_HELP:-382 14};  grab 09a-menu-help
  click ${GX_CLICK_ABOUT:-408 181}; grab 09-about; key -k Escape
  swaymsg "[pid=$(pid_of app)] fullscreen enable" >/dev/null; sleep 2; grab 10-tiled
  tree_info >>"$SHOTS/window-info.txt"
}

case "${1:-run}" in
  run) run ;;
  up) up ;;
  app) shift; app "$@" ;;
  shot) grab "$2" "${3:-}" ;;
  full) fullgrab "$2" ;;
  key) shift; key "$@" ;;
  rep) rep "$2" "$3" ;;
  click) click "$2" "$3" "${4:-}" ;;
  drag) drag "$2" "$3" "$4" "$5" "${6:-}" ;;
  kbd) kbd "${2:-}" ;;
  info) tree_info ;;
  down) down ;;
  *) die "unknown command $1" ;;
esac
