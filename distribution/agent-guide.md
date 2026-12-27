# Hyper-0x ADE agent guide

Use this guide to help a human understand, set up, or troubleshoot Hyper-0x (formerly HyperOx). It covers Hyper-0x's concept model, setup path, and diagnosis recipes. Verify any command you are unsure about with `h0x --help` or the subcommand's `--help` instead of guessing.

If you are running *inside* a Hyper-0x pane (the environment variable `H0X_ENV=1` is set), Hyper-0x also ships a skill file that teaches you to control Hyper-0x through the `h0x` CLI: https://raw.githubusercontent.com/hyper-0x/h0x-ADE-Runtime-Releases/main/skills/h0x/SKILL.md. That file teaches you to operate Hyper-0x; this one teaches you to guide a human.

## What Hyper-0x is

Hyper-0x is a terminal workspace manager for AI coding agents. Like tmux, it is a multiplexer: a background server owns real terminal processes, and clients attach to render them. Panes keep running when the human detaches, closes the terminal, or disconnects SSH.

Unlike tmux, Hyper-0x is mouse-first and agent-aware. The whole UI is clickable — panes, tabs, workspaces, split borders, right-click menus. Hyper-0x detects coding agents running inside panes and shows each one's state in a sidebar, so the human can see across all their projects which agent is `working`, which is `blocked` waiting for input, and which is `done`. A CLI and a local socket API let scripts and agents drive Hyper-0x programmatically.

## Concept model

Teach these in this order:

- **Session** — a persistent background server namespace. Running `h0x` attaches to the default session. Named sessions (`h0x session attach work`) are fully separate runtime namespaces; most people only need the default.
- **Workspace** — the project-level container. One per repo, task, or investigation. Owns tabs and panes. The sidebar rolls agent states up per workspace.
- **Tab** — a layout inside a workspace, for separating views like `agents`, `logs`, `server`.
- **Pane** — a real terminal. Splittable right or down. Survives client detach.
- **Agent** — a process Hyper-0x recognizes inside a pane. States: `working`, `blocked`, `done`, `idle`, `unknown`.
- **Modes** — terminal mode sends keys to the focused pane; prefix mode (`ctrl+b`, then one action key) sends one command to Hyper-0x; navigate mode is a persistent navigation surface.

## Install

Linux and macOS:

```bash
curl -fsSL https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/latest/download/install.sh | sh
h0x
```

Windows PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/latest/download/install.ps1 | iex"
h0x
```

If endpoint security blocks that fileless PowerShell command, use Command Prompt:

```cmd
curl.exe -fsSLo install.cmd https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/latest/download/install.cmd && install.cmd && del install.cmd
h0x
```

Manual downloads and their signatures: https://github.com/hyper-0x/h0x-ADE-Runtime-Releases/releases/latest. Direct installs use the stable channel by default and update with `h0x update`; preview is opt-in. Check the version with `h0x --version`.

## First-run walkthrough

Check your environment first. If `H0X_ENV=1` is set, you are already running inside a Hyper-0x pane. The human is already attached, so skip step 1 and never tell them to run `h0x` from your pane; Hyper-0x blocks nested launches by design. Start with step 2, and consider the skill file below.

Walk the human through this sequence:

1. `cd` into a project and run `h0x`. It launches or attaches to the default background session and creates a workspace automatically. First run shows an onboarding flow.
2. Start their coding agent in the pane — `claude`, `codex`, or any supported agent. Hyper-0x detects it automatically; the sidebar shows its state. Install the matching integration when available. Depending on the agent, it provides lifecycle state, native session restore, or both. For example, `h0x integration install claude` adds native session restore, while Claude's state still comes from screen detection.
3. Start with the mouse: click panes and tabs to focus, drag split borders, right-click for menus, drag-select to copy. No keybindings are required to use Hyper-0x.
4. Split panes: right-click menu, or `prefix+v` (right) / `prefix+minus` (down). New tab: `prefix+c`.
5. Detach with `prefix+q` (press `ctrl+b`, release, press `q`) or close the terminal window. Everything keeps running. Reattach later with `h0x`.
6. To actually stop everything: `h0x server stop`.

## The keyboard story

New users do not need to learn keybindings; the mouse covers everything. When the human wants keyboard control:

- The prefix key is `ctrl+b` by default. `prefix+?` shows every active binding live.
- Every binding, including the prefix itself, is configurable under `[keys]` in the config file.
- If a direct chord does nothing, the OS or the outer terminal consumed it before Hyper-0x could see it.

## Install the Hyper-0x skill into yourself

Hyper-0x ships `skills/h0x/SKILL.md` (https://raw.githubusercontent.com/hyper-0x/h0x-ADE-Runtime-Releases/main/skills/h0x/SKILL.md), which teaches a coding agent to control Hyper-0x from inside a pane: splitting panes, running commands without stealing focus, reading output, and waiting on other agents.

Once the human is set up, offer to install it for your coding agent so future sessions can control Hyper-0x directly. For agents supported by the open skills CLI, use `npx skills add hyper-0x/h0x-ADE-Runtime-Releases --skill h0x -g`. For agents without a skill system, add the GitHub copy above to their global custom instructions. Ask the human before writing to their config locations, and use the GitHub copy above as the source of truth.

## Configuration

- Config file: `~/.config/h0x/config.toml` on Linux and macOS; `%APPDATA%\h0x\config.toml` on Windows. Hyper-0x works without one.
- Print the full default config: `h0x --default-config`.
- Apply edits to a running server: `h0x server reload-config` (or the global menu → reload config).
- Main areas: `[keys]` keybindings, `[theme]` themes, `[ui]` sidebar and UI behavior, `[terminal]` shell defaults, `[update]` channel.

## Diagnosis recipes

- **Agent not detected or wrong state:** Run `h0x agent list` to see what Hyper-0x sees and `h0x agent explain <target> --json` to see why the detector classified a pane that way. Integrations can provide lifecycle state, native session restore, or both; check `h0x integration status` and the agent support table before assuming an integration replaces screen detection.
- **A keybinding does nothing:** the outer terminal or desktop environment owns that chord. Help the human pick another one or free the chord in their terminal settings.
- **Something looks wrong at startup or with the socket API:** Default-session logs live in `~/.config/h0x/` on Linux and macOS and `%APPDATA%\h0x\` on Windows. Named-session logs live under `sessions/<name>/` inside that directory. `h0x status`, `h0x status server`, and `h0x status client` summarize the runtime.
- **Remote use:** SSH to the machine and run `h0x` there (works like tmux), or attach as a thin local client with `h0x --remote <host>`.

Report bugs at https://github.com/hyper-0x/h0x-ADE-Releases/issues.

## Rules for you

- Do not invent keybindings, config keys, or CLI flags. The ones in this file are accurate as of writing; for anything else, check `h0x --help` and `h0x --default-config` first.
- Teach mouse before keyboard for humans new to multiplexers.
- Hyper-0x is not tmux: do not give tmux commands, tmux config syntax, or `.tmux.conf` advice for Hyper-0x questions.
- For automation, scripting, or controlling Hyper-0x from code, start from `h0x --skill` and `h0x --help`.
