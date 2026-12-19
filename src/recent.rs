use crate::settings::{data_dir, read_doc, write_doc};
use std::{
    io,
    path::{Path, PathBuf},
};
use toml_edit::{Array, DocumentMut, value};

pub const DEFAULT_LIMIT: i32 = 50;
pub const MAX_LIMIT: i32 = 500;

pub struct Recent {
    file: PathBuf,
    paths: Vec<PathBuf>,
}

impl Recent {
    pub fn load() -> io::Result<Self> {
        Self::load_from(data_dir()?.join("recent.toml"))
    }

    fn load_from(file: PathBuf) -> io::Result<Self> {
        let doc = read_doc(&file)?;
        let mut paths = Vec::new();
        if let Some(item) = doc.get("paths") {
            let list = item
                .as_array()
                .ok_or_else(|| io::Error::other("Invalid recent paths"))?;
            for entry in list {
                if paths.len() == MAX_LIMIT as usize {
                    break;
                }
                let Some(text) = entry.as_str().filter(|value| !value.is_empty()) else {
                    continue;
                };
                let path = Path::new(text);
                let path = if path.is_absolute() {
                    path.to_owned()
                } else {
                    Self::base(&file).join(path)
                };
                if !paths.contains(&path) {
                    paths.push(path);
                }
            }
        }
        Ok(Self { file, paths })
    }

    fn base(file: &Path) -> &Path {
        // History lives under data/ next to the executable.
        file.parent()
            .and_then(Path::parent)
            .unwrap_or_else(|| Path::new("."))
    }

    pub fn paths(&self) -> &[PathBuf] {
        &self.paths
    }

    pub fn remember(&mut self, path: &Path, limit: usize) -> io::Result<()> {
        let path = std::path::absolute(path)?;
        if self.paths.first() == Some(&path) {
            return self.truncate(limit);
        }
        let mut next = self.paths.clone();
        next.retain(|entry| *entry != path);
        next.insert(0, path);
        next.truncate(limit);
        self.replace(next)
    }

    pub fn truncate(&mut self, limit: usize) -> io::Result<()> {
        if self.paths.len() > limit {
            self.replace(self.paths[..limit].to_vec())?;
        }
        Ok(())
    }

    pub fn remove(&mut self, index: usize) -> io::Result<()> {
        let mut next = self.paths.clone();
        if index >= next.len() {
            return Ok(());
        }
        next.remove(index);
        self.replace(next)
    }

    pub fn clear(&mut self) -> io::Result<()> {
        if self.paths.is_empty() {
            return Ok(());
        }
        self.replace(Vec::new())
    }

    fn replace(&mut self, next: Vec<PathBuf>) -> io::Result<()> {
        let base = Self::base(&self.file);
        let mut list = Array::new();
        for path in &next {
            let path = path.strip_prefix(base).unwrap_or(path);
            if let Some(text) = path.to_str() {
                list.push(text);
            }
        }
        let mut doc = DocumentMut::new();
        doc["paths"] = value(list);
        write_doc(&self.file, &doc)?;
        self.paths = next;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_bounded_unique_and_portable_without_probing_files() {
        let base = std::env::temp_dir().join(format!("rpp-recent-{}", std::process::id()));
        let file = base.join("data/recent.toml");
        let mut history = Recent::load_from(file.clone()).unwrap();
        for i in 0..52 {
            history
                .remember(
                    &base.join(format!("music/曲{i}.mp3")),
                    DEFAULT_LIMIT as usize,
                )
                .unwrap();
        }
        assert_eq!(history.paths().len(), DEFAULT_LIMIT as usize);
        history.remember(&base.join("music/曲35.mp3"), 100).unwrap();
        history.remember(&base.join("music/曲52.mp3"), 100).unwrap();
        assert_eq!(history.paths().len(), 51);
        history.remember(&base.join("music/曲35.mp3"), 100).unwrap();
        let mut loaded = Recent::load_from(file.clone()).unwrap();
        assert_eq!(history.paths(), loaded.paths());
        assert!(loaded.paths()[0].ends_with("music/曲35.mp3"));
        assert!(
            !std::fs::read_to_string(&file)
                .unwrap()
                .contains(&base.to_string_lossy().replace('\\', "\\\\"))
        );
        loaded.truncate(2).unwrap();
        assert_eq!(Recent::load_from(file.clone()).unwrap().paths().len(), 2);
        loaded.remove(0).unwrap();
        assert!(Recent::load_from(file.clone()).unwrap().paths()[0].ends_with("music/曲52.mp3"));
        loaded.clear().unwrap();
        assert!(Recent::load_from(file).unwrap().paths().is_empty());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn invalid_entries_in_recent_list_are_skipped() {
        let base = std::env::temp_dir().join(format!("rpp-recent-skip-{}", std::process::id()));
        let file = base.join("data/recent.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let content = "paths = [\"\", 123, \"music/a.mp3\", true, \"music/b.flac\"]\n";
        std::fs::write(&file, content).unwrap();
        let loaded = Recent::load_from(file).unwrap();
        assert_eq!(loaded.paths().len(), 2);
        assert!(loaded.paths()[0].ends_with("music/a.mp3"));
        assert!(loaded.paths()[1].ends_with("music/b.flac"));
        let _ = std::fs::remove_dir_all(base);
    }
}
