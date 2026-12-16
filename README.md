# Task Runners for OpenIDEA

Turns the tasks of these runners into run configurations:

| Runner                               | Detected by                                         | Listed with              | Runs as            |
| ------------------------------------ | --------------------------------------------------- | ------------------------ | ------------------ |
| [go-task](https://taskfile.dev)      | `Taskfile.yml` (and the other official names)       | `task --list-all --json` | `task <name>`      |
| [mise](https://mise.jdx.dev)         | `mise.toml`, `.mise.toml`, `mise/config.toml`, `.mise/config.toml` | `mise tasks ls --json`   | `mise run <name>`  |
| [moon](https://moonrepo.dev)         | `.moon/workspace.yml`                               | `moon query tasks --json` | `moon run <target>` |

npm/pnpm scripts, deno tasks, composer scripts, make, just and rake are detected by the IDE itself.

Each runner needs its program granted in Settings › Plugins (`process:task`, `process:mise`,
`process:moon`), which is also where you point it at a different executable. Tasks are re-listed
when a runner's config files change, or with **Task Runners: Refresh Tasks**.

## Requirements

OpenIDEA with plugin API **1.24** and `run.refresh-configurations`
([l0ng-ai/openidea#10189](https://github.com/l0ng-ai/openidea/pull/10189)): `v0.1.61-nightly.20261215`
or later. Earlier IDEs refuse the package.

## Develop

```sh
cargo test
openidea-plugin build   # → dist/plugin.wasm, then check
openidea-plugin link
```

Adding a runner is one row in `RUNNERS` (`src/lib.rs`) plus its marker files in `plugin.toml`.
