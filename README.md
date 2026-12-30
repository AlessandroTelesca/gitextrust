<h1 align="center">
  <img src="packaging/linux/icons/hicolor/128x128/apps/io.github.alessandrotelesca.gitextrust.png" width="96" alt=""><br>
  gitextrust
</h1>

<p align="center">
  A native Rust rewrite of <a href="https://github.com/gitextensions/gitextensions">Git Extensions</a> for Linux.<br>
  <b>Early stage: clone, browse, diff, commit, branch, fetch, pull and push. Some everyday commands are still missing.</b>
</p>

<p align="center">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-blue" alt="License: GPL-3.0-only"></a>
  <img src="https://img.shields.io/badge/platform-Linux%20x86__64-lightgrey" alt="Platform: Linux x86_64">
  <img src="https://img.shields.io/badge/Rust%202024-egui-orange" alt="Rust 2024 edition, egui">
</p>

<p align="center">
  <a href="docs/images/browse.png"><img src="docs/images/browse.png" width="100%" alt="The browse window: branch, remote and tag tree on the left, commit graph with ref labels at the top, details of the selected merge commit below"></a>
</p>

## What it is

gitextrust brings the Git Extensions browse window and its main dialogs to Linux as a native program
written in Rust with [egui](https://github.com/emilk/egui). It runs your installed `git` for every
repository operation.

- **Small:** the portable release build is a single binary of about 25 MB that needs glibc 2.28 or
  newer.
- **Quick on big histories:** a 23,000-commit log is read and laid out in about 0.16 s
  (`gitextrust --bench-load`, on the author's desktop).
- **Familiar:** follows the layout and the light and dark themes of Git Extensions 6.x.

This is an independent project. It is not affiliated with or endorsed by the Git Extensions project.

## Status and roadmap

- [x] **Phase A:** foundation and browse window with commit graph
- [x] **Phase B:** diff viewer, file tree, blame and file history
- [x] **Phase C:** commit dialog with line staging
- [x] **Phase D:** branch actions
- [x] **Phase E:** remote actions: fetch, pull and push
- [x] **Phase F:** git actions (merge, rebase, stash, tags, remotes, worktrees), clone and dark mode
- [x] **Phase G:** settings dialog, pushing several branches and the graph of the file history
- [ ] **Phase H:** the rest of Git Extensions (in progress)

This is still not the whole of Git Extensions, though its menus and toolbar follow it.

## What works today

### Repositories and other programs

- **Create new repository...** (start page and Start menu): a personal or a central (bare, shared)
  one, which is then opened. A folder that already is a repository, or lies in one, is said first.
- **Favourite repositories** in categories, from the context menu of the start page's list; also
  under Start > Favorite repositories and the toolbar's folder button. An entry that is no
  repository any more is marked and offered for removal. Several running windows share the lists.
- **File Explorer** (Ctrl+Shift+O) opens the repository folder with `xdg-open`.
- **Git bash** (Ctrl+G) opens a terminal there: the command of Tools > Settings, else `$TERMINAL`,
  `xdg-terminal-exec`, or the first installed of Ptyxis, Console, GNOME Terminal, Konsole, Xfce
  Terminal, kitty, Alacritty, foot, WezTerm and xterm.
- **Git GUI** and **GitK**, where installed.
- **Git command log:** every git command the program ran, with duration, exit code and folder.

### Settings

- **Tools > Settings...** (Ctrl+,) and the gear of the toolbar open a dialog laid out like the one
  of Git Extensions: the program's settings (theme, revision graph, confirmations, the choices the
  action windows open with) and git's configuration (user name and email, editor, merge and diff
  tool, commit template, line endings), shown as git uses it or per file (global, local).
- **Language** (on the Appearance page): the languages Git Extensions is translated into, by their
  own names. English is the default. The texts are Git Extensions' translations, looked up by the
  English text, so what only gitextrust has stays English, and so does what git prints. Arabic,
  Persian, Hebrew and Urdu are not offered, as the UI toolkit can not write from right to left.
- Chinese, Japanese, Korean, Thai and Tamil use a font of the system, found through fontconfig;
  without one the texts stay English and the settings say why. The same fonts draw such characters
  in commit messages and file names, whatever the language.
- OK and Apply take effect in every open window; Cancel changes nothing.
- A save changes only the lines and git keys you changed. Lines of the settings files that the
  program does not know stay, and keys with several values are shown but not overwritten.

