//! Edits to `config.toml` that keep whatever an edit does not name: comments, other keys and other sections.
//! The desktop app's Settings window writes through here.

use std::path::Path;
use toml_edit::{Array, DocumentMut, Item, Table};

/// A value to write.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Setting<'a> {
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(&'a str),
    List(&'a [String]),
}

/// One change: set `key` in the table at the path `table` (`["keys", "chat"]` is `[keys.chat]`), or remove it
/// when `value` is `None`. A table that a removal leaves empty is removed with it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edit<'a> {
    pub table: &'a [&'a str],
    pub key: &'a str,
    pub value: Option<Setting<'a>>,
}

/// Applies `edits` in order to the file at `path`, under its lock, and writes the result atomically. A missing
/// file starts empty. Nothing is written when the file does not parse or an edit's path meets a value.
pub fn edit_config(path: &Path, edits: &[Edit]) -> Result<(), String> {
    let lock_path = path.with_file_name("config.toml.lock");
    let _lock = mu_common::fs::FileLock::exclusive(&lock_path).map_err(|e| format!("{}: {e}", lock_path.display()))?;
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("{}: {e}; fix it by hand", path.display()))?;
    for edit in edits {
        let at = edit.table.join(".");
        set(doc.as_table_mut(), edit.table, edit.key, edit.value.map(value), &at)
            .map_err(|why| format!("{}: {why}", path.display()))?;
    }
    mu_common::fs::write_atomic(path, doc.to_string().as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

fn value(v: Setting) -> toml_edit::Value {
    match v {
        Setting::Bool(b) => toml_edit::Value::from(b),
        Setting::Int(i) => toml_edit::Value::from(i),
        Setting::Float(f) => toml_edit::Value::from(f),
        Setting::Str(s) => toml_edit::Value::from(s),
        Setting::List(items) => {
            let mut a = Array::new();
            for s in items {
                a.push(s.as_str());
            }
            toml_edit::Value::Array(a)
        }
    }
}

fn set(t: &mut Table, path: &[&str], key: &str, v: Option<toml_edit::Value>, at: &str) -> Result<(), String> {
    let Some((head, rest)) = path.split_first() else {
        match v {
            Some(v) => {
                t.insert(key, Item::Value(v));
            }
            None => {
                t.remove(key);
            }
        }
        return Ok(());
    };
    if v.is_none() && !t.contains_key(head) {
        return Ok(());
    }
    let sub = t.entry(head).or_insert_with(|| {
        let mut sub = Table::new();
        sub.set_implicit(true);
        Item::Table(sub)
    });
    let sub = sub.as_table_mut().ok_or_else(|| format!("[{at}] is not a table; set it by hand"))?;
    let at = if at.is_empty() { head.to_string() } else { format!("{at}.{head}") };
    set(sub, rest, key, v, &at)?;
    let empty = sub.is_empty();
    if empty {
        t.remove(head);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, text: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("mu-config-edit-{}-{name}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, text).unwrap();
        path
    }

    fn done(path: &Path) {
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn edits_keep_comments_unknown_keys_and_other_sections() {
        let path = file(
            "keep",
            "# mine\n[theme]\nsource = \"nord\" # old\nfuture = 1\n\n[bell]\nturn_end = false\n\n[keys.chat]\nreply = \"ctrl+r\"\n",
        );
        let keys = ["x".to_string(), "ctrl+k".to_string()];
        edit_config(
            &path,
            &[
                Edit { table: &["theme"], key: "source", value: Some(Setting::Str("gruvbox")) },
                Edit { table: &["display"], key: "smooth_streaming", value: Some(Setting::Bool(false)) },
                Edit { table: &["keys", "jobs"], key: "kill", value: Some(Setting::List(&keys)) },
            ],
        )
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("# mine\n"), "{text}");
        assert!(
            text.contains("future = 1") && text.contains("[bell]") && text.contains("reply = \"ctrl+r\""),
            "{text}"
        );
        let c: crate::config::MuConfig = toml::from_str(&text).unwrap();
        assert_eq!(c.theme.source, "gruvbox");
        assert_eq!(c.display.smooth_streaming, Some(false));
        assert_eq!(c.keys.0["jobs"]["kill"].chords(), ["x", "ctrl+k"]);
        assert_eq!(c.keys.0["chat"]["reply"].chords(), ["ctrl+r"]);
        assert!(!c.bell.turn_end);
        done(&path);
    }

    #[test]
    fn a_removal_drops_the_key_and_any_table_it_empties() {
        let path = file("remove", "[keys.chat]\nreply = \"ctrl+r\"\n\n[notify]\nrequest = true\n");
        edit_config(&path, &[Edit { table: &["keys", "chat"], key: "reply", value: None }]).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("keys") && text.contains("[notify]"), "{text}");
        // Removing what is not there changes nothing and creates nothing.
        edit_config(&path, &[Edit { table: &["keys", "jobs"], key: "kill", value: None }]).unwrap();
        assert!(!std::fs::read_to_string(&path).unwrap().contains("jobs"));
        done(&path);
    }

    #[test]
    fn a_missing_file_is_created_with_the_section() {
        let path = file("missing", "");
        std::fs::remove_file(&path).unwrap();
        edit_config(
            &path,
            &[
                Edit { table: &["notify"], key: "request", value: Some(Setting::Bool(true)) },
                Edit { table: &["notify"], key: "job_done", value: Some(Setting::Bool(false)) },
            ],
        )
        .unwrap();
        // `MuConfig` skips [notify] (the loader fills it), so read the table itself.
        let table: toml::Table = toml::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let notify: crate::config::MuNotify = table["notify"].clone().try_into().unwrap();
        assert!(notify.request && !notify.job_done && notify.turn_end);
        done(&path);
    }

    #[test]
    fn a_value_on_the_way_refuses_the_whole_edit() {
        let text = "theme = 3\n";
        let path = file("refuse", text);
        let err = edit_config(
            &path,
            &[
                Edit { table: &["status"], key: "wrap", value: Some(Setting::Bool(true)) },
                Edit { table: &["theme"], key: "source", value: Some(Setting::Str("white")) },
            ],
        )
        .unwrap_err();
        assert!(err.contains("[theme] is not a table"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        done(&path);
    }
}
