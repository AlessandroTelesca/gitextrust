# Notice

**gitext-linux**, a Linux build of the Avalonia port of Git Extensions by begota98
(https://github.com/begota98/gitextensions), based on Git Extensions
(https://github.com/gitextensions/gitextensions), GPL-3.0.

The project as a whole is licensed under the GNU General Public License v3.0; see
[LICENSE](LICENSE) (the same text is in [LICENSE.md](LICENSE.md)). The third-party material below keeps its own licence.

## Icons

Icon sources are recorded file by file in
[`src/app/GitUI/Resources/Icons/originals/_Icon Sources.txt`](src/app/GitUI/Resources/Icons/originals/_Icon%20Sources.txt).
Only the PNG and ICO files directly in `src/app/GitUI/Resources/Icons/` are shipped; the
`originals/` and `artwork/` folders are source material and are not part of the build.

| Icon set | Author | Licence | Link |
| --- | --- | --- | --- |
| Fugue Icons (shadowless set) | Yusuke Kamiyamane | CC BY 3.0 | https://p.yusukekamiyamane.com/ |
| FatCow Free Icons | FatCow Web Hosting | CC BY 3.0 US | https://www.fatcow.com/free-icons |
| Octicons (`PullRequest`, `GitHub32`, `github`) | GitHub, Inc | MIT | https://primer.style/foundations/icons |
| LED icon set (`branch-led-orig`, source of the branch icons) | LED24 (led24.de) | Free to use; credit appreciated; the icons must not be passed off as your own | http://led24.de/iconset/ |
| Boolean icon set (`1359436327_Manual`) | Prax08 (The Pixel Icon City) | CC BY 3.0 | http://creativecommons.org/licenses/by/3.0/ |
| Clean 3D icons (hourglass status badge) | Mysitemyway | CC BY 4.0 (as stated on the IconArchive page) | https://www.iconarchive.com/show/clean-3d-icons-by-mysitemyway/glossy-3d-blue-hourglass-icon.html |

Credit as required by CC BY 3.0: "Fugue Icons, (C) 2013 Yusuke Kamiyamane,
https://p.yusukekamiyamane.com/, licensed under CC BY 3.0
(http://creativecommons.org/licenses/by/3.0/)". Several Fugue icons were recoloured or
combined, so some shipped files are modified versions.

Backgrounds (`src/app/GitUI/Resources/Backgrounds/`): rhinestone abstract background by
noodledoodle, Vecteezy
(https://www.vecteezy.com/vector-art/136250-rhinestone-abstract-background-vector).
Illustration credit: www.Vecteezy.com.

Third-party logos (GitHub, GitLab, Bitbucket, Azure DevOps, Visual Studio, PuTTY,
PowerShell, Git and similar) are trademarks of their owners and are used only to identify
the matching feature or tool.

### Icons replaced to keep the icon set licence-clean

These icons came from a non-commercial licence or from a source with no named licence. They
were replaced by shadowless Fugue icons under the same file name.

| File | Replaced by (Fugue) |
| --- | --- |
| `EyeOpened.png` | `eye.png` |
| `EyeClosed.png` | `eye-close.png` |
| `CherryPick.png` | `fruit.png` |
| `SubmodulesSync.png` | `arrow-circle-double.png` |
| `Key.png` | `key.png` |
| `GotoCurrentRevision.png` | `arrow-stop.png` |
| `Merge.png` | `arrow-merge.png` |
| `PullMerge.png` | `arrow-merge-270.png` |
| `PullRebase.png` | `arrow-return-270.png` |

### Other sources named in `_Icon Sources.txt`

The file also names the sources below. Upstream recorded no licence for them, so none is claimed
here ("licence not recorded upstream"). Where a shipped file was matched to one of them by
comparing the pixels with the files in `originals/`, it is named; the other files named in
`_Icon Sources.txt` exist only as source material in `originals/` and are not shipped.

| Source named in `_Icon Sources.txt` | Files named | Shipped file derived from it | Licence |
| --- | --- | --- | --- |
| Open Icon Library (https://openiconlibrary.sourceforge.io/) | `char-scorpio`, `char-libra`, `archive-insert-2`, `ark-3`, `edit-clear-2`, `folder-remote-2`, `zoom-2` | None any more: the only shipped files derived from it (`Merge.png`, `PullMerge.png`, `PullRebase.png`, from `char-scorpio` and `char-libra`) were replaced by Fugue icons (table above). No other shipped file matches the others. | Per-icon licence not recorded upstream |
| IconFinder, `if_gtk-stop_20551.png` (https://www.iconfinder.com/icons/20551/gtk_stop_icon) | `if_gtk-stop_20551.png` | `BisectStop.png` (a smaller, modified version, matched by its look; upstream does not record the link) | Licence not recorded upstream |
| IconFinder, `1384303864_help.png` (https://www.iconfinder.com/icons/49832/help_question_mark_icon) | `1384303864_help.png` | No shipped file matches it | Licence not recorded upstream |
| IconFinder, "refresh yellow" by Webdesigner Depot (http://www.webdesignerdepot.com) | `1350825545_refresh yellow.png`, `1350825556_refresh yellow.png` | None any more: `SubmodulesSync.png` was replaced by a Fugue icon (table above) | Licence not recorded upstream |
| "Misc", recreated from bitmaps | `Revert16.png`, `RvisionHistory16.png` (the file in `originals/` is `RevisionHistory16.png`) | Neither is shipped | Licence not recorded upstream |
| icons.lisisoft.com, "yellow submarine", FatCow Hosting Icons (http://icons.lisisoft.com/icons-app/10145-yellow-submarine-icon.html) | `10145-16-yellow-submarine-icon.png`, `10145-32-yellow-submarine-icon.png` | The submodule icons built on it (for example `SubmodulesManage.png`, `SubmoduleAdded.png`) | FatCow Hosting Icons: CC BY 3.0 US, see the FatCow row of the icon table |

## Fonts

The application bundles two open fonts so it looks the same on every Linux desktop. Both are
licensed under the SIL Open Font License 1.1 (https://openfontlicense.org); the licence text
ships next to the font files in
[`src/app/GitUI.Avalonia/Resources/Fonts/`](src/app/GitUI.Avalonia/Resources/Fonts/).
They are used only when no other font is configured: any font chosen under
Settings, Appearance, Fonts, or already installed and named in the settings, is used as is.

| Font | Used for | Copyright | Licence | Source |
| --- | --- | --- | --- | --- |
| Selawik 1.01 (regular, semibold, bold) | Default UI font; metric-compatible with Segoe UI | Copyright 2015, Microsoft Corporation, with Reserved Font Name Selawik | SIL OFL 1.1 ([`OFL-Selawik.txt`](src/app/GitUI.Avalonia/Resources/Fonts/OFL-Selawik.txt)) | https://github.com/microsoft/Selawik (release 1.01, `Selawik_Release.zip`) |
| Cascadia Mono 2407.24 (regular, bold) | Default fixed-width font (diff, console, hashes), in place of Consolas | Copyright (c) 2019 - Present, Microsoft Corporation, with Reserved Font Name Cascadia Code | SIL OFL 1.1 ([`OFL-CascadiaCode.txt`](src/app/GitUI.Avalonia/Resources/Fonts/OFL-CascadiaCode.txt)) | https://github.com/microsoft/cascadia-code (release v2407.24, `ttf/static/CascadiaMono-Regular.ttf` and `-Bold.ttf`) |

The font files are the unmodified upstream release files, renamed to `Selawik-Regular.ttf`,
`Selawik-Semibold.ttf`, `Selawik-Bold.ttf`, `CascadiaMono-Regular.ttf` and `CascadiaMono-Bold.ttf`.
The Selawik release covers Latin scripts; other scripts fall back to the system fonts.

## Language flags

The language dialog shows one flag per translation, the GIF files next to the translations in
`src/app/GitUI/Translation/`. The flags for Arabic, Persian, Hebrew and Croatian
(`ar.gif`, `fa.gif`, `he.gif`, `hr.gif`) were blank placeholders and were replaced by flags
from Wikimedia Commons, all marked as public domain there, rendered from the SVG files to
225x150 GIF:

| File | Flag | Source |
| --- | --- | --- |
| `ar.gif` | Arab League (language-neutral for Arabic) | https://commons.wikimedia.org/wiki/File:Flag_of_the_Arab_League.svg |
| `fa.gif` | Iran | https://commons.wikimedia.org/wiki/File:Flag_of_Iran.svg |
| `he.gif` | Israel | https://commons.wikimedia.org/wiki/File:Flag_of_Israel.svg |
| `hr.gif` | Croatia | https://commons.wikimedia.org/wiki/File:Flag_of_Croatia.svg |

## Libraries

Only the main third-party libraries are named here; this is not a full dependency inventory.

- Avalonia (MIT): https://github.com/AvaloniaUI/Avalonia
- AvaloniaEdit (MIT): https://github.com/AvaloniaUI/AvaloniaEdit

Everything else comes in through NuGet packages and the git submodules under `externals/`,
each with its own licence.