### Clone

- **Clone repository...** on the start page and in the Start menu opens the dialog of Git
  Extensions: source (URL or local path, with the history of earlier ones), destination, name of
  the new folder, branch (listed from the source when you open the box), personal or bare
  repository, submodules and full or shallow history.
- A URL on the clipboard is filled in; with a repository open, its remote and parent folder are
  proposed otherwise.
- Progress and log of `git clone` in a window you can abort, with password questions on top. A
  failed clone leaves the dialog as it was and tells you about anything left on the disk. The app
  never deletes a folder itself.
- Afterwards the new repository is added to the recent ones and you are asked whether to open it.
- A password in a URL is taken out before the URL is remembered. git itself stores such a URL,
  password included, in the new repository's `.git/config`.

### View, layout and navigation

- **View menu:** what the revision grid lists (reflog, stashes, remote branches, tags, the working
  directory and index rows), which columns it has, author or commit date, relative or full dates,
  the order (git's, by author date or topological), greying of commits that do not lead to HEAD and
  "Highlight selected branch". All but the last is remembered.
- **Layout buttons:** show or hide the left panel and the pages under the grid, and put the commit
  details below the graph, to its left or to its right. Remembered.
- **Navigate menu:** go to a commit by hash, branch or tag (Ctrl+Shift+G), to a parent or child, to
  the merge base of two commits, back and forward, and a quick search: type in the grid.
- Stash entries are rows of the grid, unless the list is filtered.

### Help and updates

The Help menu opens Git Extensions' online manual, translation and donation pages (they are that
project's, not this one's), and gitextrust's commit history and issue tracker. **Check for updates**
asks GitHub for the latest release, only when you click it, and offers the release page; nothing is
downloaded or installed. It honours `https_proxy`, `all_proxy` and `no_proxy`, and trusts the
system's certificates.

### Dark mode

The View menu offers **System theme**, **Light theme** and **Dark theme**. It switches every open
window at once and is remembered. "System theme", the default, follows the desktop's colour-scheme preference (the XDG desktop
portal, asked with `gdbus` or `busctl`) and looks again when a window gets the focus; without an
answer it is light.

### Browsing

- **SHA-1 and SHA-256** repositories.
- **Bare repositories** (and their linked work trees, which are ordinary ones): history, diffs,
  file tree, blame, file history, creating, renaming and deleting branches, tags, remotes, fetch,
  push and work trees. There are no working directory and index rows; what needs a working
  directory is greyed, with that reason in its tooltip, and Pull fetches. git's refusals
  (`safe.directory`, `safe.bareRepository`) are explained when you open such a repository.
- **Commit graph** with coloured lanes over all branches, remotes and tags.
- **Ref labels** in the grid; a local branch and its remote branch share one label.
- **Working directory** and **Commit index** rows above the checked-out commit, with the number of
  changed, new and deleted files. The Diff and File tree tabs show their changes and files, and
  their menu commits or resets. The toolbar's Commit button counts the changes too. They are read
  again after the app's own commands, on F5 and when the window gets the focus back; changes made
  elsewhere do not show before that. "Show artificial commits" in the View menu hides the two rows.
- **Commit details:** author, committer, dates, hash, full message, and clickable parent and child
  links.
- **Side panel** with a tree of branches, remotes, tags and stashes, with ahead/behind counts beside
  branches. Selecting a ref jumps to its commit, "Filter for selected" lists only its history, and
  the search box finds refs and stashes by name.
- **Opening repositories** from the command line (`gitextrust [PATH]`), the Open dialog (Ctrl+O), or
  the list of recent repositories, which you can search on the start page. F5 refreshes.

### Filtering the history

- The filter toolbar of Git Extensions: show the reflog, all branches, the current one or those you
  name, search commit messages, authors, committers or changes, and follow only first parents.
- The **advanced filter** (Ctrl+I) adds dates, paths, a commit limit, hiding merges and history
  simplification. The graph joins each listed commit to its nearest listed ancestors.
- Filters end when you open another repository; "current branch only" and the reflog stay until you
  close the program. First parent, hidden merges, "simplify by decoration", the history settings and
  the texts you searched for are remembered.

### Diff, blame and history

- **Diff tab:** the files a commit changed against its first parent, with a file filter (regular
  expression), and the patch in Git Extensions' colours (the light theme's hunk header a shade
  darker, to be readable) with changes inside a line highlighted.
