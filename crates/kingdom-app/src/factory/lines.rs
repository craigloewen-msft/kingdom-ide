//! Finding the lines work runs on.
//!
//! Lines are global settings: the user's `~/.factory/lines/*.toml`, then the
//! built-in lines compiled into `kingdom_core::pipeline`, the profile's winning
//! by id. A file that does not parse is reported and left out; the built-in
//! line beneath still applies. A project's own `.factory/lines/` is not read:
//! one project must not run differently from the rest.
//!
//! Changes are written to the profile's file. A built-in line is first copied
//! there whole (`materialise`). Fields are edited with `toml_edit`, which keeps
//! the user's comments and layout, and the result must parse as a line before
//! it replaces the file.

use kingdom_core::pipeline::layered;
use kingdom_core::{LineError, LineOrigin, ModelEffort, Pipeline};
use std::path::{Path, PathBuf};

/// Every line, and any files that could not be read.
pub fn all() -> (Vec<Pipeline>, Vec<LineError>) {
    let mut errors = Vec::new();
    let profile = read_dir(&lines_dir(), LineOrigin::Profile, &mut errors);
    (layered(vec![profile, Pipeline::built_ins()]), errors)
}

fn lines_dir() -> PathBuf {
    crate::profile::home().join("lines")
}

/// One line by id, or why not.
pub fn find(id: &str) -> Result<Pipeline, String> {
    let (lines, errors) = all();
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

/// Where the user's own copy of a line lives.
pub fn own_file(id: &str) -> PathBuf {
    lines_dir().join(format!("{id}.toml"))
}

/// Makes sure the profile has its own file for `id`, copying the built-in
/// line if not. Returns the file's path.
pub fn materialise(id: &str) -> Result<PathBuf, String> {
    let path = own_file(id);
    if path.exists() {
        return Ok(path);
    }
    let line = find(id)?;
    write_checked(&path, id, &line.to_toml())?;
    Ok(path)
}

/// The text of the profile's file for `id`, or what it would be once copied.
pub fn raw(id: &str) -> Result<String, String> {
    let path = own_file(id);
    if path.exists() {
        return std::fs::read_to_string(&path).map_err(|e| e.to_string());
    }
    Ok(find(id)?.to_toml())
}

/// Replaces the profile's file for `id` with `text`, if it reads as a line.
pub fn write_raw(id: &str, text: &str) -> Result<Pipeline, String> {
    write_checked(&own_file(id), id, text)
}

/// Sets fields of a line, by key: `isolation`, `wip`, `repair_loops`, `auto_dispatch`, `name`, `budget.usd`,
/// `budget.wall_minutes`. An empty value removes an optional field.
pub fn set_fields(id: &str, edits: &[(&str, &str)]) -> Result<Pipeline, String> {
    edit(id, |doc| {
        for (key, value) in edits {
            set_one(doc, key, value.trim())?;
        }
        Ok(())
    })
}

/// Sets the model stage `index` of a line runs on; an empty `model` removes
/// it, so the station's default applies.
pub fn set_stage_model(id: &str, index: usize, model: &str) -> Result<Pipeline, String> {
    set_stage_key(id, index, "model", model)
}

/// Sets how hard stage `index`'s model reasons; `None` is the model's default.
pub fn set_stage_effort(
    id: &str,
    index: usize,
    effort: Option<ModelEffort>,
) -> Result<Pipeline, String> {
    set_stage_key(id, index, "effort", effort.map_or("", |e| e.wire_name()))
}

fn set_stage_key(id: &str, index: usize, key: &str, value: &str) -> Result<Pipeline, String> {
    edit(id, |doc| {
        let stage = doc
            .get_mut("stage")
            .and_then(|s| s.as_array_of_tables_mut())
            .and_then(|a| a.get_mut(index))
            .ok_or_else(|| format!("The {id} line has no stage {}.", index + 1))?;
        if value.is_empty() {
            stage.remove(key);
        } else {
            stage[key] = toml_edit::value(value);
        }
        Ok(())
    })
}

fn edit(
    id: &str,
    change: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<(), String>,
) -> Result<Pipeline, String> {
    let path = materialise(id)?;
    let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .map_err(|e| format!("{id}.toml is not TOML: {e}"))?;
    change(&mut doc)?;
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
        "repair_loops" => doc[key] = v(int()?),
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
        LineOrigin::Profile(path.display().to_string()),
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
    fn a_station_model_and_effort_are_written_and_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let _p = crate::profile::testing::Profile::at(&dir.path().join("profile"));
        let line = set_stage_model("feature", 1, "copilot/claude-opus-5.5").unwrap();
        assert_eq!(
            line.stages[1].model.as_deref(),
            Some("copilot/claude-opus-5.5")
        );
        let line = set_stage_effort("feature", 1, Some(ModelEffort::High)).unwrap();
        assert_eq!(line.stages[1].effort, Some(ModelEffort::High));
        let found = find("feature").unwrap();
        assert_eq!(found.stages[1].effort, Some(ModelEffort::High));
        assert_eq!(
            found.stages[1].model.as_deref(),
            Some("copilot/claude-opus-5.5")
        );
        let line = set_stage_model("feature", 1, "").unwrap();
        assert_eq!(line.stages[1].model, None);
        let line = set_stage_effort("feature", 1, None).unwrap();
        assert_eq!(line.stages[1].effort, None);
        assert!(set_stage_model("feature", 99, "x").is_err());
    }

    #[test]
    fn a_project_file_is_ignored_and_a_bad_profile_file_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile");
        let _p = crate::profile::testing::Profile::at(&profile);
        let project_lines = dir.path().join("web").join(".factory").join("lines");
        std::fs::create_dir_all(&project_lines).unwrap();
        std::fs::write(
            project_lines.join("bug-fix.toml"),
            "name = \"Bug fix (project)\"\n[[stage]]\nkind = \"build\"\n",
        )
        .unwrap();
        let lines = profile.join("lines");
        std::fs::create_dir_all(&lines).unwrap();
        std::fs::write(
            lines.join("bug-fix.toml"),
            "name = \"Bug fix (ours)\"\naccepts = [\"bug\"]\n\
             [[stage]]\nkind = \"build\"\n[[stage]]\nkind = \"qc\"\n",
        )
        .unwrap();
        std::fs::write(lines.join("broken.toml"), "[[stage]]\nkind = \"weld\"\n").unwrap();

        let (found, errors) = all();
        let ours = found.iter().find(|l| l.id == "bug-fix").unwrap();
        assert_eq!(ours.name, "Bug fix (ours)");
        assert!(matches!(ours.origin, LineOrigin::Profile(_)));
        assert!(found.iter().any(|l| l.id == "change"), "built-ins remain");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].file, "broken.toml");
        assert!(find("broken").unwrap_err().contains("broken.toml"));
    }

    #[test]
    fn a_setting_copies_the_line_into_the_profile_and_keeps_its_comments() {
        let dir = tempfile::tempdir().unwrap();
        let _p = crate::profile::testing::Profile::at(&dir.path().join("profile"));

        let line = set_fields("bug-fix", &[("isolation", "isolated"), ("wip", "2")]).unwrap();
        assert_eq!(line.isolation, kingdom_core::Isolation::Isolated);
        assert_eq!(line.wip, Some(2));
        let path = own_file("bug-fix");
        assert!(path.exists(), "the built-in was copied into the profile");

        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, format!("# ours\n{text}")).unwrap();
        let line = set_fields("bug-fix", &[("repair_loops", "3")]).unwrap();
        assert_eq!(line.repair_loops, 3);
        let line = set_fields("bug-fix", &[("budget.usd", "2.5"), ("wip", "")]).unwrap();
        assert_eq!(line.budget.usd, Some(2.5));
        assert_eq!(line.wip, None);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# ours"), "{text}");
        assert_eq!(find("bug-fix").unwrap().repair_loops, 3);

        assert!(set_fields("bug-fix", &[("autonomy", "2")]).is_err());
        assert!(set_fields("bug-fix", &[("colour", "red")]).is_err());
        assert!(write_raw("bug-fix", "[[stage]]\nkind = \"weld\"\n").is_err());
        assert_eq!(
            find("bug-fix").unwrap().repair_loops,
            3,
            "a bad edit is not written"
        );
    }
}
