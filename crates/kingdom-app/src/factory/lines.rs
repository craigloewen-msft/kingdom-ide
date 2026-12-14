//! Finding the lines a project's work can run on.
//!
//! Three layers, the nearest winning by id: the project's own
//! `<project>/.factory/lines/*.toml`, the user's `~/.factory/lines/*.toml`,
//! then the built-in lines compiled into `kingdom_core::pipeline`. A file that
//! does not parse is reported and left out; the layers beneath still apply.

use kingdom_core::pipeline::layered;
use kingdom_core::{LineError, LineOrigin, Pipeline};
use std::path::Path;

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
}
