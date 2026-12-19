# Agent bootstrap

Set up Root on one machine. Root is the machine: Nix, reproducible, one local MCP server. It is not the multiplayer room, and it does not scan the repo.

```bash
root init
root agent list
root setup --detect-agent
root setup --detect-agent --apply
root connect
```

## Install

Nix is required. The installer offers Determinate Nix if it is missing.

```bash
curl -fsSL https://boringinfra.company/root/install.sh | sh
root doctor
```

If `/usr/local/bin` is writable, the default install goes there; `--system` forces `/usr/local/bin` and may use sudo, while an unwritable `/usr/local/bin` defaults to `~/.local/bin` without sudo, and `--prefix` never uses sudo.

## Commands

`root init` is the same as `root workspace init`. It creates the workspace. It does not install packages.

`root agent list` shows whether Codex, Claude Code, and OpenCode are on PATH, with version and warnings.

`root setup --detect-agent` is a dry run. It prints which present agents would get a Root MCP entry. It writes nothing.

`root setup --detect-agent --apply` writes the Root stdio server (`root` / `mcp` / `serve`) into each present agent's config. Running it twice does not change a matching entry. A different existing Root command is left untouched and reported as an error. A backup named with the suffix `.root-setup-backup` is written before the first mutation. If OpenCode has `opencode.jsonc` and no `opencode.json`, setup stops before writing, because a new `opencode.json` would hide the JSONC file.

Setup does not request a root password, does not store credentials, and does not enable connector write tools.

`root connect` prints MCP status. It does not start a foreground daemon. `root mcp serve` is what agents launch, and that starts rootd.

`root mcp status` already exists.

`root agent protocol` prints the Safe Install Protocol. `--json` is the global flag.