- **File tree tab:** the files of the selected commit and their contents.
- **Blame window:** author and date beside each block of lines, and blame of an earlier revision.
- **File history window:** the commits that touched a file, across renames, with their graph and
  with the commit, diff, contents and blame of each. Its filter looks in messages, committers,
  authors and, more slowly, in the changed lines. As in Git Extensions by default, a change
  whose result a merge dropped is left out; "Show full history" lists it. The rows appear as git finds them; the graph follows
  when all are read.

### Commit (Ctrl+Space)

- Unstaged and staged file lists with the diff of the selected file.
- Stage and unstage whole files or selected lines (`S` and `U`), and reset them (`R`).
- Commit and amend, with support for `commit.template`. An amend can reset the author, or be
  replaced by a soft reset to the previous commit.
- A banner for merge conflicts that opens the conflicts dialog. Symbolic links and submodules are
  staged as whole files only.

### Branches

- Create (Ctrl+B), checkout (Ctrl+.), rename and delete, from the Commands menu, the context menus of
  the grid and side panel, and the toolbar's branch list.
- Checkout of a local branch, of a remote branch with tracking, or of a commit as a detached head.
  Local changes can be kept, merged, stashed (with an offer to apply them again) or reset.
- A warning before deleting a branch that is not merged.

### Merge, cherry-pick, revert and reset

- **Merge** (Ctrl+M, the Commands menu and the context menus): fast forward or merge commit, squash,
  without commit, strategy, unrelated histories, message, log and autostash.
- **Cherry pick** and **revert** of one commit, with the choice of the parent for a merge commit.
- **Reset** the current branch (soft, mixed, keep, merge or hard) or another one. A hard reset first
  lists what is lost; afterwards you are told where the branch was.
- A bar above the history while a merge, rebase, cherry-pick, revert or `git am` is in progress,
  started here or in a terminal, to continue, skip, abort or (merge, cherry-pick and revert) end it
  keeping everything.
- **Resolve merge conflicts:** open your graphical merge tool (`merge.tool`), take one side or the
  base, delete or keep, mark as solved, or save a version to a file.

### Bisect, reflog, archive and patches

- **Bisect** (Commands menu): start, mark bad or good, skip and stop. With two revisions selected
  (Ctrl or Shift click) the older one is offered as good and the newer one as bad. While it runs,
  the grid's menu marks the clicked revision, and a bar says how many revisions and steps are left,
  then which commit is the first bad one.
- **Show reflog:** where HEAD or a branch was; create a branch there, reset the current branch to it
  or double click to go to the commit.
