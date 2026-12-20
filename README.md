# gitextrust

A Rust rewrite of the Git Extensions Avalonia port, built with egui/eframe. It shells out to
the `git` CLI for all repository operations.

## Status

Phase A of 4 (foundation and read-only browse window: revision grid with graph, ref labels, branch tree, commit info) is done and awaiting user testing on desktops. Phase B (diff viewer, blame, file history) is next.

## Planned phases

- A: browse window with commit graph
- B: diff viewer, blame and file history
- C: commit dialog with hunk and line staging
- D: branch actions

## Development

See [docs/dev.md](docs/dev.md) for the toolchain, scripts and worktree flow.

## Reference source

`reference/` holds the C# source being ported. It will be deleted once gitextrust reaches parity.

## License

GPL-3.0, see `LICENSE` and `NOTICE.md`.
