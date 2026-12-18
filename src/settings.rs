use std::{fs, io, path::PathBuf};
use toml_edit::{DocumentMut, Item, Table, Value};

pub fn data_dir() -> io::Result<PathBuf> {
    Ok(std::env::current_exe()?.with_file_name("data"))
}

fn load() -> io::Result<DocumentMut> {
    match fs::read_to_string(data_dir()?.join("settings.toml")) {
        Ok(s) => s.parse().map_err(io::Error::other),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(DocumentMut::new()),
        Err(e) => Err(e),
    }
}

pub fn logging() -> io::Result<bool> {
    let doc = load()?;
    Ok(doc
        .get("logging")
        .and_then(|item| item.get("enabled"))
        .and_then(Item::as_bool)
        .unwrap_or(false))
}

fn change_logging(doc: &mut DocumentMut, enabled: bool) -> io::Result<()> {
    let section = doc
        .entry("logging")
        .or_insert(Item::Table(Table::new()))
        .as_table_like_mut()
        .ok_or_else(|| io::Error::other("Invalid logging table"))?;
    let mut value = Value::from(enabled);
    if let Some(old) = section.get_mut("enabled") {
        *value.decor_mut() = old
            .as_value()
            .ok_or_else(|| io::Error::other("Invalid logging value"))?
            .decor()
            .clone();
        *old = Item::Value(value);
    } else {
        section.insert("enabled", Item::Value(value));
    }
    Ok(())
}

pub fn save_logging(enabled: bool) -> io::Result<()> {
    let mut doc = load()?;
    change_logging(&mut doc, enabled)?;
    let dir = data_dir()?;
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("settings.{}.tmp", std::process::id()));
    fs::write(&tmp, doc.to_string())?;
    fs::rename(tmp, dir.join("settings.toml"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn toggle_keeps_comments_and_other_sections() {
        let text =
            "# preferences\n[logging]\n# timings\nenabled = false  # local\n[other]\nvolume = 42\n";
        let mut doc = text.parse().unwrap();
        change_logging(&mut doc, true).unwrap();
        assert_eq!(doc.to_string(), text.replace("false", "true"));
    }
}
