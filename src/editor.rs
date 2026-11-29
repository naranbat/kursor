use crate::{Result, local_ui};
use kursor::config::{self, Config};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
};
use tiny_http::{Method, Request};
use yaml_edit::{Document, Mapping, YamlNode};

const MAX_CONFIG: usize = 256 * 1024;

pub fn launch(path: &Path) -> Result<()> {
    let mut command = Command::new(std::env::current_exe()?);
    command
        .arg("--edit-config")
        .arg("--config")
        .arg(path)
        .stdin(Stdio::null());
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn run(path: &Path) -> Result<()> {
    config::create_default(path)?;
    let path = fs::canonicalize(path)?;
    let defaults: Value = serde_yaml_ng::from_str(&config::default_yaml())?;
    local_ui::run(false, |route, request| match (request.method(), route) {
        (&Method::Get, "") => (
            200,
            "text/html; charset=utf-8",
            include_str!("editor/index.html").into(),
        ),
        (&Method::Get, "editor.css") => (200, "text/css", include_str!("editor/editor.css").into()),
        (&Method::Get, "editor.js") => (
            200,
            "text/javascript; charset=utf-8",
            include_str!("editor/editor.js").into(),
        ),
        (&Method::Get, "state") => local_ui::json(state(&path, &defaults)),
        (&Method::Post, "save") => match save_request(&path, request) {
            Ok(()) => local_ui::json(state(&path, &defaults)),
            Err(error) => (400, "text/plain; charset=utf-8", error.to_string()),
        },
        _ => local_ui::not_found(),
    })
}

fn source(path: &Path) -> Result<String> {
    let mut yaml = String::new();
    fs::File::open(path)?
        .take(MAX_CONFIG as u64 + 1)
        .read_to_string(&mut yaml)?;
    if yaml.len() > MAX_CONFIG {
        return Err("configuration exceeds 256 KiB".into());
    }
    Ok(yaml)
}

fn revision(yaml: &str) -> String {
    let mut hasher = DefaultHasher::new();
    yaml.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn state(path: &Path, defaults: &Value) -> Result<String> {
    let yaml = source(path)?;
    Ok(json!({
        "revision": revision(&yaml),
        "path": path.display().to_string(),
        "yaml": yaml,
        "current": serde_yaml_ng::from_str::<Value>(&yaml).ok(),
        "warning": Config::parse(&yaml).err(),
        "defaults": defaults,
    })
    .to_string())
}

#[derive(Deserialize)]
struct Save {
    revision: String,
    #[serde(flatten)]
    change: Change,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Change {
    Yaml(String),
    Fields(Vec<Field>),
}

#[derive(Deserialize)]
struct Field {
    path: Vec<Segment>,
    value: Value,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Segment {
    Key(String),
    Index(usize),
}

fn save_request(path: &Path, request: &mut Request) -> Result<()> {
    let mut bytes = Vec::new();
    request
        .as_reader()
        .take(MAX_CONFIG as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CONFIG {
        return Err("configuration request exceeds 256 KiB".into());
    }
    let change: Save = serde_json::from_slice(&bytes)?;
    let original = source(path)?;
    if change.revision != revision(&original) {
        return Err("The file changed on disk. Reload the editor before applying changes.".into());
    }
    let yaml = match change.change {
        Change::Yaml(yaml) => yaml,
        Change::Fields(changes) => patch(&original, &changes)?,
    };
    Config::parse(&yaml)?;
    if yaml != original {
        let mut temp =
            tempfile::NamedTempFile::new_in(path.parent().ok_or("missing config directory")?)?;
        temp.as_file()
            .set_permissions(fs::metadata(path)?.permissions())?;
        temp.write_all(yaml.as_bytes())?;
        temp.as_file().sync_all()?;
        if source(path)? != original {
            return Err(
                "The file changed on disk. Reload the editor before applying changes.".into(),
            );
        }
        temp.persist(path)?;
    }
    Ok(())
}

fn patch(yaml: &str, changes: &[Field]) -> Result<String> {
    let document: Document = yaml.parse()?;
    let defaults: Document = config::default_yaml().parse()?;
    let root = document
        .as_mapping()
        .ok_or("configuration must be a YAML mapping")?;
    let fallback = defaults.as_mapping().expect("default YAML is a mapping");
    for field in changes {
        if field.path.len() > 8
            || !(field.value.is_boolean() || field.value.is_number() || field.value.is_string())
        {
            return Err("invalid settings field".into());
        }
        let [Segment::Key(key), tail @ ..] = field.path.as_slice() else {
            return Err("invalid settings field path".into());
        };
        if !matches!(
            key.as_str(),
            "behavior" | "keymap" | "grids" | "monitors" | "style"
        ) {
            return Err("unknown settings section".into());
        }
        let value: Document = serde_yaml_ng::to_string(&field.value)?.parse()?;
        let value = value.as_scalar().ok_or("expected a scalar field value")?;
        set_mapping(&root, fallback.get(key.as_str()), key, tail, &value)?;
    }
    Ok(document.to_string())
}

fn set_mapping(
    mapping: &Mapping,
    defaults: Option<YamlNode>,
    key: &str,
    path: &[Segment],
    value: &yaml_edit::Scalar,
) -> Result<()> {
    if path.is_empty() {
        mapping.set(key, value);
        return Ok(());
    }
    if mapping.get(key).is_none() {
        if matches!(path[0], Segment::Index(_)) {
            mapping.set(
                key,
                defaults
                    .as_ref()
                    .ok_or("add a grid in the YAML tab before editing its fields")?,
            );
        } else {
            mapping.set(key, Mapping::new());
        }
    }
    set_child(
        mapping
            .get(key)
            .ok_or("could not create settings section")?,
        defaults,
        path,
        value,
    )
}

fn set_child(
    node: YamlNode,
    defaults: Option<YamlNode>,
    path: &[Segment],
    value: &yaml_edit::Scalar,
) -> Result<()> {
    match path {
        [Segment::Key(key), tail @ ..] => {
            let map = node.as_mapping().ok_or("expected a mapping in settings")?;
            let fallback = defaults.and_then(|defaults| defaults.get(key.as_str()));
            set_mapping(map, fallback, key, tail, value)
        }
        [Segment::Index(index), tail @ ..] => {
            let sequence = node.as_sequence().ok_or("expected a list in settings")?;
            let child = sequence.get(*index).ok_or("grid index is out of range")?;
            let fallback = defaults.and_then(|defaults| defaults.get_item(*index));
            if tail.is_empty() {
                return sequence
                    .set(*index, value)
                    .then_some(())
                    .ok_or_else(|| "grid index is out of range".into());
            }
            set_child(child, fallback, tail, value)
        }
        [] => Err("missing settings field".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_edits_keep_comments_order_and_unrelated_values() {
        let yaml =
            "# Kursor\nstyle:\n  font: Inter # chosen font\n  opacity: 0.8 # dim\nversion: 1\n";
        let fields = serde_json::from_value::<Vec<Field>>(json!([
            {"path":["style","opacity"], "value": 0.6},
            {"path":["keymap","show_overlay"], "value":"F8 tap"},
            {"path":["behavior","free_mode","auto_off_s"], "value": 20},
        ]))
        .unwrap();
        let edited = patch(yaml, &fields).unwrap();
        assert!(
            edited.starts_with(
                "# Kursor\nstyle:\n  font: Inter # chosen font\n  opacity: 0.6 # dim\nversion: 1\n"
            ),
            "{edited}"
        );
        let settings = Config::parse(&edited).unwrap();
        assert_eq!(settings.behavior.free_mode.auto_off_s, 20);
        assert_eq!(settings.style.opacity, 0.6);
    }

    #[test]
    fn edits_grid_values_in_flow_mappings() {
        let yaml = config::default_yaml();
        let fields = serde_json::from_value::<Vec<Field>>(json!([
            {"path":["grids",0,"nudge","per_cell"], "value":16}
        ]))
        .unwrap();
        let edited = patch(&yaml, &fields).unwrap();
        let settings = Config::parse(&edited).unwrap();
        assert_eq!(settings.grids[0].nudge.per_cell, 16);
    }
}