- **Archive** a revision as zip or tar (Commands and the grid's menu): all of it, some paths, or
  only the files changed since another revision.
- **Format patch** for one revision, a range (two selected) or each of several. Existing patch files
  are only replaced after a question. Sending them by mail is left out.
- **Apply patch:** a diff, a mail patch or a folder of them, with the list of patches while `git am`
  is stopped: solve conflicts, add files, continue, skip or abort.
- **View patch file:** its changed files and their diffs.
- In a bare repository there is archive, format patch and view patch file only.

### Rebase

- **Rebase...** (Commands menu, Ctrl+Shift+E), "Rebase current branch on" in the grid's menu
  (right away, interactively or with the dialog), and the menus of branches and tags in the side
  panel.
- The dialog of Git Extensions: the new base, a specific range, interactive, keep merges,
  autosquash, autostash, the date options and "update dependent refs" (git 2.38).
- **Interactive rebase** with a todo list of its own, no editor needed: pick, reword, edit, squash,
  fixup and drop by combo box or by key, reorder by button, Alt+Up/Down or dragging, messages typed
  in place, and the message and files of each commit beside the list. Lists git cannot run are
  refused before anything starts.
- A warning before rewriting commits that are already on a remote. Afterwards you are told where
  the branch was, so you can go back.
- While it is stopped, **Rebase...** shows the steps still to come and lets you change them.
- After a cancel, continue in gitextrust: `git rebase --continue` in a terminal would leave out the
  step that was cut off. A rebase stopped in the middle of a step by another program may also still
  be running there: **Continue** and **Skip** say so before they act.

### Stashes

- **Stash window** (toolbar stash button, Commands menu, side panel): the changes of the working
  directory or of any stash with their diffs; stash everything, the selected files or only what is
  staged, with a message, untracked files or the index kept; apply and drop.
- The arrow of the toolbar button: stash (Ctrl+Alt+Up), stash staged (Ctrl+Shift+Alt+Up, git 2.35),
  pop (Ctrl+Alt+Down) and apply the latest. Stashes in the side panel can be applied, popped, opened
  and dropped.
- An apply or pop that ends in conflicts names the files and keeps the stash. A drop asks first.
- With "Stash selected changes" git also records what is already staged in other files. Deleted and
  renamed files cannot be stashed in one go with new untracked ones.
- A message typed in the stash window is there again when you reopen it.
- `show_count=yes` in `~/.config/gitextrust/stash.txt` shows the number of stashes on the toolbar.

### Tags

- **Create** (Ctrl+T, the grid's menu, Commands): lightweight, annotated or signed with GPG or an SSH
  key, moving an existing tag if forced, and pushing it to the remote.
- **Delete** one or several, from the remote as well if you like.
- From a tag in the side panel: check it out, branch from it, push it, show its details or delete it.
  The messages of annotated tags show below the commit message.

### Fetch, pull and push

- **Pull button** with a default action you choose (merge, rebase, fetch or fetch all), and the Pull
  (Ctrl+Down) and Push (Ctrl+Up) dialogs.
- Fetch can prune remote branches, and tags that are gone on the remote.
- Push of branches and tags, setting the upstream, force with lease, and deleting remote branches.
- "Push multiple branches": update, create, force or delete several remote branches in one go. The
  remote is asked for its branches; force and delete only go through while a branch is still where
  the list showed it, and deleting asks first.
- After a rejected push, an offer to pull and push again or to force with lease.
- A window with the progress and log of the running command, which you can abort.
- **Passwords and passphrases** are asked for in the app and never stored; your own credential and
  askpass helpers keep working.

### Remotes

- **Remote repositories** (Repository menu, the side panel, and "Manage remotes" of the pull and push
  dialogs): add, rename, change the fetch and push URLs, deactivate, activate and delete. A new
  remote, or one with a new URL, is fetched. The pull or push dialog comes back as you left it.
- Its second tab sets what each local branch pulls from.
- The menus of the side panel: fetch, fetch and prune, deactivate and activate, open the URL in the
  browser. Inactive remotes are in an "Inactive" folder and keep their remote-tracking branches.

### Worktrees

- The toolbar button opens the list of worktrees; its arrow switches between them, creates one or
  prunes those whose folder is gone.
- Create a worktree for an existing or a new branch, in a proposed folder beside the repository.
- Deleting one asks first, since the whole folder goes, and asks again, naming the files, if it has
  changes that are nowhere else or is locked. The main and the open worktree cannot be deleted.
- Deleting and pruning name the commits and unfinished operations that would be lost, and ask again
  if that changes while the question is up.

### Submodules

- **Repository menu:** manage submodules (list, details, add, update, synchronise, pull, remove),
  update all and synchronise all.
- The toolbar button and the "Submodules" tree of the side panel lead into nested submodules and
  back to the superproject; in a submodule the button opens the superproject.
- Where a diff shows a submodule you see the old and the new commit, how they are related and the
  commits between them. A double click in the Diff tab opens the submodule at that commit.
- In the commit window a submodule can be updated, reset, stashed, committed or opened in its own
  window. In a submodule, "Stage in superproject" stages the new commit above after a commit.
- A conflicted submodule is solved in its own window: check out the wanted branch in it, or stage
  what is checked out.
- "Recursive submodules" of the Push dialog: none, check (the default) or push them on demand.
- After a checkout or a pull you are asked whether to update the submodules; the answer can be
  remembered, and changed in the settings.

### Git's files, sparse checkout and maintenance

All in the Repository menu; in a bare repository, those that need no working directory.

- Editors for `.gitignore`, `.git/info/exclude`, `.gitattributes` and `.mailmap`. Nothing is written
  until you save, a file that changed meanwhile is not overwritten unasked, and a link that leads
  out of the repository is shown and followed only if you say so.
- **Add file to .gitignore** (or to `.git/info/exclude`) from the unstaged files of the commit window
  and of the working directory's diff, with a preview of what the pattern matches.
- **Sparse Working Copy**: turn sparse checkout on and off and edit its rules.
- **Git maintenance**: compress the database (`git gc`); find lost commits and files, view them, tag,
  branch or save them, or prune them; delete a left-over `index.lock`, after being told how old it is
  and whether a running git may hold it; edit `.git/config`, which is only saved if git can read it.
- **Repository settings** opens the settings on the repository's own git configuration.

### Plugins

Git Extensions' plugins are .NET assemblies, which this program cannot load: the ones it has are
part of it. They are in the Plugins menu; "Plugins settings..." there opens their pages of the
settings dialog. The settings are the same for every repository and are kept in
`~/.config/gitextrust/plugin_*.txt`.

- **Create local tracking branches:** a local branch for every branch of a remote that has none of
  its name. What would be created is listed first; existing branches are not touched.
- **Delete obsolete branches:** the branches merged into a branch of your choice (and, if you ask
  for them, the unmerged ones), local or of a remote, filtered by a regular expression, those older
  than a number of days ticked. The current branch, branches checked out in a worktree or used by a
  rebase or bisect, and the branch compared with are never offered. You are asked first, a branch
  that moved since it was listed is kept, a remote branch is deleted only if the remote still has it
  where the list showed it, and the commit ids are shown afterwards so that you can restore one.
- **Periodic background fetch:** off until you set an interval or "Fetch immediately on repository
  opening". It never asks for a password (a fetch that needs one fails, and the menu says why),
  waits while a dialog, a commit window or another git command is at work, pauses longer after each
  failure, and leaves the selection and the place of the list where they are.
- **Proxy Switcher:** sets or unsets git's `http.proxy` to the proxy of its settings, for the
  repository or for all. The password is masked wherever it is shown, but it is stored in plain
  text, in the plugin's settings file (readable by you only) and in git's configuration.
- **Find large files:** the files of at least a size (1 Mb) that a commit in the history of HEAD
  holds, with their size, compressed size, number of commits and last commit date, listed while
  the history is read. Git Extensions can delete the ticked ones from the history; this program
  does not. It **copies the commands** for you to read and run. They rewrite every branch and tag
  (all commit ids change and every clone must be made anew), stop if there are local changes,
  stashes, linked worktrees or an operation in progress, and save all refs to a bundle beside the
  repository first.
- **Statistics:** commits per contributor (all branches, without merges), lines of code per
  language and per type, and lines of test code, with pie charts. Lines are counted in the files
  of the commit HEAD points at, by Git Extensions' rules; which files is a setting, and
  submodules are counted if you ask.
- **Impact Graph:** the lines each author added and deleted, week by week. In a large repository
  git needs a while for this; the graph fills from the newest week.
- **Release Notes Generator:** `git log` between two revisions, copied as it is, as a text table
  (tabs or spaces) or as an HTML table (the HTML code, as plain text).
- **Gource:** starts [Gource](https://github.com/acaudwell/Gource) if it is installed or its path
  is set. Nothing is downloaded, neither the program nor avatars; a folder of your own pictures
  can stand in for them.

### GitHub

**Fork/Clone repository...** in the GitHub menu lists your repositories, searches GitHub or lists
those of a user, forks one, and clones it over ssh or https, adding the repository it was forked from
as a second remote. It works with github.com and with the GitHub Enterprise hosts named on the
plugin's page of the settings. Nothing is asked of GitHub before you open a window or pick one of
these entries.

For a repository that has a remote on GitHub, the same menu offers:

- **View pull requests...**: the open pull requests of a remote's repository, each with its diff and
  its discussion (shown as plain text; no HTML is rendered and no image is loaded). You can comment,
  close the pull request, fetch it into the local branch `pr/n<number>_<branch>`, or add the author's
  repository as a remote and check the branch out from it. A local branch with commits of its own is
  never overwritten.
- **Create pull requests...**: from a branch of your repository to another remote's repository, with
  the title taken from the newest commit and the text from `.github/PULL_REQUEST_TEMPLATE.md`. The
  push dialog's **Create pull request after push** (under *Show options*) opens it after a push.
- **Add upstream remote**: adds the repository yours was forked from as the remote `upstream` and
  fetches it.

The access token comes from git's credential helpers (`git credential fill`); the program stores
none itself. A token you type in is handed to the helper if you say so, and is otherwise kept only
until the program ends. With the GitHub CLI, `gh auth login` and `gh auth setup-git` are all that is
needed. A classic token needs the scope `public_repo`, or `repo` for private repositories too.

### Build server integration

The commit list can show what a build server says about each commit, for **GitHub Actions**,
**GitLab**, **Jenkins**, **AppVeyor**, **Azure DevOps** (and Team Foundation Server) and
**TeamCity**. It is off until you switch it on in **Settings > Build server integration**, for each
repository; the settings are kept on this computer (`~/.config/gitextrust/build-servers/`). A
`GitExtensions.settings` file in the repository only fills in the page, never switches anything on,
and its `http` addresses become `https`. The page suggests GitHub or Azure DevOps from the remotes;
nothing is asked of a server until you confirm.

- The **build status column** (rightmost) has the newest build of each commit: its status and
  description, the duration in the tooltip. A click or the commit's context menu ("Open build
  report", "Open pull request page") opens the page in the browser. View > *Show build status icon*
  and *Show build status text* choose its parts.
- **Show build result page** adds the *Build Report* tab for a commit with a build: what is known of
  it and a link to the page (there is no browser inside the window).
- The server is asked every 10 seconds while builds run and every 2 minutes while none does, and
  less often after failures. A failure is said once, in a line below the list.
- **Logins** (guest, user and password, or token) are asked for when the server refuses, and are
  kept only by git's credential helpers, under a host of their own ending in `.gitext-build.invalid`,
  so that git's login for the same server is neither used nor changed. Without a helper they last
  until the program ends. They go only to the server of the settings, over `http` only if you wrote
  an `http` address yourself; an address without a scheme is `https`. NTLM and Kerberos are not
  supported.

## Screenshots

gitextrust browsing its own repository. The diff view and the commit, branch and remote dialogs are
not pictured yet.

<table>
  <tr>
    <td colspan="2"><a href="docs/images/graph.png"><img src="docs/images/graph.png" width="100%" alt="Commit graph with a merged side branch and ref labels"></a><br><b>Commit graph</b></td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/images/tree-search.png"><img src="docs/images/tree-search.png" width="100%" alt="Searching the side panel for v1 highlights the matching tags and jumps to the commit"></a><br><b>Ref search</b></td>
    <td width="50%"><a href="docs/images/recent-menu.png"><img src="docs/images/recent-menu.png" width="100%" alt="Start menu with the recent repositories submenu open"></a><br><b>Start menu</b></td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/images/start-page.png"><img src="docs/images/start-page.png" width="100%" alt="Start page with a searchable list of recent repositories"></a><br><b>Start page</b></td>
    <td width="50%"></td>
  </tr>
</table>

## Install

There is no prebuilt release yet, so you build it yourself. You need:

- x86_64 Linux with Wayland or X11, and OpenGL
- `git` on your `PATH`
- for Chinese, Japanese, Korean, Thai or Tamil: fontconfig and a font for the script, such as Noto
- [rustup](https://rustup.rs) and a C compiler (rustup fetches the pinned toolchain by itself)

```sh
git clone --depth 1 https://github.com/AlessandroTelesca/gitextrust
cd gitextrust
cargo build --release -p gitext-app
scripts/install-user.sh target/release/gitextrust
```

The install script needs no root. It puts the binary in `~/.local/bin` and adds a launcher entry,
**GitExtRust**, with its icon. Run it again to update. `scripts/install-user.sh --uninstall` removes
those files and keeps your settings.

### Portable build

The build above links against your own system's glibc. For a binary that also runs on older
distributions (glibc 2.28 or newer), use the release script. It additionally needs
[zig](https://ziglang.org) 0.17.1, [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild),
Python 3 and a systemd user session:

```sh
scripts/release.sh
scripts/install-user.sh
```

## Development

[docs/dev.md](docs/dev.md) describes the toolchain, the scripts (`scripts/check.sh` runs format, lint
and tests), the crate layout and the headless UI tests.

The `reference/` folder holds the C# source being ported. It will be deleted once gitextrust reaches
parity.

## License and credits

gitextrust is licensed under the GNU General Public License, version 3 only (`GPL-3.0-only`). See
[LICENSE](LICENSE).

It is derived from [Git Extensions](https://github.com/gitextensions/gitextensions), copyright the Git
Extensions contributors, by way of the Avalonia port
[gitext-linux](https://github.com/AlessandroTelesca/gitext-linux). The application icon is the Git
Extensions logo. [NOTICE.md](NOTICE.md) lists the sources and licences of the icons and fonts,
including [Fugue Icons](https://p.yusukekamiyamane.com/) by Yusuke Kamiyamane (CC BY 3.0).
