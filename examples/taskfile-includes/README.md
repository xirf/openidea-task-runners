# Included Taskfiles regression

Open **this folder** in the OpenIDEA desktop app with go-task on PATH and this
branch's plugin linked or built; allow the task executable, choose Add for
detected tasks, and run **Task Runners: Refresh Tasks**.

1. Open `Taskfile.yml`, click the build gutter button: Run must print `root-build`.
2. Open `Tasks1.yml` (no Taskfile prefix), click build: Run must print
   `tools-build`; click `lint:fast`: Run must print `tools-lint`.
3. Open `nested/Taskfile_1.yml`, click build: Run must print `other-build`.
4. Open `unrelated.yml`: no task-runner gutter button should appear.
5. Add a new task under `tasks:` in `Tasks1.yml` and save. Check that the task
   appears in the run configurations and its gutter button runs the new
   command. If the IDE does not refresh existing gutter buttons, reopen
   the file or use Refresh Tasks.

The run configurations should include `build`, `tools:build`,
`tools:lint:fast` and `other:build`. `Tool build` is a display label, not a
runnable command. All three build buttons must run their own namespace,
not the root task.

The mock-host Rust regression tests cover the mapping and refresh; the
desktop smoke check is required before merging.
