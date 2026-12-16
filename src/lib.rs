//! Run configurations, gutter run buttons and a "tasks detected" prompt for task
//! runners the IDE doesn't detect itself.
//!
//! The configuration export has 2 s, so it only reads a per-project cache from
//! storage. Listing tasks happens in events (files changed, a timer on a cache miss,
//! commands), which then call `host::refresh_run_configurations` (API 1.24).

use openidea_plugin::{
    Context, Error, Event, Invocation, NotificationAction, NotificationLevel, Plugin,
    PluginRunConfiguration, Project, RunConfigurations, host, language_features::{Document, GutterAction},
    language_features::LanguageFeatures, register_plugin,
};
use serde_json::Value;

struct Runner {
    /// Config id prefix and the key of the user's add/ignore choice.
    id: &'static str,
    label: &'static str,
    program: &'static str,
    /// Root-relative files that mean "this project uses it"; also in plugin.toml.
    markers: &'static [&'static str],
    /// A marker counts only if it contains one of these (empty: any content).
    needles: &'static [&'static str],
    list: &'static [&'static str],
    run: &'static [&'static str],
    /// The list command's stdout → (task, description).
    parse: fn(&str) -> Vec<(String, String)>,
    /// Is this file name one of its config files (for gutter buttons)?
    config: fn(&str) -> bool,
    /// A config file's text and folder name → (0-based line, task) for gutter buttons.
    lines: fn(&str, &str) -> Vec<(u32, String)>,
}

// ponytail: one row per runner; adding a runner is a row here plus its markers and
// watch globs in plugin.toml / WATCH.
const RUNNERS: &[Runner] = &[
    Runner {
        id: "task",
        label: "go-task",
        program: "task",
        markers: &["Taskfile.yml", "taskfile.yml", "Taskfile.yaml", "taskfile.yaml", "Taskfile.dist.yml", "Taskfile.dist.yaml"],
        needles: &[],
        list: &["--list-all", "--json"],
        run: &[],
        parse: |s| json(s, |v| named(v["tasks"].as_array(), "name", "desc")),
        config: |f| f.to_ascii_lowercase().starts_with("taskfile") && (f.ends_with(".yml") || f.ends_with(".yaml")),
        lines: |t, _| yaml_children(t, "tasks"),
    },
    Runner {
        id: "mise",
        label: "mise",
        program: "mise",
        markers: &["mise.toml", ".mise.toml", "mise/config.toml", ".mise/config.toml"],
        needles: &[],
        list: &["tasks", "ls", "--json"],
        run: &["run"],
        parse: |s| json(s, |v| named(v.as_array(), "name", "description")),
        config: |f| f.ends_with(".toml") && f.trim_start_matches('.').starts_with("mise") || f == "config.toml",
        lines: |t, _| toml_tables(t, "tasks"),
    },
    Runner {
        id: "moon",
        label: "moon",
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
        config: |f| f == "moon.yml" || f == "moon.yaml",
        // A project's id defaults to its folder name; `gutter_actions` falls back to a unique `:<task>`.
        lines: |t, dir| yaml_children(t, "tasks").into_iter().map(|(l, n)| (l, format!("{dir}:{n}"))).collect(),
    },
    Runner {
        id: "invoke",
        label: "Invoke",
        program: "invoke",
        markers: &["tasks.py"],
        needles: &["from invoke", "import invoke"],
        list: &["--list", "--list-format=json"],
        run: &[],
        parse: |s| json(s, |v| invoke_tasks(v, "")),
        config: |f| f == "tasks.py",
        // Invoke names `def build_docs` as `build-docs`.
        lines: |t, _| {
            let mut out = Vec::new();
            let mut decorated = false;
            for (i, line) in t.lines().enumerate() {
                if line.starts_with("@task") || line.starts_with("@invoke.task") {
                    decorated = true;
                } else if let Some(rest) = line.strip_prefix("def ").filter(|_| decorated) {
                    let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                    out.push((i as u32, name.replace('_', "-")));
                    decorated = false;
                } else if !line.starts_with('@') && !line.trim().is_empty() {
                    decorated = false;
                }
            }
            out
        },
    },
    Runner {
        id: "earthly",
        label: "Earthly",
        program: "earthly",
        markers: &["Earthfile"],
        needles: &[],
        list: &["ls"],
        run: &[],
        // One `+target` per line.
        parse: |s| s.lines().map(str::trim).filter(|l| l.starts_with('+')).map(|l| (l.to_owned(), String::new())).collect(),
        config: |f| f == "Earthfile",
        lines: |t, _| {
            t.lines()
                .enumerate()
                .filter_map(|(i, l)| {
                    let name = l.strip_suffix(':')?;
                    let ok = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
                    ok.then(|| (i as u32, format!("+{name}")))
                })
                .collect()
        },
    },
    Runner {
        id: "mage",
        label: "Mage",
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
        config: |f| f == "magefile.go",
        lines: |t, _| {
            t.lines()
                .enumerate()
                .filter_map(|(i, l)| {
                    let rest = l.strip_prefix("func ")?;
                    let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
                    let exported = name.starts_with(|c: char| c.is_ascii_uppercase());
                    (exported && rest[name.len()..].starts_with('(')).then(|| (i as u32, name))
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

/// Keys one level below a top-level `section:` in YAML.
fn yaml_children(text: &str, section: &str) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let (mut inside, mut indent) = (false, None);
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let depth = line.len() - line.trim_start().len();
        if depth == 0 {
            inside = line.trim_end() == format!("{section}:");
            indent = None;
            continue;
        }
        if !inside || *indent.get_or_insert(depth) != depth || line.trim_start().starts_with('-') {
            continue;
        }
        if let Some((key, _)) = line.trim().split_once(':') {
            out.push((i as u32, key.trim_matches(['"', '\'']).to_owned()));
        }
    }
    out
}

/// `[section.name]` tables, and `name = …` keys directly under `[section]`, in TOML.
fn toml_tables(text: &str, section: &str) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    let mut in_section = false;
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if let Some(header) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_section = header == section;
            if let Some(name) = header.strip_prefix(section).and_then(|n| n.strip_prefix('.')) {
                out.push((i as u32, name.trim_matches('"').to_owned()));
            }
        } else if in_section && let Some((key, _)) = line.split_once('=') {
            out.push((i as u32, key.trim().trim_matches('"').to_owned()));
        }
    }
    out
}

