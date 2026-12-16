//! Run configurations for task runners the IDE doesn't detect itself.
//!
//! The configuration export has 2 s and no process access worth trusting, so it
//! only reads a per-project cache from storage. Listing tasks happens in events
//! (files changed, a timer on a cache miss, the Refresh command), which then call
//! `host::refresh_run_configurations` (API 1.24) to make the IDE re-read the cache.

use openidea_plugin::{
    Error, Event, Invocation, Plugin, PluginRunConfiguration, Project, RunConfigurations, host, register_plugin,
};
use serde_json::Value;

struct Runner {
    program: &'static str,
    markers: &'static [&'static str],
    list: &'static [&'static str],
    run: &'static [&'static str],
    parse: fn(&Value) -> Vec<(String, String)>,
}

// ponytail: one row per runner; add a runner by adding a row (and its markers to plugin.toml).
const RUNNERS: &[Runner] = &[
    Runner {
        program: "task",
        markers: &[
            "Taskfile.yml", "taskfile.yml", "Taskfile.yaml", "taskfile.yaml",
            "Taskfile.dist.yml", "taskfile.dist.yml", "Taskfile.dist.yaml", "taskfile.dist.yaml",
        ],
        list: &["--list-all", "--json"],
        run: &[],
        parse: |v| named(v["tasks"].as_array(), "name", "desc"),
    },
    Runner {
        program: "mise",
        markers: &["mise.toml", ".mise.toml", "mise/config.toml", ".mise/config.toml"],
        list: &["tasks", "ls", "--json"],
        run: &["run"],
        parse: |v| named(v.as_array(), "name", "description"),
    },
    Runner {
        program: "moon",
        markers: &[".moon/workspace.yml", ".moon/workspace.yaml"],
        list: &["query", "tasks", "--json"],
        run: &["run"],
        // {"tasks": {"<project>": {"<task>": {"target": "<project>:<task>", "description"?}}}}
        parse: |v| {
            let Some(projects) = v["tasks"].as_object() else { return Vec::new() };
            projects
                .iter()
                .flat_map(|(project, tasks)| tasks.as_object().into_iter().flatten().map(move |(id, t)| (project, id, t)))
                .map(|(project, id, t)| {
                    let target = t["target"].as_str().map_or_else(|| format!("{project}:{id}"), str::to_owned);
                    (target, t["description"].as_str().unwrap_or_default().to_owned())
                })
                .collect()
        },
    },
];

fn named(items: Option<&Vec<Value>>, name: &str, desc: &str) -> Vec<(String, String)> {
    items
        .into_iter()
        .flatten()
        .filter_map(|t| Some((t[name].as_str()?.to_owned(), t[desc].as_str().unwrap_or_default().to_owned())))
        .collect()
}

const SYNC_TIMER: &str = "sync";
const WATCH: &[&str] = &[
    "**/Taskfile*.yml", "**/Taskfile*.yaml", "**/taskfile*.yml", "**/taskfile*.yaml",
    "**/mise.toml", "**/.mise.toml", "mise/**", ".mise/**", "**/mise.*.toml", "**/.mise.*.toml",
    ".moon/**", "**/moon.yml", "**/moon.yaml",
];

fn cache_key(root: &str) -> String {
    format!("configs:{root}")
}

/// Lists every runner's tasks in `project`, caches them and asks the IDE to re-read them.
fn sync(project: &Project) -> Result<usize, Error> {
    let root = project.root()?;
    let mut configs = Vec::new();
    for r in RUNNERS {
        if !r.markers.iter().any(|m| project.read_file(m).is_ok()) {
            continue;
        }
        let args: Vec<String> = r.list.iter().map(|a| (*a).to_owned()).collect();
        // Not granted, not installed or a broken config: that runner just contributes nothing.
        let Ok(out) = project.run_process(r.program, &args, None) else { continue };
        let Ok(json) = serde_json::from_str::<Value>(&out.stdout) else { continue };
        for (name, desc) in (r.parse)(&json) {
            configs.push(serde_json::json!({
                "id": format!("{}:{name}", r.program),
                "name": if desc.is_empty() { format!("{} {name}", r.program) } else { format!("{} {name} — {desc}", r.program) },
                "program": r.program,
                "args": r.run.iter().map(|a| (*a).to_owned()).chain([name]).collect::<Vec<_>>(),
            }));
        }
    }
    host::storage::set(&cache_key(&root), &Value::Array(configs.clone()).to_string())?;
    host::refresh_run_configurations(Some(project))?;
    Ok(configs.len())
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
            let project = match event {
                Event::FilesChanged(c) => host::projects()
                    .unwrap_or_default()
                    .into_iter()
                    .find(|p| p.root().ok().as_deref() == c.project.as_deref()),
                Event::Timer(id) if id == SYNC_TIMER => {
                    // Fill every open project that has no cache yet.
                    for p in host::projects().unwrap_or_default() {
                        if p.root().is_ok_and(|r| host::storage::get(&cache_key(&r)).ok().flatten().is_none()) {
                            let _ = sync(&p);
                        }
                    }
                    None
                }
                _ => None,
            };
            if let Some(p) = project {
                let _ = sync(&p);
            }
        }
    }
}

impl RunConfigurations for TaskRunners {
    fn configurations(&mut self, root: &str) -> Vec<PluginRunConfiguration> {
        let Some(cached) = host::storage::get(&cache_key(root)).ok().flatten() else {
            // First listing: fill the cache outside this 2 s export (refresh is invalid in here).
            let _ = host::schedule(SYNC_TIMER, 250);
            return Vec::new();
        };
        let items: Vec<Value> = serde_json::from_str(&cached).unwrap_or_default();
        items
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

    #[test]
    fn lists_tasks_of_every_runner_and_refreshes() {
        let host = MockHost::install().with_capabilities(&[
            "project.read",
            "events",
            "storage",
            "process:task",
            "process:mise",
            "process:moon",
        ]);
        host.set_project_root(Some("/p"));
        host.add_file("Taskfile.yml", "");
        host.add_file("mise.toml", "");
        host.add_file(".moon/workspace.yml", "");
        host.on_process("task", |_, _| ok(r#"{"tasks":[{"name":"build","desc":"Build it"}]}"#));
        host.on_process("mise", |_, _| ok(r#"[{"name":"lint","description":""}]"#));
        host.on_process("moon", |_, _| ok(r#"{"tasks":{"app":{"test":{"target":"app:test"}}}}"#));

        let mut plugin = TaskRunners;
        // Cache miss: nothing yet, a timer is scheduled.
        assert!(plugin.configurations("/p").is_empty());

        let inv = host.invocation();
        assert_eq!(plugin.run_command("refresh", &inv, None).unwrap().as_deref(), Some("3 tasks found"));
        assert_eq!(host.refreshed_run_configurations(), vec![Some("/p".to_owned())]);

        let got: Vec<_> = plugin.configurations("/p").into_iter().map(|c| (c.id, c.name, c.program, c.args)).collect();
        assert_eq!(
            got,
            vec![
                ("task:build".into(), "task build — Build it".into(), "task".into(), vec!["build".into()]),
                ("mise:lint".into(), "mise lint".into(), "mise".into(), vec!["run".into(), "lint".into()]),
                ("moon:app:test".into(), "moon app:test".into(), "moon".into(), vec!["run".into(), "app:test".into()]),
            ]
        );
    }
}
