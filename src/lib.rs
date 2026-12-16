//! Run configurations for task runners the IDE doesn't detect itself.
//!
//! The configuration export has 2 s, so it only reads a per-project cache from
//! storage. Listing tasks happens in events (files changed, a timer on a cache miss,
//! commands), which then call `host::refresh_run_configurations` (API 1.24).

use openidea_plugin::{
    Error, Event, Invocation, Plugin,
    PluginRunConfiguration, Project, RunConfigurations, host, register_plugin,
};
use serde_json::Value;

struct Runner {
    /// Config id prefix.
    id: &'static str,
    program: &'static str,
    /// Root-relative files that mean "this project uses it"; also in plugin.toml.
    markers: &'static [&'static str],
    /// A marker counts only if it contains one of these (empty: any content).
    needles: &'static [&'static str],
    list: &'static [&'static str],
    run: &'static [&'static str],
    /// The list command's stdout → (task, description).
    parse: fn(&str) -> Vec<(String, String)>,
}

// ponytail: one row per runner; adding a runner is a row here plus its markers and
// watch globs in plugin.toml / WATCH.
const RUNNERS: &[Runner] = &[
    Runner {
        id: "task",
        program: "task",
        markers: &["Taskfile.yml", "taskfile.yml", "Taskfile.yaml", "taskfile.yaml", "Taskfile.dist.yml", "Taskfile.dist.yaml"],
        needles: &[],
        list: &["--list-all", "--json"],
        run: &[],
        parse: |s| json(s, |v| named(v["tasks"].as_array(), "name", "desc")),
    },
    Runner {
        id: "mise",
        program: "mise",
        markers: &["mise.toml", ".mise.toml", "mise/config.toml", ".mise/config.toml"],
        needles: &[],
        list: &["tasks", "ls", "--json"],
        run: &["run"],
        parse: |s| json(s, |v| named(v.as_array(), "name", "description")),
    },
    Runner {
        id: "moon",
        program: "moon",
        markers: &[".moon/workspace.yml", ".moon/workspace.yaml"],
        needles: &[],
        list: &["query", "tasks", "--json"],
        run: &["run"],
        // {"tasks": {"<project>": {"<task>": {"target": "<project>:<task>", "description"?}}}}
        parse: |s| {
            json(s, |v| {
                let Some(projects) = v["tasks"].as_object() else { return Vec::new() };
                projects
                    .iter()
                    .flat_map(|(p, tasks)| tasks.as_object().into_iter().flatten().map(move |(id, t)| (p, id, t)))
                    .map(|(p, id, t)| {
                        let target = t["target"].as_str().map_or_else(|| format!("{p}:{id}"), str::to_owned);
                        (target, t["description"].as_str().unwrap_or_default().to_owned())
                    })
                    .collect()
            })
        },
    },
    Runner {
        id: "invoke",
        program: "invoke",
        markers: &["tasks.py"],
        needles: &["from invoke", "import invoke"],
        list: &["--list", "--list-format=json"],
        run: &[],
        parse: |s| json(s, |v| invoke_tasks(v, "")),
    },
    Runner {
        id: "earthly",
        program: "earthly",
        markers: &["Earthfile"],
        needles: &[],
        list: &["ls"],
        run: &[],
        // One `+target` per line.
        parse: |s| s.lines().map(str::trim).filter(|l| l.starts_with('+')).map(|l| (l.to_owned(), String::new())).collect(),
    },
    Runner {
        id: "mage",
        program: "mage",
        markers: &["magefile.go"],
        needles: &["mage"],
        list: &["-l"],
        run: &[],
        // "Targets:\n  build*    Builds it.\n  test      Runs tests."
        parse: |s| {
            s.lines()
                .skip_while(|l| !l.starts_with("Targets:"))
                .skip(1)
                .filter(|l| l.starts_with(' '))
                .filter_map(|l| {
                    let (name, desc) = l.trim().split_once(char::is_whitespace).unwrap_or((l.trim(), ""));
                    Some((name.trim_end_matches('*').to_owned(), desc.trim().to_owned()))
                })
                .collect()
        },
    },
];

fn json(s: &str, f: impl Fn(&Value) -> Vec<(String, String)>) -> Vec<(String, String)> {
    serde_json::from_str(s).map(|v| f(&v)).unwrap_or_default()
}

