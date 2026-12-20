//! The document behind the editor: text, the file it came from, undo and
//! redo edits that remember their cursors, and whether it differs from what
//! was last saved.

use std::path::{Path, PathBuf};

use crate::syntax::Language;

const MAX_UNDO: usize = 400;

#[derive(Clone, Debug)]
struct Edit {
    start: usize,
    removed: String,
    inserted: String,
    cursor_before: usize,
    cursor_after: usize,
}

pub struct Document {
    pub text: String,
    pub path: Option<PathBuf>,
    pub language: Language,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// The undo depth matching what is on disk, when the current history
    /// still reaches it.
    saved_depth: Option<usize>,
    /// Bumps on every text change so layout caches can be invalidated.
    pub revision: u64,
}

impl Document {
    pub fn new(path: Option<PathBuf>, text: String, language: Language) -> Self {
        Self {
            text,
            path,
            language,
            undo: Vec::new(),
            redo: Vec::new(),
            saved_depth: Some(0),
            revision: 1,
        }
    }

    pub fn untitled() -> Self {
        Self::new(None, String::new(), Language::PlainText)
    }

    /// Reads a UTF-8 text file, normalising line endings and dropping a BOM.
    pub fn open(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path)
            .map_err(|error| format!("Could not open {}: {error}", path.display()))?;
        let raw = String::from_utf8(bytes)
            .map_err(|_| format!("{} is not UTF-8 text", path.display()))?;
        let raw = raw.strip_prefix('\u{feff}').unwrap_or(&raw);
        let text = if raw.contains('\r') {
            raw.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            raw.to_owned()
        };
        let language = Language::detect_for_file(path, &text);
        Ok(Self::new(Some(path.to_path_buf()), text, language))
    }

    pub fn title(&self) -> String {
        self.path
            .as_ref()
            .and_then(|path| path.file_name())
            .and_then(|name| name.to_str())
            .map(str::to_owned)
            .unwrap_or_else(|| "Untitled".to_owned())
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_depth != Some(self.undo.len())
    }

    /// Replaces `range` with `text`, keeping an undo entry. Returns the new
    /// cursor offset (just after the inserted text), or `None` when the
    /// edit changed nothing.
    pub fn replace(
        &mut self,
        range: std::ops::Range<usize>,
        replacement: &str,
        cursor_before: usize,
        cursor_after: usize,
    ) -> Option<usize> {
        if range.start > range.end || range.end > self.text.len() {
            return None;
        }
        if !self.text.is_char_boundary(range.start) || !self.text.is_char_boundary(range.end) {
            return None;
        }
        if self.text[range.clone()] == *replacement {
            return Some(range.start + replacement.len());
        }
        let removed = self.text[range.clone()].to_owned();
        // Coalesce runs of ordinary typing into one undo step, so Undo
        // takes back a word or a burst rather than one letter at a time.
        let coalesce = removed.is_empty()
            && replacement.chars().count() == 1
            && replacement != "\n"
            && self.redo.is_empty()
            && self.saved_depth != Some(self.undo.len())
            && self.undo.last().is_some_and(|last| {
                last.removed.is_empty()
                    && last.start + last.inserted.len() == range.start
                    && last.cursor_after == cursor_before
                    && last.inserted.chars().count() < 32
                    && !last.inserted.ends_with('\n')
            });
        self.text.replace_range(range.clone(), replacement);
        if coalesce {
            let last = self.undo.last_mut().expect("checked by coalesce");
            last.inserted.push_str(replacement);
            last.cursor_after = cursor_after;
        } else {
            if self
                .saved_depth
                .is_some_and(|depth| depth > self.undo.len())
            {
                self.saved_depth = None;
            }
            self.redo.clear();
            self.undo.push(Edit {
                start: range.start,
                removed,
                inserted: replacement.to_owned(),
                cursor_before,
                cursor_after,
            });
            if self.undo.len() > MAX_UNDO {
                self.undo.remove(0);
                self.saved_depth = match self.saved_depth {
                    Some(0) | None => None,
                    Some(depth) => Some(depth - 1),
                };
            }
        }
        self.revision = self.revision.wrapping_add(1).max(1);
        Some(range.start + replacement.len())
    }

    /// Takes back the last edit, returning where to put the cursor.
    pub fn undo(&mut self) -> Option<usize> {
        let edit = self.undo.pop()?;
        let start = edit.start;
        let end = start + edit.inserted.len();
        self.text.replace_range(start..end, &edit.removed);
        let cursor = edit.cursor_before;
        self.redo.push(edit);
        self.revision = self.revision.wrapping_add(1).max(1);
        Some(cursor)
    }

    /// Repeats an undone edit, returning where to put the cursor.
    pub fn redo(&mut self) -> Option<usize> {
        let edit = self.redo.pop()?;
        let start = edit.start;
        let end = start + edit.removed.len();
        self.text.replace_range(start..end, &edit.inserted);
        let cursor = edit.cursor_after;
        self.undo.push(edit);
        self.revision = self.revision.wrapping_add(1).max(1);
        Some(cursor)
    }

    /// Writes the document to `path` and marks it clean there.
    pub fn save(&mut self, path: &Path) -> Result<(), String> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("Could not make {}: {error}", parent.display()))?;
        }
        std::fs::write(path, self.text.as_bytes())
            .map_err(|error| format!("Could not save {}: {error}", path.display()))?;
        self.path = Some(path.to_path_buf());
        self.language = Language::detect_for_file(path, &self.text);
        self.saved_depth = Some(self.undo.len());
        Ok(())
    }

    /// 1-based line and column for a byte offset.
    pub fn line_col(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.text.len());
        let before = &self.text[..offset];
        let line = before.matches('\n').count() + 1;
        let line_start = before.rfind('\n').map_or(0, |i| i + 1);
        let column = self.text[line_start..offset].chars().count() + 1;
        (line, column)
    }

    pub fn cursor_home(&self, offset: usize) -> usize {
        self.text[..offset.min(self.text.len())]
            .rfind('\n')
            .map_or(0, |i| i + 1)
    }

    pub fn cursor_end(&self, offset: usize) -> usize {
        let offset = offset.min(self.text.len());
        self.text[offset..]
            .find('\n')
            .map_or(self.text.len(), |i| offset + i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typing_coalesces_and_undo_redo_restore_cursors() {
        let mut doc = Document::untitled();
        doc.replace(0..0, "h", 0, 1);
        doc.replace(1..1, "i", 1, 2);
        doc.replace(2..2, "!", 2, 3);
        assert_eq!(doc.text, "hi!");
        assert!(doc.is_dirty());
        assert_eq!(doc.undo(), Some(0));
        assert_eq!(doc.text, "");
        assert!(!doc.is_dirty());
        assert_eq!(doc.redo(), Some(3));
        assert_eq!(doc.text, "hi!");
        assert!(doc.is_dirty());
    }

    #[test]
    fn backspace_and_newline_make_separate_steps() {
        let mut doc = Document::new(None, "ab".into(), Language::PlainText);
        doc.replace(0..0, "x", 0, 1);
        doc.replace(2..3, "", 3, 2);
        assert_eq!(doc.text, "xa");
        assert_eq!(doc.undo(), Some(3));
        assert_eq!(doc.text, "xab");
        assert_eq!(doc.undo(), Some(0));
        assert_eq!(doc.text, "ab");
    }

    #[test]
    fn saved_depth_survives_undo_to_saved() {
        let mut doc = Document::new(None, "one".into(), Language::PlainText);
        doc.replace(3..3, " two", 3, 7);
        assert!(doc.is_dirty());
        doc.save(Path::new("/tmp/denial-editor-test-save.txt"))
            .unwrap();
        assert!(!doc.is_dirty());
        doc.replace(7..7, " three", 7, 13);
        assert!(doc.is_dirty());
        assert_eq!(doc.undo(), Some(7));
        assert!(!doc.is_dirty());
        let _ = std::fs::remove_file("/tmp/denial-editor-test-save.txt");
    }

    #[test]
    fn new_edit_after_undo_is_dirty_even_at_saved_depth() {
        let mut doc = Document::new(None, "a".into(), Language::PlainText);
        doc.replace(1..1, "b", 1, 2);
        doc.save(Path::new("/tmp/denial-editor-test-save2.txt"))
            .unwrap();
        assert!(!doc.is_dirty());
        doc.replace(2..2, "c", 2, 3);
        assert!(doc.is_dirty());
        assert_eq!(doc.undo(), Some(2));
        assert!(!doc.is_dirty());
        doc.replace(2..2, "d", 2, 3);
        assert!(doc.is_dirty());
        let _ = std::fs::remove_file("/tmp/denial-editor-test-save2.txt");
    }

    #[test]
    fn typing_after_save_starts_a_new_undo_step() {
        let mut doc = Document::new(None, "ab".into(), Language::PlainText);
        doc.replace(0..0, "x", 0, 1);
        doc.replace(1..1, "y", 1, 2);
        doc.save(Path::new("/tmp/denial-editor-test-save3.txt"))
            .unwrap();
        assert!(!doc.is_dirty());
        doc.replace(2..2, "z", 2, 3);
        assert!(doc.is_dirty());
        assert_eq!(doc.undo(), Some(2));
        assert_eq!(doc.text, "xyab");
        assert!(!doc.is_dirty());
        let _ = std::fs::remove_file("/tmp/denial-editor-test-save3.txt");
    }

    #[test]
    fn positions_and_line_ends() {
        let doc = Document::new(None, "first\nsecond\n".into(), Language::PlainText);
        assert_eq!(doc.line_col(0), (1, 1));
        assert_eq!(doc.line_col(6), (2, 1));
        assert_eq!(doc.line_col(9), (2, 4));
        assert_eq!(doc.cursor_home(9), 6);
        assert_eq!(doc.cursor_end(7), 12);
    }
}
