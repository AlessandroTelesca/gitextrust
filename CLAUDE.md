# gitextrust

A GPL-3.0-only Rust/egui rewrite of Git Extensions (Linux only). Read `README.md` and `docs/dev.md`
first: toolchain, scripts, the memory-capped `scripts/cargo.sh`, worktrees and kittest UI tests.

## Hard rules

- Run cargo only through `scripts/cargo.sh`.
- `scripts/check.sh` must pass before you commit.
- Linux only (x86_64-unknown-linux-gnu): no Windows/macOS targets, CI or platform-gated code.
- Commit as Alessandro Telesca <127937829+AlessandroTelesca@users.noreply.github.com>. Check
  `git config user.email` first. No Co-Authored-By or Claude trailers.

## Repo layout

Five crates under `crates/`: `gitext-git`, `gitext-graph`, `gitext-i18n`, `gitext-ui`, `gitext-app`.
See `docs/dev.md`. A text the user reads goes through `gitext-i18n` (docs/dev.md, Translations).

## Visual testing: headless screenshots on nobara-pc

This container has no display or GPU, so kittest only proves structure. To see the real window, run
the app on the user's desktop `nobara-pc` (`ssh nobara`, user `alessandrot`, no sudo) inside a
**private headless sway** and take screenshots with grim. `scripts/hs-shots.sh` does all of it. It is
modelled on the user's own rig in `~/GIT/simple-screensharing/client/scripts/hs-lib.sh` (on nobara-pc).

### Run it

1. In this CT: `scripts/release.sh` (builds the release binary).
2. `scp` the binary to `nobara:~/.cache/gitextrust-<task>/gitextrust` (`<task>`: a name of your
   own; `ssh nobara mkdir -p .cache/gitextrust-<task>` first), and `scp scripts/hs-shots.sh` to
   nobara. **Never overwrite `~/.local/bin/gitextrust`**: it is the user's install. Only an install
   the user approved replaces it, and only through `scripts/install-user.sh`.
3. On nobara: `ssh nobara 'GX_HS_NAME=<task> GX_BIN=$HOME/.cache/gitextrust-<task>/gitextrust ./hs-shots.sh run'`
   (standard shot set, then tears down). `GX_BIN` must be an absolute path.
4. `scp` the PNGs from `~/.cache/gitextrust-<task>/shots/` back to `/home/claude/work/gitextrust-target/shots/`.
5. Review them with a vision-capable model against the Git Extensions 6.x light theme.

Subcommands: `run|up|app|shot|full|key|rep|click|drag|kbd|info|down` (header of the script has the
usage).
Env defaults: `GX_HS_NAME=gx-hs`, `SCRATCH=~/.cache/gitextrust-$GX_HS_NAME`,
`GX_BIN=~/.local/bin/gitextrust`, `GX_REPO=~/GIT/stGeoARgen`, `GX_CLICK_START` / `GX_CLICK_HELP` / `GX_CLICK_ABOUT` ("x y",
window-relative). Test repo: `/home/alessandrot/GIT/stGeoARgen` (user's repo, ~396 commits, 64 refs),
opened read-only, never written.

Parallel runs: give each one its own `GX_HS_NAME` (letters, digits, `_`, `-`), on every call of
that run. It names the runtime and scratch directories, so one run's `down` leaves the others alone.

Child windows (Blame, File history) have the same app_id as the main one. `info` lists all windows
with their index (0 is the main window, then in the order they opened) and title; `click X Y WINDOW`
and `shot NAME WINDOW` take that index or a part of the title (e.g. `Blame`), raise and focus that
window first, and measure `X Y` from its corner. `key` and `rep` go to the focused window.

### How the rig works

- Private `XDG_RUNTIME_DIR` `/run/user/<uid>/$GX_HS_NAME`, mode 700.
- Sway: `WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 sway -c <conf>`; conf has xwayland disabled,
  no borders, `for_window [app_id=".*"] floating enable` (the app keeps its own 923x573 size), and
  output HEADLESS-1 set to 1920x1080, scale 1.
- Client env: absolute `WAYLAND_DISPLAY` socket path, `WINIT_UNIX_BACKEND=wayland`, `DISPLAY` unset,
  a private `XDG_CONFIG_HOME` (the user's `~/.config/gitextrust` stays untouched), no real D-Bus.
- Find the window: `swaymsg -t get_tree`, match by pid.
- Screenshots: `grim -g "X,Y WxH"` (window) or `grim -o HEADLESS-1` (full output).
- Keys: `wtype -k F13 -s 300 ...`. Plain wtype drops the first key in headless sway, so an F13
  warm-up goes first. Do not warm up with a modifier: wtype's first key gets evdev code 1, so
  `-k Shift_L` reached the app as **Escape**. Keyboard results of test passes made before this was
  fixed (builds up to bcdf0a392) may include a stray Escape before each `key`/`rep`. Repeated keys
  need ~250 ms gaps (`rep KEY N`) or egui coalesces them.
- Keyboard focus: headless sway has no keyboard between wtype runs, so the app would see no focus
  changes. `up` starts a held virtual keyboard (`kbd up`, one hour; `down` stops it).
- Clicks: headless sway has no pointer. The script builds the rig's `hs-vptr.c` (virtual pointer,
  from `~/GIT/simple-screensharing/client/scripts/`) into scratch with wayland-scanner + gcc, then
  uses `swaymsg seat - cursor set/press/release button1`. `drag` has its own small pointer client,
  built into scratch at `up`.

### Safety rules (must)

- Never run grim, swaymsg, wtype or the app against the user's real `WAYLAND_DISPLAY`/`DISPLAY`.
- Never use `ydotool`. No sudo.
- Always tear down: kill only your own recorded process groups (`hs-shots.sh down`), confirm with
  `pgrep -u alessandrot -a "sway|gitextrust"` (another run's processes are its own business), then
  remove the scratch dir with `rm -r ~/.cache/gitextrust-gx-hs` (or your `GX_HS_NAME`; `rm -rf`
  over ssh is refused by policy). `down` already removed the runtime dir.
- If `ssh nobara` times out, the PC is asleep: report it, do not loop.
- Keep sessions short (the GPU hung once on that machine).
- Never run test suites on nobara-pc (an Avalonia testhost once leaked D-Bus connections and logged
  the user out). Builds and tests run in this CT.
