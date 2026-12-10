# How builds run on Windows

Every repo builds the same way. This page is the shared part; each repo's README says which tools it needs and what it builds.

## Python and Git Bash
The pipeline is Python (`.agents/py/`, standard library only). The scripts agents run (`agent-build` and the rest) are small bash scripts that start it with the first Python 3.10 or newer they find (`py -3`, `python3`, `python`), so the commands stay `bash .agents/agent-build ...` everywhere. On the PC they run in **Git Bash** (it comes with [Git for Windows](https://gitforwindows.org/)), and Python needs to be installed from [python.org](https://www.python.org/downloads/) with "Add python.exe to PATH". The repos' hooks in `.agents/hooks/` stay bash scripts, run with that same Git Bash.

## Running a build
Open Git Bash in the repo's folder (`D:\dev\<repo>`) and run:

```
bash .agents/agent-build pc <branch>
```

It needs Git for Windows, Python, the GitHub CLI (`gh`) signed in, and the repo's own tools on the `PATH`. Agents run it the same way, in a Remote Control session on the PC. One build at a time runs across all repos (`D:\dev\.build-lock`); the others wait in line, first come first served (tickets in `D:\dev\.pipe\queue\`, which Pipe can reorder).

It then:
1. waits its turn, then checks out `<branch>` in `D:\dev\<repo>` (it stops if tracked files have changes) and goes on with that branch's own scripts;
2. shows the build live in **Pipe**, the tray app (`oleroma/pipe`): its steps with progress bars, status lines and log, with Cancel; without Pipe installed, a console window shows the log and Ctrl+C there cancels;
3. runs the repo's quick tests (`.agents/hooks/quick-test`);
4. takes the next build number and pushes it as a `build/<n>` tag;
5. builds with `.agents/hooks/build`;
6. puts the newest build files in `build\` and keeps the last 4 builds in `build\builds\<version>-<commit>\`;
7. installs the build: an APK on the phone over adb, a Windows app with the repo's `install` hook;
8. publishes the files as a pre-release on the `build/<n>` tag, so the phone can get them from Obtainium.

A PC build runs at low priority, so a game or other work gets the CPU first. While Olex games or does other heavy work, `bash .agents/agent-light on` makes every build, in every repo, run at idle priority on half the cores with less memory, and stop the build daemons it started when it ends, until `agent-light off`. Both profiles, normal and light, can be changed in Pipe's ⚙️ Settings (`D:\dev\.pipe\settings.json`, read by `.agents/py/settings.py`); a repo overrides single values in its own build settings (below), and the rest follow the PC's.

Each repo's own steps are its hooks in `.agents/hooks/`: `quick-test`, `build`, `full-check` and, in some repos, `install`. The full checks run once before a merge, with `bash .agents/agent-check pc <branch>`. Everything a build makes stays in the repo's `build\` folder, which git ignores.

## Run records
Every PC build, check and install writes its record to `D:\dev\.pipe\runs\<id>.json` (its steps, status lines, result and log path; the last 100 are kept), which Pipe shows. Making `<id>.cancel` next to it cancels the run.

## Git Bash traps
- Git Bash turns arguments that look like Unix paths into Windows paths. Set `MSYS_NO_PATHCONV=1` for adb paths such as `/sdcard`, and write `cmd //c` instead of `cmd /c`.
- Use relative paths for tools' variables (the Rust repos set `CARGO_TARGET_DIR=build/target`), and `cygpath -w` where a Windows tool needs a full path.
- Tools come from the `PATH` and their standard variables (`JAVA_HOME`, `ANDROID_HOME`), never a hardcoded path. A tool installed by hand goes in `D:\tools`.

## When the PC is off
The build waits for the PC. Only when Olex asks, it runs on GitHub instead (`agent-build ci`, the `fallback.yml` workflow), or in the cloud session itself for repos that can (`agent-build cloud`). Both publish the same pre-release.

Each repo's build settings live in `.agents/pipe.json` on main, set in Pipe (repo page, ⚙️ Build settings), which commits that one file to main itself. They say where `auto` builds, runs the full checks and publishes (`pc`, `ci`, or `pc-or-ci`: the PC, or CI while the PC is off). Where it runs is set for every repo in Pipe's ⚙️ Settings, and a repo's own page can override it; Pipe writes the setting for every repo into each repo's `pipe.json` as `follow`, because each repo, in CI or a cloud session, can read only its own files. With neither, it's the PC. They also say which build targets (build files by name without the version) `agent-install` leaves out, and give the repo's own Normal and Light profile values, which the pipeline applies through the environment, so no hook changes. Build speed settings (rust-lld, Gradle's configuration cache) aren't here: they live in each repo's own Cargo and Gradle config, so CI has them too. They're always read from `origin/main`, so a branch made earlier follows them too (`.agents/py/repo_settings.py`).