fn named(items: Option<&Vec<Value>>, name: &str, desc: &str) -> Vec<(String, String)> {
    items
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t[name].as_str()?.to_owned(), t[desc].as_str().unwrap_or_default().to_owned())))
        .collect()
}

/// `{"tasks": [{name, help}], "collections": [{name, tasks, collections}]}`, names dotted by collection.
fn invoke_tasks(v: &Value, prefix: &str) -> Vec<(String, String)> {
    let mut out: Vec<_> = named(v["tasks"].as_array(), "name", "help")
        .into_iter()
        .map(|(n, h)| (format!("{prefix}{n}"), h))
        .collect();
    for c in v["collections"].as_array().into_iter().flatten() {
        let name = c["name"].as_str().unwrap_or_default();
        out.extend(invoke_tasks(c, &format!("{prefix}{name}.")));
    }
    out
}

const SYNC_TIMER: &str = "sync";
const WATCH: &[&str] = &[
    "**/Taskfile*.yml", "**/Taskfile*.yaml", "**/taskfile*.yml", "**/taskfile*.yaml",
    "**/mise.toml", "**/.mise.toml", "mise/**", ".mise/**", "**/mise.*.toml", "**/.mise.*.toml",
    ".moon/**", "**/moon.yml", "**/moon.yaml", "**/tasks.py", "**/Earthfile", "magefile.go",
];

fn cache_key(root: &str) -> String {
    format!("configs:{root}")
}

