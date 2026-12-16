# Task Runners playground

Open this folder as a project in OpenIDEA with the Task Runners plugin linked.

1. A notification says which runners it found and asks to add their tasks. Choose **Add**.
2. If a runner's program isn't allowed yet, Settings › Plugins opens at the plugin's permissions:
   allow it, then choose **Refresh Tasks**.
3. The tasks appear in the run configurations, and the config files get a ▶ button beside each task.

Install the runners you want to try (each is optional):

```sh
brew install go-task mise moonrepo/tap/moon mage earthly   # moon is also `proto install moon`
pipx install invoke
```

| File                | Runner  | Tasks                       |
| ------------------- | ------- | --------------------------- |
| `Taskfile.yml`      | go-task | build, test, greet          |
| `mise.toml`         | mise    | lint, format, hello         |
| `apps/web/moon.yml` | moon    | web:dev, web:build          |
| `tasks.py`          | Invoke  | clean, build-docs           |
| `Earthfile`         | Earthly | +hello, +build (needs Docker to run) |
| `magefile.go`       | Mage    | build, installDeps          |
