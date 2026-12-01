//! What the viewer remembers between launches: recently opened files, and
//! the page each comic was left on.

use std::path::{Path, PathBuf};

const MAX_RECENTS: usize = 10;
const MAX_BOOKMARKS: usize = 200;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct History {
    /// Most recent first.
    pub recents: Vec<PathBuf>,
    /// Comic and the index of the page it was left on, most recent first.
    bookmarks: Vec<(PathBuf, usize)>,
}

impl History {
    pub fn load() -> Self {
        path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Errors are ignored: losing history is not worth interrupting anyone for.
    pub fn save(&self) {
        let Some(path) = path() else {
            return;
        };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, self.serialize());
    }

    /// Record that `path` was just opened.
    pub fn touch(&mut self, path: &Path) {
        self.recents.retain(|p| p != path);
        self.recents.insert(0, path.to_path_buf());
        self.recents.truncate(MAX_RECENTS);
    }

    pub fn forget(&mut self, path: &Path) {
        self.recents.retain(|p| p != path);
        self.bookmarks.retain(|(p, _)| p != path);
    }

    /// Remember the page a comic is on. Returns whether anything changed.
    pub fn set_page(&mut self, comic: &Path, page: usize) -> bool {
        if self
            .bookmarks
            .first()
            .is_some_and(|(p, n)| p == comic && *n == page)
        {
            return false;
        }
        self.bookmarks.retain(|(p, _)| p != comic);
        self.bookmarks.insert(0, (comic.to_path_buf(), page));
        self.bookmarks.truncate(MAX_BOOKMARKS);
        true
    }

    /// The page a comic was left on (the cover if it has not been read).
    pub fn page(&self, comic: &Path) -> usize {
        self.bookmarks
            .iter()
            .find(|(p, _)| p == comic)
            .map_or(0, |(_, page)| *page)
    }

    fn parse(text: &str) -> Self {
        let mut history = Self::default();
        for line in text.lines() {
            if let Some(path) = line.strip_prefix("recent\t") {
                history.recents.push(PathBuf::from(path));
            } else if let Some(rest) = line.strip_prefix("page\t")
                && let Some((page, path)) = rest.split_once('\t')
                && let Ok(page) = page.parse()
            {
                history.bookmarks.push((PathBuf::from(path), page));
            }
        }
        history.recents.truncate(MAX_RECENTS);
        history.bookmarks.truncate(MAX_BOOKMARKS);
        history
    }

    fn serialize(&self) -> String {
        let mut out = String::new();
        // Paths containing a newline can't be stored in this format; skip them.
        let storable = |p: &Path| p.to_str().filter(|s| !s.contains('\n')).map(str::to_owned);
        for path in self.recents.iter().filter_map(|p| storable(p)) {
            out.push_str(&format!("recent\t{path}\n"));
        }
        for (path, page) in &self.bookmarks {
            if let Some(path) = storable(path) {
                out.push_str(&format!("page\t{page}\t{path}\n"));
            }
        }
        out
    }
}

fn path() -> Option<PathBuf> {
    Some(crate::settings::dir()?.join("history.conf"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recents_are_ordered_unique_and_capped() {
        let mut history = History::default();
        for i in 0..15 {
            history.touch(Path::new(&format!("/pics/{i}.png")));
        }
        history.touch(Path::new("/pics/9.png"));
        assert_eq!(history.recents.len(), MAX_RECENTS);
        assert_eq!(history.recents[0], Path::new("/pics/9.png"));
        assert_eq!(history.recents[1], Path::new("/pics/14.png"));
        assert_eq!(
            history
                .recents
                .iter()
                .filter(|p| p.ends_with("9.png"))
                .count(),
            1
        );
    }

    #[test]
    fn bookmarks_round_trip() {
        let mut history = History::default();
        history.touch(Path::new("/comics/a b.cbz"));
        assert!(history.set_page(Path::new("/comics/a b.cbz"), 12));
        assert!(!history.set_page(Path::new("/comics/a b.cbz"), 12));
        history.set_page(Path::new("/comics/other.cbr"), 3);

        let restored = History::parse(&history.serialize());
        assert_eq!(restored, history);
        assert_eq!(restored.page(Path::new("/comics/a b.cbz")), 12);
        assert_eq!(restored.page(Path::new("/comics/unread.cbz")), 0);
    }
}