const SYNC_TIMER: &str = "sync";
const RESYNC_TIMER: &str = "resync";
const WATCH: &[&str] = &[
    "**/Taskfile*.yml", "**/Taskfile*.yaml", "**/taskfile*.yml", "**/taskfile*.yaml",
    "**/mise.toml", "**/.mise.toml", "mise/**", ".mise/**", "**/mise.*.toml", "**/.mise.*.toml",
    ".moon/**", "**/moon.yml", "**/moon.yaml", "**/tasks.py", "**/Earthfile", "magefile.go",
];

fn cache_key(root: &str) -> String {
    format!("configs:{root}")
}

fn choice_key(root: &str, runner: &str) -> String {
    format!("choice:{root}:{runner}")
}

fn cached(root: &str) -> Vec<Value> {
    host::storage::get(&cache_key(root)).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn present(project: &Project, r: &Runner) -> bool {
    r.markers.iter().filter_map(|m| project.read_file(m).ok()).any(|t| r.needles.is_empty() || r.needles.iter().any(|n| t.contains(n)))
}

#[derive(Default)]
struct Synced {
    tasks: usize,
    /// Runners the user added whose program isn't granted yet.
    denied: Vec<&'static str>,
}

/// Lists the tasks of every runner the user added, caches them and asks the IDE to
/// re-read them. Asks once (or again with `ask`) about runners not decided yet.
fn sync(project: &Project, ask: bool) -> Result<Synced, Error> {
    let root = project.root()?;
    let mut configs = Vec::new();
    let mut result = Synced::default();
    let mut undecided = Vec::new();
    for r in RUNNERS.iter().filter(|r| present(project, r)) {
        match host::storage::get(&choice_key(&root, r.id))?.as_deref() {
            Some("add") => {}
            Some("asked") if !ask => continue,
            Some("ignore") => continue,
            _ => {
                undecided.push(r);
                continue;
            }
        }
        let args: Vec<String> = r.list.iter().map(|a| (*a).to_owned()).collect();
        let out = match project.run_process(r.program, &args, None) {
            Ok(out) => out,
            Err(Error::Denied(_)) => {
                result.denied.push(r.program);
                continue;
            }
            // Not installed or a broken config: that runner contributes nothing.
            Err(_) => continue,
        };
        for (name, desc) in (r.parse)(&out.stdout) {
            configs.push(serde_json::json!({
                "id": format!("{}:{name}", r.id),
                "name": if desc.is_empty() { format!("{} {name}", r.program) } else { format!("{} {name} — {desc}", r.program) },
                "program": r.program,
                "args": r.run.iter().map(|a| (*a).to_owned()).chain([name]).collect::<Vec<_>>(),
            }));
        }
    }
    result.tasks = configs.len();
    host::storage::set(&cache_key(&root), &Value::Array(configs).to_string())?;
    host::refresh_run_configurations(Some(project))?;
    if !undecided.is_empty() {
        let ids = undecided.iter().map(|r| r.id).collect::<Vec<_>>().join(",");
        let labels = undecided.iter().map(|r| r.label).collect::<Vec<_>>().join(", ");
        for r in &undecided {
            host::storage::set(&choice_key(&root, r.id), "asked")?;
        }
        let action = |label: &str, command: &str| NotificationAction {
            label: label.into(),
            command: command.into(),
            argument: Some(ids.clone()),
        };
        project.notify(
            NotificationLevel::Info,
            "Tasks detected",
            &format!("This project has {labels} tasks. Add them to the run configurations?"),
            &[action("Add", "add"), action("Ignore", "ignore")],
        )?;
    }
    Ok(result)
}

fn choose(inv: &Invocation, arg: Option<&str>, choice: &str) -> Result<Project, Error> {
    let project = inv.project().ok_or_else(|| Error::Invalid("no project is open".into()))?;
    let root = project.root()?;
    for id in arg.unwrap_or_default().split(',').filter(|id| RUNNERS.iter().any(|r| r.id == *id)) {
        host::storage::set(&choice_key(&root, id), choice)?;
    }
    Ok(project)
}

fn report(project: &Project, s: Synced) -> Result<Option<String>, Error> {
    if s.denied.is_empty() {
        return Ok(Some(format!("{} tasks found", s.tasks)));
    }
    // The grant lives in Settings › Plugins; open it there instead of explaining where it is.
    host::open_permissions()?;
    let programs = s.denied.iter().map(|p| format!("process:{p}")).collect::<Vec<_>>().join(", ");
    project.notify(
        NotificationLevel::Info,
        "Allow Task Runners to run its programs",
        &format!("Grant {programs}, then run Task Runners: Refresh Tasks."),
        &[NotificationAction { label: "Refresh Tasks".into(), command: "refresh".into(), argument: None }],
    )?;
    Ok(None)
}

#[derive(Default)]
struct TaskRunners;

impl Plugin for TaskRunners {
    fn activate(&mut self, ctx: &Context) -> Result<(), Error> {
        // A new grant restarts the plugin: list again so the newly allowed runner shows up.
        let grants = ctx.capabilities.iter().filter(|c| c.starts_with("process:")).cloned().collect::<Vec<_>>().join(",");
        if host::storage::get("grants")?.is_some_and(|g| g != grants) {
            let _ = host::schedule(RESYNC_TIMER, 250);
        }
        host::storage::set("grants", &grants)?;
        host::subscribe_paths("files-changed", WATCH)
    }

    fn run_command(&mut self, id: &str, inv: &Invocation, arg: Option<&str>) -> Result<Option<String>, Error> {
        match id {
            "refresh" => {
                let project = inv.project().ok_or_else(|| Error::Invalid("no project is open".into()))?;
                report(&project, sync(&project, true)?)
            }
            "add" => {
                let project = choose(inv, arg, "add")?;
                report(&project, sync(&project, false)?)
            }
            "ignore" => {
                choose(inv, arg, "ignore")?;
                Ok(None)
            }
            "run" => {
                let config = arg.ok_or_else(|| Error::Invalid("no task".into()))?;
                host::start_run(config, &[], false)?;
                Ok(None)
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
                        let _ = sync(p, false);
                        let _ = p.refresh_line_markers(None);
                    }
                }
                Event::Timer(id) if id == SYNC_TIMER || id == RESYNC_TIMER => {
                    for p in host::projects().unwrap_or_default() {
                        let missing = p.root().is_ok_and(|r| host::storage::get(&cache_key(&r)).ok().flatten().is_none());
                        if id == RESYNC_TIMER || missing {
                            let _ = sync(&p, false);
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

impl LanguageFeatures for TaskRunners {
    /// ▶ beside each task in a config file, for tasks already in the run configurations.
    fn gutter_actions(&mut self, doc: &Document) -> Vec<GutterAction> {
        let mut parts = doc.path.rsplit(['/', '\\']);
        let file = parts.next().unwrap_or_default();
        let dir = parts.next().unwrap_or_default();
        let Some(runner) = RUNNERS.iter().find(|r| (r.config)(file)) else { return Vec::new() };
        let Some(root) = host::project_of(&doc.path).and_then(|p| p.root().ok()) else { return Vec::new() };
        let ids: Vec<String> = cached(&root).iter().filter_map(|c| c["id"].as_str().map(str::to_owned)).collect();
        let prefix = format!("{}:", runner.id);
        (runner.lines)(&doc.text, dir)
            .into_iter()
            .filter_map(|(line, task)| {
                let exact = format!("{prefix}{task}");
                let id = if ids.contains(&exact) {
                    exact
                } else {
                    // Case (Mage) or a moon project id that isn't the folder name.
                    let short = task.rsplit(':').next().unwrap_or(&task).to_ascii_lowercase();
                    let mut hits = ids.iter().filter(|id| {
                        id.starts_with(&prefix) && {
                            let rest = id[prefix.len()..].to_ascii_lowercase();
                            rest == short || rest.ends_with(&format!(":{short}"))
                        }
                    });
                    let hit = hits.next()?.clone();
                    if hits.next().is_some() {
                        return None;
                    }
                    hit
                };
                Some(GutterAction {
                    line,
                    icon: Some("run".into()),
                    tooltip: format!("Run {}", &id[prefix.len()..]),
                    command: "run".into(),
                    argument: Some(id),
                })
            })
            .collect()
    }
}

register_plugin!(TaskRunners, run_configurations, language_features);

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
    fn asks_first_then_lists_every_added_runner() {
        let host = host();
        let mut plugin = TaskRunners;
        let inv = host.invocation();

        // Cache miss: nothing yet, a timer is scheduled.
        assert!(plugin.configurations("/p").is_empty());

        // Nothing is listed or run before the user says Add.
        assert_eq!(plugin.run_command("refresh", &inv, None).unwrap().as_deref(), Some("0 tasks found"));
        assert!(host.process_runs().is_empty());
        let asked = host.project_notifications();
        assert_eq!(asked.len(), 1);
        // Not asked again on the next change.
        sync(&host::projects().unwrap()[0], false).unwrap();
        assert_eq!(host.project_notifications().len(), 1);

        let all = "task,mise,moon,invoke,earthly,mage";
        assert_eq!(plugin.run_command("add", &inv, Some(all)).unwrap().as_deref(), Some("9 tasks found"));
        assert!(host.refreshed_run_configurations().contains(&Some("/p".to_owned())));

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
    fn ignored_runner_is_not_listed() {
        let host = host();
        let mut plugin = TaskRunners;
        let inv = host.invocation();
        plugin.run_command("ignore", &inv, Some("task,mise,moon,invoke,earthly,mage")).unwrap();
        assert_eq!(plugin.run_command("refresh", &inv, None).unwrap().as_deref(), Some("0 tasks found"));
        assert!(host.project_notifications().is_empty());
        assert!(host.process_runs().is_empty());
    }

    #[test]
    fn gutter_buttons_for_listed_tasks() {
        let host = host();
        let mut plugin = TaskRunners;
        plugin.run_command("add", &host.invocation(), Some("task,mage")).unwrap();
        let doc = |path: &str, text: &str| Document { path: path.into(), language: String::new(), version: 1, text: text.into() };

        let task = plugin.gutter_actions(&doc("/p/Taskfile.yml", TASKFILE));
        // `test` isn't in the listed tasks, so only `build` gets a button.
        assert_eq!(task.iter().map(|a| (a.line, a.argument.clone().unwrap())).collect::<Vec<_>>(), [(3, "task:build".into())]);

        let mage = plugin.gutter_actions(&doc("/p/magefile.go", "//go:build mage\npackage main\nfunc Build() error {\n\treturn nil\n}\nfunc InstallDeps() {}\nfunc helper() {}\n"));
        let lines: Vec<_> = mage.iter().map(|a| (a.line, a.argument.clone().unwrap())).collect();
        assert_eq!(lines, [(2, "mage:build".into()), (5, "mage:installDeps".into())]);
    }

    #[test]
    fn parses_config_lines() {
        assert_eq!(toml_tables("[tasks.lint]\nrun = 'x'\n[tasks]\nfmt = 'y'\n[env]\nA = '1'\n", "tasks"), [(0, "lint".into()), (3, "fmt".into())]);
        assert_eq!((RUNNERS[4].lines)("VERSION 0.8\nbuild:\n    RUN x\ntest:\n", ""), [(1, "+build".into()), (3, "+test".into())]);
        assert_eq!(
            (RUNNERS[3].lines)("from invoke import task\n\n@task\ndef build_docs(c):\n    pass\n\ndef helper():\n    pass\n", ""),
            [(3, "build-docs".into())]
        );
    }
}
