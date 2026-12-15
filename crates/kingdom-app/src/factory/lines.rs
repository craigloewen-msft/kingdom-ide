//! Finding the lines a project's work can run on.
//!
//! Three layers, the nearest winning by id: the project's own
//! `<project>/.factory/lines/*.toml`, the user's `~/.factory/lines/*.toml`,
//! then the built-in lines compiled into `kingdom_core::pipeline`. A file that
//! does not parse is reported and left out; the layers beneath still apply.
//!
//! Changes are written to the project's own file. A built-in or profile line
//! is first copied there whole (`materialise`), so a change made for one
//! project never reaches another. Fields are edited with `toml_edit`, which
//! keeps the user's comments and layout, and the result must parse as a line
//! before it replaces the file.

use kingdom_core::pipeline::layered;
use kingdom_core::{LineError, LineOrigin, Pipeline};
use std::path::{Path, PathBuf};

/// The lines available to a project, and any files that could not be read.
pub fn for_project(project_root: &Path) -> (Vec<Pipeline>, Vec<LineError>) {
    let mut errors = Vec::new();
    let project = read_dir(
        &project_root.join(".factory").join("lines"),
        LineOrigin::Project,
        &mut errors,
    );
    let profile = read_dir(
        &crate::profile::home().join("lines"),
        LineOrigin::Profile,
        &mut errors,
    );
    (
        layered(vec![project, profile, Pipeline::built_ins()]),
        errors,
    )
}

/// One line by id, or why not.
pub fn find(project_root: &Path, id: &str) -> Result<Pipeline, String> {
    let (lines, errors) = for_project(project_root);
    lines.into_iter().find(|l| l.id == id).ok_or_else(|| {
        match errors
            .iter()
            .find(|e| e.file.starts_with(&format!("{id}.")))
        {
            Some(e) => format!("The {id} line could not be read: {e}"),
            None => format!("There is no line called {id}."),
        }
    })
}

/// Where a project's own copy of a line lives.
pub fn project_file(project_root: &Path, id: &str) -> PathBuf {
    project_root
        .join(".factory")
        .join("lines")
        .join(format!("{id}.toml"))
}

/// Makes sure the project has its own file for `id`, copying the line it
/// sees now (profile or built-in) if not. Returns the file's path.
pub fn materialise(project_root: &Path, id: &str) -> Result<PathBuf, String> {
    let path = project_file(project_root, id);
    if path.exists() {
        return Ok(path);
    }
    let line = find(project_root, id)?;
    write_checked(&path, id, &line.to_toml())?;
    Ok(path)
}

/// The text of the project's file for `id`, or what it would be once copied.
pub fn raw(project_root: &Path, id: &str) -> Result<String, String> {
    let path = project_file(project_root, id);
    if path.exists() {
        return std::fs::read_to_string(&path).map_err(|e| e.to_string());
    }
    Ok(find(project_root, id)?.to_toml())
}

/// Replaces the project's file for `id` with `text`, if it reads as a line.
pub fn write_raw(project_root: &Path, id: &str, text: &str) -> Result<Pipeline, String> {
    write_checked(&project_file(project_root, id), id, text)
}

/// Sets fields of a line, by key: `autonomy`, `isolation`, `wip`,
/// `sample_every`, `repair_loops`, `auto_dispatch`, `name`, `budget.usd`,
/// `budget.wall_minutes`. An empty value removes an optional field.
pub fn set_fields(
    project_root: &Path,
    id: &str,
    edits: &[(&str, &str)],
) -> Result<Pipeline, String> {
    let path = materialise(project_root, id)?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{id}.toml is not TOML: {e}"))?;
    for (key, value) in edits {
        set_one(&mut doc, key, value.trim())?;
    }
    write_checked(&path, id, &doc.to_string())
}

/// Sets a line's autonomy level for one project.
pub fn set_autonomy(
    project_root: &Path,
    id: &str,
    level: kingdom_core::Autonomy,
) -> Result<Pipeline, String> {
    set_fields(project_root, id, &[("autonomy", &level.0.to_string())])
}

/// Sets the model stage `index` of a line runs on, for one project; an empty
/// `model` removes it, so the station's default applies.
pub fn set_stage_model(
    project_root: &Path,
    id: &str,
    index: usize,
    model: &str,
) -> Result<Pipeline, String> {
    let path = materialise(project_root, id)?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{id}.toml is not TOML: {e}"))?;
    let stage = doc
        .get_mut("stage")
        .and_then(|s| s.as_array_of_tables_mut())
        .and_then(|a| a.get_mut(index))
        .ok_or_else(|| format!("The {id} line has no stage {}.", index + 1))?;
    if model.is_empty() {
        stage.remove("model");
    } else {
        stage["model"] = toml_edit::value(model);
    }
    write_checked(&path, id, &doc.to_string())
}

fn set_one(doc: &mut toml_edit::DocumentMut, key: &str, value: &str) -> Result<(), String> {
    use toml_edit::{value as v, Item};
    let int = || {
        value
            .parse::<i64>()
            .map_err(|_| format!("{key} must be a whole number, not \"{value}\"."))
    };
    match key {
        "autonomy" | "repair_loops" | "sample_every" => doc[key] = v(int()?),
        "wip" if value.is_empty() || value == "none" => {
            doc.remove(key);
        }
        "wip" => doc[key] = v(int()?),
        "isolation" | "auto_dispatch" | "name" => doc[key] = v(value),
        "budget.usd" | "budget.wall_minutes" => {
            let field = &key["budget.".len()..];
            if !doc.contains_key("budget") {
                let mut table = toml_edit::InlineTable::new();
                table.set_dotted(false);
                doc["budget"] = v(table);
            }
            let budget = doc["budget"]
                .as_table_like_mut()
                .ok_or("budget is not a table.")?;
            if value.is_empty() || value == "none" {
                budget.remove(field);
            } else if field == "usd" {
                let usd = value
                    .parse::<f64>()
                    .map_err(|_| format!("budget.usd must be a number, not \"{value}\"."))?;
                budget.insert(field, Item::Value(usd.into()));
            } else {
                budget.insert(field, Item::Value(int()?.into()));
            }
        }
        other => return Err(format!("A line has no setting called {other}.")),
    }
    Ok(())
}

