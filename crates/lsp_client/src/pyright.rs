use std::path::Path;

use serde_json::{Value, json};

pub(crate) fn project_options(root: &Path, options: Option<Value>) -> Option<Value> {
    let env = root.join(".venv");
    let python = env.join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" });
    if !env.join("pyvenv.cfg").is_file() || !python.is_file() {
        return options;
    }
    let Some(path) = python.to_str() else { return options };
    let mut settings = options.unwrap_or_else(|| json!({}));
    if let Some(fields) = settings.as_object_mut()
        && !fields.contains_key("pythonPath")
        && let Some(section) = fields.entry("python").or_insert_with(|| json!({})).as_object_mut()
    {
        section.entry("pythonPath").or_insert_with(|| Value::String(path.to_owned()));
    }
    Some(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uses_the_project_interpreter_without_resolving_its_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let python = root.join(if cfg!(windows) { ".venv/Scripts/python.exe" } else { ".venv/bin/python" });
        assert_eq!(project_options(root, None), None);
        std::fs::create_dir_all(python.parent().unwrap()).unwrap();
        std::fs::write(&python, "").unwrap();
        assert_eq!(project_options(root, None), None);
        std::fs::write(root.join(".venv/pyvenv.cfg"), "home = test").unwrap();
        let settings = json!({"python": {"analysis": {"typeCheckingMode": "basic"}}});
        let detected = project_options(root, Some(settings.clone())).unwrap();
        assert_eq!(detected["python"]["pythonPath"], json!(python));
        assert_eq!(detected["python"]["analysis"], settings["python"]["analysis"]);
        let manual = json!({"python": {"pythonPath": "/custom/python"}});
        assert_eq!(project_options(root, Some(manual.clone())), Some(manual));
    }
}
