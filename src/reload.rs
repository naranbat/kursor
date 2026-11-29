use kursor::config::{self, Config};
use std::{
    fs,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub struct Reload {
    pub path: PathBuf,
    modified: Option<(SystemTime, u64)>,
}

impl Reload {
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            modified: stamp(path),
        }
    }

    pub fn check(&mut self) -> Option<Config> {
        let new = stamp(&self.path);
        if self.modified == new {
            return None;
        }
        self.modified = new;
        Some(config::load(&self.path).unwrap_or_else(|error| {
            crate::report_config_error(&self.path, &error);
            Config::default()
        }))
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}