/// Writes `text` to `path` only if it parses as the line `id`; atomically.
fn write_checked(path: &Path, id: &str, text: &str) -> Result<Pipeline, String> {
    let file = format!("{id}.toml");
    let line = Pipeline::from_toml(
        id,
        &file,
        text,
        LineOrigin::Project(path.display().to_string()),
    )
    .map_err(|e| e.to_string())?;
    let dir = path.parent().ok_or("A line file needs a folder.")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".{file}.tmp"));
    std::fs::write(&tmp, text).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
    Ok(line)
}

fn read_dir(
    dir: &Path,
    origin: fn(String) -> LineOrigin,
    errors: &mut Vec<LineError>,
) -> Vec<Pipeline> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "toml"))
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| {
            let id = path.file_stem()?.to_string_lossy().to_string();
            let file = path.file_name()?.to_string_lossy().to_string();
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => {
                    errors.push(LineError {
                        file,
                        field: String::new(),
                        message: e.to_string(),
                    });
                    return None;
                }
            };
            match Pipeline::from_toml(&id, &file, &text, origin(path.display().to_string())) {
                Ok(line) => Some(line),
                Err(e) => {
                    errors.push(e);
                    None
                }
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_station_model_is_written_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let _p = crate::profile::testing::Profile::at(&dir.path().join("profile"));
        let project = dir.path().join("web");
        let line = set_stage_model(&project, "feature", 1, "copilot/claude-opus-5.5").unwrap();
        assert_eq!(
            line.stages[1].model.as_deref(),
            Some("copilot/claude-opus-5.5")
        );
        assert_eq!(
            find(&project, "feature").unwrap().stages[1]
                .model
                .as_deref(),
            Some("copilot/claude-opus-5.5")
        );
        let line = set_stage_model(&project, "feature", 1, "").unwrap();
        assert_eq!(line.stages[1].model, None);
        assert!(set_stage_model(&project, "feature", 99, "x").is_err());
    }

    #[test]
    fn a_project_line_overrides_the_built_in_and_a_bad_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let _p = crate::profile::testing::Profile::at(&dir.path().join("profile"));
        let project = dir.path().join("web");
        let lines = project.join(".factory").join("lines");
        std::fs::create_dir_all(&lines).unwrap();
        std::fs::write(
            lines.join("bug-fix.toml"),
            "name = \"Bug fix (ours)\"\naccepts = [\"bug\"]\n\
             [[stage]]\nkind = \"build\"\n[[stage]]\nkind = \"qc\"\n",
        )
        .unwrap();
        std::fs::write(lines.join("broken.toml"), "[[stage]]\nkind = \"weld\"\n").unwrap();

        let (found, errors) = for_project(&project);
        let ours = found.iter().find(|l| l.id == "bug-fix").unwrap();
        assert_eq!(ours.name, "Bug fix (ours)");
        assert!(matches!(ours.origin, LineOrigin::Project(_)));
        assert!(found.iter().any(|l| l.id == "change"), "built-ins remain");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].file, "broken.toml");
        assert!(find(&project, "broken")
            .unwrap_err()
            .contains("broken.toml"));
    }

    #[test]
    fn a_setting_copies_the_line_into_the_project_and_keeps_its_comments() {
        let dir = tempfile::tempdir().unwrap();
        let _p = crate::profile::testing::Profile::at(&dir.path().join("profile"));
        let project = dir.path().join("web");
        std::fs::create_dir_all(&project).unwrap();

        let line = set_fields(
            &project,
            "bug-fix",
            &[("isolation", "isolated"), ("wip", "2")],
        )
        .unwrap();
        assert_eq!(line.isolation, kingdom_core::Isolation::Isolated);
        assert_eq!(line.wip, Some(2));
        let path = project_file(&project, "bug-fix");
        assert!(path.exists(), "the built-in was copied into the project");

        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("# ours\n{text}")).unwrap();
        let line = set_autonomy(&project, "bug-fix", kingdom_core::Autonomy(3)).unwrap();
        assert_eq!(line.autonomy.0, 3);
        let line = set_fields(&project, "bug-fix", &[("budget.usd", "2.5"), ("wip", "")]).unwrap();
        assert_eq!(line.budget.usd, Some(2.5));
        assert_eq!(line.wip, None);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# ours"), "{text}");
        assert_eq!(find(&project, "bug-fix").unwrap().autonomy.0, 3);

        assert!(set_fields(&project, "bug-fix", &[("autonomy", "9")]).is_err());
        assert!(set_fields(&project, "bug-fix", &[("colour", "red")]).is_err());
        assert!(write_raw(&project, "bug-fix", "[[stage]]\nkind = \"weld\"\n").is_err());
        assert_eq!(
            find(&project, "bug-fix").unwrap().autonomy.0,
            3,
            "a bad edit is not written"
        );
    }
}
