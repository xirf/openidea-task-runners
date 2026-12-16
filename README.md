# Task Runners for OpenIDEA

Finds the tasks of these runners and offers them as run configurations, with a ▶ button
beside each task in its config file:

| Runner                          | Detected by                                     | Listed with                         | Runs as             |
| ------------------------------- | ----------------------------------------------- | ----------------------------------- | ------------------- |
| [go-task](https://taskfile.dev) | `Taskfile.yml` (and the other official names)   | `task --list-all --json`            | `task <name>`       |
| [mise](https://mise.jdx.dev)    | `mise.toml`, `.mise.toml`, `mise/config.toml`   | `mise tasks ls --json`              | `mise run <name>`   |
| [moon](https://moonrepo.dev)    | `.moon/workspace.yml`                           | `moon query tasks --json`           | `moon run <target>` |
| [Invoke](https://www.pyinvoke.org) | `tasks.py` importing `invoke`                | `invoke --list --list-format=json`  | `invoke <name>`     |
| [Earthly](https://earthly.dev)  | `Earthfile`                                     | `earthly ls`                        | `earthly +<target>` |
| [Mage](https://magefile.org)    | `magefile.go`                                   | `mage -l`                           | `mage <target>`     |

npm/pnpm scripts, deno tasks, composer scripts, make, just and rake are detected by the IDE itself.

When a project has tasks of a runner you haven't decided on, a notification asks whether to add
them (**Add** / **Ignore**). Nothing runs before you choose Add. If the runner's program isn't
allowed yet, Settings › Plugins opens at the plugin's permissions; allow it there (that is also
where you choose a different executable) and the tasks are listed. Tasks are listed again when a
config file changes, or with **Task Runners: Refresh Tasks**, which also asks again about
runners you dismissed.

## Requirements

OpenIDEA with plugin API **1.24** and `run.refresh-configurations`
([l0ng-ai/openidea#10189](https://github.com/l0ng-ai/openidea/pull/10189)): `v0.1.61-nightly.20261215`
or later. Earlier IDEs refuse the package.

## Try it

[`examples/playground`](examples/playground) has a config file for every runner:

```sh
openidea-plugin link        # in this folder
```

then Settings › Plugins › Reload, and open `examples/playground` as a project.

## Develop

```sh
cargo test
openidea-plugin build   # → dist/plugin.wasm, then check
```

Adding a runner is one row in `RUNNERS` (`src/lib.rs`) plus its marker files in `plugin.toml`
(at most 16) and its config files in `WATCH`.