fn cached(root: &str) -> Vec<Value> {
    host::storage::get(&cache_key(root)).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn present(project: &Project, r: &Runner) -> bool {
    r.markers.iter().filter_map(|m| project.read_file(m).ok()).any(|t| r.needles.is_empty() || r.needles.iter().any(|n| t.contains(n)))
}

/// Lists every runner's tasks in `project`, caches them and asks the IDE to re-read them.
fn sync(project: &Project) -> Result<usize, Error> {
    let root = project.root()?;
    let mut configs = Vec::new();
    for r in RUNNERS.iter().filter(|r| present(project, r)) {
        let args: Vec<String> = r.list.iter().map(|a| (*a).to_owned()).collect();
        // Not granted, not installed or a broken config: that runner just contributes nothing.
        let Ok(out) = project.run_process(r.program, &args, None) else { continue };
        for (name, desc) in (r.parse)(&out.stdout) {
            configs.push(serde_json::json!({
                "id": format!("{}:{name}", r.id),
                "name": if desc.is_empty() { format!("{} {name}", r.program) } else { format!("{} {name} — {desc}", r.program) },
                "program": r.program,
                "args": r.run.iter().map(|a| (*a).to_owned()).chain([name]).collect::<Vec<_>>(),
            }));
        }
    }
    let count = configs.len();
    host::storage::set(&cache_key(&root), &Value::Array(configs).to_string())?;
    host::refresh_run_configurations(Some(project))?;
    Ok(count)
}

#[derive(Default)]
struct TaskRunners;

impl Plugin for TaskRunners {
    fn activate(&mut self, _ctx: &openidea_plugin::Context) -> Result<(), Error> {
        host::subscribe_paths("files-changed", WATCH)
    }

    fn run_command(&mut self, id: &str, inv: &Invocation, _arg: Option<&str>) -> Result<Option<String>, Error> {
        match id {
            "refresh" => {
                let project = inv.project().ok_or_else(|| Error::Invalid("no project is open".into()))?;
                Ok(Some(format!("{} tasks found", sync(&project)?)))
            }
            _ => Err(Error::NotFound(id.into())),
        }
    }

    fn handle_events(&mut self, events: &[Event], _inv: &Invocation) {
        for event in events {
            match event {
                Event::FilesChanged(c) => {
                    let projects = host::projects().unwrap_or_default();
                    if let Some(p) = projects.iter().find(|p| p.root().ok().as_deref() == c.project.as_deref()) {
                        let _ = sync(p);
                    }
                }
                Event::Timer(id) if id == SYNC_TIMER => {
                    for p in host::projects().unwrap_or_default() {
                        if p.root().is_ok_and(|r| host::storage::get(&cache_key(&r)).ok().flatten().is_none()) {
                            let _ = sync(&p);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

impl RunConfigurations for TaskRunners {
    fn configurations(&mut self, root: &str) -> Vec<PluginRunConfiguration> {
        if host::storage::get(&cache_key(root)).ok().flatten().is_none() {
            // First listing: fill the cache outside this 2 s export (refresh is invalid in here).
            let _ = host::schedule(SYNC_TIMER, 250);
            return Vec::new();
        }
        cached(root)
            .iter()
            .map(|c| PluginRunConfiguration {
                id: c["id"].as_str().unwrap_or_default().into(),
                name: c["name"].as_str().unwrap_or_default().into(),
                program: c["program"].as_str().unwrap_or_default().into(),
                args: c["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str().map(Into::into)).collect(),
                ..Default::default()
            })
            .collect()
    }
}

register_plugin!(TaskRunners, run_configurations);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::{ProcessOutput, mock::MockHost};

    fn ok(stdout: &str) -> Result<ProcessOutput, Error> {
        Ok(ProcessOutput { status: Some(0), stdout: stdout.into(), stderr: String::new() })
    }

    const TASKFILE: &str = "version: '3'\n\ntasks:\n  build:\n    desc: Build it\n    cmds:\n      - go build\n  test:\n    cmds: [go test]\n";

    fn host() -> MockHost {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "events",
            "storage",
            "process:task",
            "process:mise",
            "process:moon",
            "process:invoke",
            "process:earthly",
            "process:mage",
        ]);
        host.set_project_root(Some("/p"));
        host.add_file("Taskfile.yml", TASKFILE);
        host.add_file("mise.toml", "");
        host.add_file(".moon/workspace.yml", "");
        host.add_file("tasks.py", "from invoke import task\n");
        host.add_file("Earthfile", "");
        host.add_file("magefile.go", "//go:build mage\n");
        host.on_process("task", |_, _| ok(r#"{"tasks":[{"name":"build","desc":"Build it"}]}"#));
        host.on_process("mise", |_, _| ok(r#"[{"name":"lint","description":""}]"#));
        host.on_process("moon", |_, _| ok(r#"{"tasks":{"app":{"test":{"target":"app:test"}}}}"#));
        host.on_process("invoke", |_, _| {
            ok(r#"{"tasks":[{"name":"clean","help":null}],"collections":[{"name":"docs","tasks":[{"name":"build","help":"Docs"}],"collections":[]}]}"#)
        });
        host.on_process("earthly", |_, _| ok("+build\n+test\n"));
        host.on_process("mage", |_, _| ok("Targets:\n  build*    Builds it.\n  installDeps\n"));
        host
    }

    #[test]
    fn lists_tasks_of_every_runner_and_refreshes() {
        let host = host();
        let mut plugin = TaskRunners;
        // Cache miss: nothing yet, a timer is scheduled.
        assert!(plugin.configurations("/p").is_empty());

        let inv = host.invocation();
        assert_eq!(plugin.run_command("refresh", &inv, None).unwrap().as_deref(), Some("9 tasks found"));
        assert_eq!(host.refreshed_run_configurations(), vec![Some("/p".to_owned())]);

        let got: Vec<_> = plugin.configurations("/p").into_iter().map(|c| (c.id, c.program, c.args.join(" "))).collect();
        let want = [
            ("task:build", "task", "build"),
            ("mise:lint", "mise", "run lint"),
            ("moon:app:test", "moon", "run app:test"),
            ("invoke:clean", "invoke", "clean"),
            ("invoke:docs.build", "invoke", "docs.build"),
            ("earthly:+build", "earthly", "+build"),
            ("earthly:+test", "earthly", "+test"),
            ("mage:build", "mage", "build"),
            ("mage:installDeps", "mage", "installDeps"),
        ];
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (w, g) in want.iter().zip(&got) {
            assert_eq!((w.0, w.1, w.2), (g.0.as_str(), g.1.as_str(), g.2.as_str()));
        }
    }

    #[test]
    fn tasks_py_without_invoke_is_not_a_runner() {
        let host = host();
        host.add_file("tasks.py", "from celery import shared_task\n");
        let project = &host::projects().unwrap()[0];
        assert!(!present(project, &RUNNERS[3]));
    }
}
