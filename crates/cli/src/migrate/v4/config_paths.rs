//! Report root-sensitive invocations without changing shared path settings.

use rustc_hash::FxHashMap;
use std::path::{Path, PathBuf};

use super::files::Edit;
use super::invocation_files::{Kind, Note, line_of, script_values};
use super::support::{self, yaml::YamlNode};
use serde_json::Value;

pub(super) fn merged(dir: &Path, path: &Path, source: &str) -> Result<Value, String> {
    let format = super::config_format(path);
    let mut value = super::parse(source, format)?;
    if value.get("extends").is_some() {
        value = support::effective_migration_input(dir, path, |_, _, _| Ok(()))?.0;
    }
    if let Some(map) = value.as_object_mut() {
        if let Some(old) = map.remove("duplicates") {
            map.entry("duplication").or_insert(old);
        }
        if let Some(ws) = map.get_mut("workspaces").and_then(Value::as_object_mut)
            && let Some(old) = ws.remove("packages")
        {
            ws.entry("patterns").or_insert(old);
        }
    }
    Ok(value)
}

pub(super) fn note(root: &Path, file: &Path) -> String {
    let base = file.parent().unwrap_or(file);
    let shown = |path: &Path| {
        path.strip_prefix(base)
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/")
    };
    format!(
        "For root `{}`, v4 reads path globs relative to the directory of `{}`. Check the globs for this root. The migration keeps the paths unchanged",
        shown(root),
        shown(file)
    )
}

/// Cache one decision per config file, even for long command lists.
#[derive(Default)]
pub(super) struct SharedConfigs(FxHashMap<PathBuf, bool>);

impl SharedConfigs {
    pub(super) fn remember(&mut self, path: PathBuf) {
        self.0.insert(path, true);
    }

    pub(super) fn contains(&self, path: &Path) -> bool {
        self.0.get(path) == Some(&true)
    }

    fn affected(
        &mut self,
        project: &Path,
        cwd: &Path,
        root: &str,
        config: Option<&str>,
    ) -> Option<String> {
        if root.contains(['$', '`']) {
            return None;
        }
        let root = fallow_io::path_guard::lexically_normalized(&cwd.join(root));
        if !root.starts_with(project)
            || fallow_io::path_guard::outside_link(project, &root).is_some()
        {
            return None;
        }
        let path = match config {
            Some(file) => fallow_io::path_guard::lexically_normalized(&cwd.join(file)),
            None => support::find_config_file(&root)?,
        };
        let base = path.parent()?;
        if base == root || !root.starts_with(base) {
            return None;
        }
        // Reuse the ancestor already read for the migration itself. A
        // command in a project file cannot authorize more reads outside it.
        if !base.starts_with(project) {
            return self.contains(&path).then(|| note(&root, &path));
        }
        let affected = self.0.entry(path.clone()).or_insert_with(|| {
            Edit::read(project, &path)
                .ok()
                .and_then(|file| merged(project, &path, &file.before).ok())
                .is_some_and(|doc| support::has_root_sensitive_globs(&doc))
        });
        affected.then(|| note(&root, &path))
    }

    pub(super) fn source_notes(&mut self, project: &Path, source: &str) -> Vec<Note> {
        let mut notes = Vec::new();
        for (index, line) in source
            .lines()
            .enumerate()
            .filter(|(_, s)| s.contains("--root"))
        {
            for note in self.script_notes(project, project, line) {
                notes.push((index + 1, note));
            }
        }
        notes
    }

    fn script_notes(&mut self, project: &Path, cwd: &Path, script: &str) -> Vec<String> {
        super::invocations::project_paths(script)
            .into_iter()
            .filter_map(|(root, config)| self.affected(project, cwd, &root, config.as_deref()))
            .collect()
    }

    pub(super) fn collect(
        &mut self,
        project: &Path,
        path: &Path,
        kind: Kind,
        source: &str,
        notes: &mut Vec<Note>,
    ) {
        if matches!(kind, Kind::PackageJson) {
            for (start, end) in script_values(source) {
                if let Ok(script) = serde_json::from_str::<String>(&source[start..end]) {
                    let cwd = path.parent().unwrap_or(project);
                    for note in self.script_notes(project, cwd, &script) {
                        notes.push((line_of(source, start), note));
                    }
                }
            }
            return;
        }
        let Ok(document) = support::yaml::parse_with_locations(source) else {
            return;
        };
        let root = document.root();
        let mut scan = |node: YamlNode<'_>, key: &str, config_key: &str| {
            let Some(value) = node.get(key) else { return };
            let config = node.get(config_key).and_then(|n| n.as_str());
            if let Some(note) = value
                .as_str()
                .and_then(|v| self.affected(project, project, v, config))
            {
                notes.push((
                    value.byte_range().map_or(1, |r| line_of(source, r.start)),
                    note,
                ));
            }
        };
        scan_inputs(root, kind, &mut scan);
        let keys: &[&str] = if matches!(kind, Kind::Workflow) {
            &["run"]
        } else {
            &["script", "before_script", "after_script"]
        };
        let lines: Vec<_> = source.lines().map(str::to_owned).collect();
        for span in super::yaml_commands::command_spans(&lines, keys, |_| true) {
            if let super::yaml_commands::Found::Command { line, start, end } = span {
                for note in self.script_notes(project, project, &lines[line][start..end]) {
                    notes.push((line + 1, note));
                }
            }
        }
    }
}

fn scan_inputs<'a>(
    root: YamlNode<'a>,
    kind: Kind,
    scan: &mut impl FnMut(YamlNode<'a>, &str, &str),
) {
    if matches!(kind, Kind::Workflow) {
        for job in root
            .get("jobs")
            .and_then(|jobs| jobs.as_mapping())
            .into_iter()
            .flat_map(|map| map.values())
        {
            for step in job
                .get("steps")
                .and_then(|steps| steps.as_sequence())
                .into_iter()
                .flatten()
            {
                if step
                    .get("uses")
                    .and_then(|u| u.as_str())
                    .is_some_and(|u| u.starts_with("fallow-rs/fallow@"))
                    && let Some(inputs) = step.get("with")
                {
                    scan(inputs, "root", "config");
                }
            }
        }
    } else {
        for parent in
            std::iter::once(root).chain(root.as_mapping().into_iter().flat_map(|map| map.values()))
        {
            if let Some(vars) = parent.get("variables") {
                scan(vars, "FALLOW_ROOT", "FALLOW_CONFIG");
            }
        }
    }
}
