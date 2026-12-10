//! A one-line text field's contents and cursor, shared by every dialog field,
//! filter and query in both frontends.
//!
//! `TextInput` derefs to `str`, so code that only reads a field keeps reading
//! it like the `String` it used to be. Editing goes through `handle_key`
//! (the line-editing keys every field takes) or the insert/move methods, and
//! a click goes through `click`, which maps a cell column to a cursor using
//! where the TUI last drew the field (`render`) — the GUI measures its own
//! text and calls `set_cursor` with a byte offset instead.

use std::cell::Cell;
use std::ops::Deref;

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;
use ratatui::widgets::{Paragraph, Widget};

use super::cell_width;

fn char_width(c: char) -> usize {
    let mut buf = [0; 4];
    cell_width(c.encode_utf8(&mut buf))
}

#[derive(Debug, Clone, Default)]
pub struct TextInput {
    text: String,
    /// Byte offset of the cursor, always on a char boundary.
    cursor: usize,
    /// The whole text is selected (Ctrl/Cmd+A): the next character or paste
    /// replaces it, and Backspace/Delete clear it.
    pub all_selected: bool,
    /// Where the TUI last drew it: the row, and the char index of its first
    /// visible character. Read by `click`.
    drawn: Cell<Option<(Rect, usize)>>,
}

/// What a key did to a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// Not a line-editing key: the caller handles it.
    Ignored,
    /// Only the cursor (or the selection) moved.
    Moved,
    /// The text changed.
    Changed,
}

impl Edit {
    pub fn handled(self) -> bool {
        self != Edit::Ignored
    }
}

impl PartialEq for TextInput {
    fn eq(&self, other: &Self) -> bool {
        self.text == other.text && self.cursor == other.cursor
    }
}

impl Eq for TextInput {}

impl Deref for TextInput {
    type Target = str;
    fn deref(&self) -> &str {
        &self.text
    }
}

impl From<&str> for TextInput {
    fn from(s: &str) -> Self {
        Self::new(s.to_string())
    }
}

impl From<String> for TextInput {
    fn from(s: String) -> Self {
        Self::new(s)
    }
}

impl PartialEq<str> for TextInput {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

impl PartialEq<&str> for TextInput {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl std::fmt::Display for TextInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl TextInput {
    /// A field holding `text`, with the cursor at its end.
    pub fn new(text: String) -> Self {
        let cursor = text.len();
        Self {
            text,
            cursor,
            ..Self::default()
        }
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The cursor's byte offset into the text.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// The text before and after the cursor.
    pub fn split(&self) -> (&str, &str) {
        self.text.split_at(self.cursor)
    }

    /// Replace the whole text; the cursor goes to its end.
    pub fn set(&mut self, text: impl Into<String>) {
        self.text = text.into();
        self.cursor = self.text.len();
        self.all_selected = false;
    }

    pub fn clear(&mut self) {
        self.set(String::new());
    }

    /// Put the cursor at byte offset `at` (clamped, and moved back onto a
    /// char boundary).
    pub fn set_cursor(&mut self, at: usize) {
        let mut at = at.min(self.text.len());
        while !self.text.is_char_boundary(at) {
            at -= 1;
        }
        self.cursor = at;
        self.all_selected = false;
    }

    /// Put the cursor before the `n`th char (the end past the last).
    pub fn set_cursor_chars(&mut self, n: usize) {
        let at = self
            .text
            .char_indices()
            .nth(n)
            .map_or(self.text.len(), |(i, _)| i);
        self.set_cursor(at);
    }

    /// The cursor as a count of chars before it.
    pub fn cursor_chars(&self) -> usize {
        self.text[..self.cursor].chars().count()
    }

    /// Take the selection: a selected text goes before anything is typed.
    fn replace_selection(&mut self) {
        if self.all_selected {
            self.clear();
        }
    }

    pub fn insert(&mut self, c: char) {
        self.replace_selection();
        self.text.insert(self.cursor, c);
        self.cursor += c.len_utf8();
    }

    pub fn insert_str(&mut self, s: &str) {
        self.replace_selection();
        self.text.insert_str(self.cursor, s);
        self.cursor += s.len();
    }

    /// Backspace: the char before the cursor (or the selection).
    pub fn backspace(&mut self) -> bool {
        if self.all_selected {
            let had = !self.text.is_empty();
            self.clear();
            return had;
        }
        match self.text[..self.cursor].chars().next_back() {
            Some(c) => {
                self.cursor -= c.len_utf8();
                self.text.remove(self.cursor);
                true
            }
            None => false,
        }
    }

    /// Delete: the char after the cursor (or the selection).
    pub fn delete(&mut self) -> bool {
        if self.all_selected {
            let had = !self.text.is_empty();
            self.clear();
            return had;
        }
        if self.cursor < self.text.len() {
            self.text.remove(self.cursor);
            true
        } else {
            false
        }
    }

    /// Where the word before the cursor starts: skip whitespace, then the
    /// word (runs of non-whitespace, as shells do for Ctrl+W).
    fn word_start(&self) -> usize {
        let before = &self.text[..self.cursor];
        let trimmed = before.trim_end().len();
        before[..trimmed].rfind(char::is_whitespace).map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        })
    }

    /// Where the word after the cursor ends.
    fn word_end(&self) -> usize {
        let after = &self.text[self.cursor..];
        let lead = after.len() - after.trim_start().len();
        let rest = &after[lead..];
        let word = rest.find(char::is_whitespace).unwrap_or(rest.len());
        self.cursor + lead + word
    }

    /// Ctrl+W: delete back to the start of the word.
    pub fn delete_word(&mut self) -> bool {
        if self.all_selected {
            return self.backspace();
        }
        let start = self.word_start();
        let changed = start < self.cursor;
        self.text.replace_range(start..self.cursor, "");
        self.cursor = start;
        changed
    }

    /// Ctrl+U: delete everything before the cursor.
    pub fn delete_to_start(&mut self) -> bool {
        if self.all_selected {
            return self.backspace();
        }
        let changed = self.cursor > 0;
        self.text.replace_range(..self.cursor, "");
        self.cursor = 0;
        changed
    }

    /// Ctrl+K: delete everything after the cursor.
    pub fn delete_to_end(&mut self) -> bool {
        if self.all_selected {
            return self.backspace();
        }
        let changed = self.cursor < self.text.len();
        self.text.truncate(self.cursor);
        changed
    }

    pub fn left(&mut self) {
        if std::mem::take(&mut self.all_selected) {
            self.cursor = 0;
        } else if let Some(c) = self.text[..self.cursor].chars().next_back() {
            self.cursor -= c.len_utf8();
        }
    }

    pub fn right(&mut self) {
        if std::mem::take(&mut self.all_selected) {
            self.cursor = self.text.len();
        } else if let Some(c) = self.text[self.cursor..].chars().next() {
            self.cursor += c.len_utf8();
        }
    }

    pub fn word_left(&mut self) {
        self.all_selected = false;
        self.cursor = self.word_start();
    }

    pub fn word_right(&mut self) {
        self.all_selected = false;
        self.cursor = self.word_end();
    }

    pub fn home(&mut self) {
        self.all_selected = false;
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.all_selected = false;
        self.cursor = self.text.len();
    }

    pub fn select_all(&mut self) {
        self.all_selected = !self.text.is_empty();
    }

    /// The line-editing keys every field takes:
    ///
    /// - ←/→ a char; Ctrl/Alt+←/→ (and Alt+B/F) a word; Home/End, Ctrl+E,
    ///   Cmd+←/→ the ends
    /// - Backspace/Delete a char; Ctrl/Alt+Backspace, Ctrl+W, Alt+D a word;
    ///   Ctrl+U / Cmd+Backspace to the start; Ctrl+K to the end
    /// - Ctrl/Cmd+A selects the whole text
    /// - a character without Ctrl/Alt/Cmd types itself
    ///
    /// Anything else (Enter, Esc, Tab, ↑/↓, other shortcuts) is `Ignored`, for
    /// the caller to handle.
    pub fn handle_key(&mut self, key: KeyEvent) -> Edit {
        let mods = key.modifiers;
        let ctrl = mods.contains(KeyModifiers::CONTROL);
        let alt = mods.contains(KeyModifiers::ALT);
        let cmd = mods.contains(KeyModifiers::SUPER);
        let changed = match key.code {
            KeyCode::Left if cmd => {
                self.home();
                false
            }
            KeyCode::Right if cmd => {
                self.end();
                false
            }
            KeyCode::Left if ctrl || alt => {
                self.word_left();
                false
            }
            KeyCode::Right if ctrl || alt => {
                self.word_right();
                false
            }
            KeyCode::Left => {
                self.left();
                false
            }
            KeyCode::Right => {
                self.right();
                false
            }
            KeyCode::Home => {
                self.home();
                false
            }
            KeyCode::End => {
                self.end();
                false
            }
            KeyCode::Char('b') if alt => {
                self.word_left();
                false
            }
            KeyCode::Char('f') if alt => {
                self.word_right();
                false
            }
            KeyCode::Char('e') if ctrl => {
                self.end();
                false
            }
            KeyCode::Char('a') if ctrl || cmd => {
                self.select_all();
                false
            }
            KeyCode::Backspace if cmd => self.delete_to_start(),
            KeyCode::Backspace if ctrl || alt => self.delete_word(),
            KeyCode::Backspace => self.backspace(),
            KeyCode::Delete => self.delete(),
            KeyCode::Char('w') if ctrl => self.delete_word(),
            KeyCode::Char('d') if alt => {
                if self.all_selected {
                    self.backspace()
                } else {
                    let end = self.word_end();
                    let changed = end > self.cursor;
                    self.text.replace_range(self.cursor..end, "");
                    changed
                }
            }
            KeyCode::Char('u') if ctrl => self.delete_to_start(),
            KeyCode::Char('k') if ctrl => self.delete_to_end(),
            KeyCode::Char(c) if !(ctrl || alt || cmd) => {
                self.insert(c);
                true
            }
            _ => return Edit::Ignored,
        };
        // A line-editing key with nothing to do (← at the start) is still
        // the field's: it doesn't fall through to a shortcut.
        if changed { Edit::Changed } else { Edit::Moved }
    }

    /// The first visible char when the field shows `width` cells: the text
    /// scrolls only as far as it must to keep the cursor, plus a cell for it,
    /// in view.
    fn scroll_for(&self, width: usize) -> usize {
        let width = width.max(1);
        let mut over = (cell_width(&self.text[..self.cursor]) + 1).saturating_sub(width);
        let mut skip = 0;
        for c in self.text.chars() {
            if over == 0 {
                break;
            }
            over = over.saturating_sub(char_width(c));
            skip += 1;
        }
        skip
    }

    /// Draw the field's text into the one-row `area`, scrolled to keep the
    /// cursor in view, and return where the cursor goes. Records the spot so
    /// a click (`click`) lands on the char under it.
    pub fn render(&self, area: Rect, buf: &mut Buffer, style: Style) -> Position {
        let area = Rect { height: 1, ..area };
        let skip = self.scroll_for(area.width as usize);
        let start = self
            .text
            .char_indices()
            .nth(skip)
            .map_or(self.text.len(), |(i, _)| i);
        let shown = &self.text[start..];
        Paragraph::new(shown).style(style).render(area, buf);
        if self.all_selected {
            // Only the text, not the rest of the field, shows selected.
            let len = (cell_width(shown) as u16).min(area.width);
            buf.set_style(
                Rect { width: len, ..area },
                style.add_modifier(ratatui::style::Modifier::REVERSED),
            );
        }
        self.drawn.set(Some((area, skip)));
        let x = cell_width(&self.text[start..self.cursor.max(start)]) as u16;
        Position::new(area.x + x.min(area.width.saturating_sub(1)), area.y)
    }

    /// Where the field was last drawn, if anywhere.
    pub fn drawn_area(&self) -> Option<Rect> {
        self.drawn.get().map(|(area, _)| area)
    }

    /// Forget where it was drawn, so a click on whatever is there now isn't
    /// taken for one on this field.
    pub fn forget_drawn(&self) {
        self.drawn.set(None);
    }

    /// A click at (`col`, `row`): if it's on the field as last drawn, move the
    /// cursor to the char under it (the end, past the text) and say so.
    pub fn click(&mut self, col: u16, row: u16) -> bool {
        let Some((area, skip)) = self.drawn.get() else {
            return false;
        };
        if !area.contains(Position::new(col, row)) {
            return false;
        }
        // The char whose cells hold the column; past the text, the end.
        let mut x = area.x as usize;
        let mut at = skip;
        for c in self.text.chars().skip(skip) {
            x += char_width(c);
            if x > col as usize {
                break;
            }
            at += 1;
        }
        self.set_cursor_chars(at);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(code: KeyCode, mods: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, mods)
    }

    fn typed(s: &str) -> TextInput {
        let mut t = TextInput::default();
        for c in s.chars() {
            t.handle_key(key(KeyCode::Char(c), KeyModifiers::NONE));
        }
        t
    }

    #[test]
    fn typing_inserts_at_the_cursor() {
        let mut t = typed("~/prjects");
        for _ in 0..5 {
            t.handle_key(key(KeyCode::Left, KeyModifiers::NONE));
        }
        t.handle_key(key(KeyCode::Char('o'), KeyModifiers::NONE));
        assert_eq!(t, "~/projects");
        assert_eq!(t.cursor_chars(), 5);
        t.handle_key(key(KeyCode::End, KeyModifiers::NONE));
        t.insert_str("/wrk");
        assert_eq!(t, "~/projects/wrk");
    }

    #[test]
    fn backspace_and_delete_work_around_the_cursor() {
        let mut t = typed("abcd");
        t.handle_key(key(KeyCode::Left, KeyModifiers::NONE));
        t.handle_key(key(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(
            t.handle_key(key(KeyCode::Backspace, KeyModifiers::NONE)),
            Edit::Changed
        );
        assert_eq!(t, "acd");
        t.handle_key(key(KeyCode::Delete, KeyModifiers::NONE));
        assert_eq!(t, "ad");
        assert_eq!(t.split(), ("a", "d"));
        t.handle_key(key(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(
            t.handle_key(key(KeyCode::Backspace, KeyModifiers::NONE)),
            Edit::Moved
        );
        assert_eq!(t, "ad");
    }

    #[test]
    fn multibyte_chars_move_and_delete_whole() {
        let mut t = typed("aé✓b");
        t.handle_key(key(KeyCode::Left, KeyModifiers::NONE));
        t.handle_key(key(KeyCode::Backspace, KeyModifiers::NONE));
        assert_eq!(t, "aéb");
        t.handle_key(key(KeyCode::Left, KeyModifiers::NONE));
        assert_eq!(t.split(), ("a", "éb"));
        t.set_cursor(2); // inside 'é': snaps back
        assert_eq!(t.cursor(), 1);
    }

    #[test]
    fn word_keys_move_and_delete_by_word() {
        let mut t = typed("one two  three");
        t.handle_key(key(KeyCode::Left, KeyModifiers::CONTROL));
        assert_eq!(t.split().1, "three");
        t.handle_key(key(KeyCode::Left, KeyModifiers::ALT));
        assert_eq!(t.split().1, "two  three");
        t.handle_key(key(KeyCode::Right, KeyModifiers::CONTROL));
        assert_eq!(t.split().0, "one two");
        t.handle_key(key(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(t, "one   three");
        t.handle_key(key(KeyCode::Char('d'), KeyModifiers::ALT));
        assert_eq!(t, "one ");
        t.handle_key(key(KeyCode::Char('u'), KeyModifiers::CONTROL));
        assert_eq!(t, "");
    }

    #[test]
    fn kill_to_end_keeps_the_start() {
        let mut t = typed("keep drop");
        t.set_cursor(4);
        t.handle_key(key(KeyCode::Char('k'), KeyModifiers::CONTROL));
        assert_eq!(t, "keep");
    }

    #[test]
    fn select_all_is_replaced_by_typing() {
        let mut t = typed("old");
        t.handle_key(key(KeyCode::Char('a'), KeyModifiers::CONTROL));
        assert!(t.all_selected);
        t.handle_key(key(KeyCode::Char('n'), KeyModifiers::NONE));
        assert_eq!(t, "n");
        t.handle_key(key(KeyCode::Char('a'), KeyModifiers::SUPER));
        t.handle_key(key(KeyCode::Left, KeyModifiers::NONE));
        assert!(!t.all_selected);
        assert_eq!(t.cursor(), 0, "← from a selection goes to its start");
    }

    #[test]
    fn other_keys_are_left_to_the_caller() {
        let mut t = typed("x");
        for code in [KeyCode::Enter, KeyCode::Esc, KeyCode::Tab, KeyCode::Up] {
            assert_eq!(t.handle_key(key(code, KeyModifiers::NONE)), Edit::Ignored);
        }
        assert_eq!(
            t.handle_key(key(KeyCode::Char('n'), KeyModifiers::CONTROL)),
            Edit::Ignored
        );
        assert_eq!(t, "x");
    }

    #[test]
    fn render_scrolls_to_the_cursor_and_clicks_land_on_chars() {
        let mut t = TextInput::from("0123456789");
        let area = Rect::new(2, 1, 5, 1);
        let mut buf = Buffer::empty(Rect::new(0, 0, 10, 3));
        // Cursor at the end: the tail shows, with a cell left for the cursor.
        let pos = t.render(area, &mut buf, Style::default());
        assert_eq!(pos, Position::new(6, 1));
        assert_eq!(buf[(2, 1)].symbol(), "6");
        assert!(t.click(3, 1));
        assert_eq!(t.cursor_chars(), 7);
        // Back at the start, the head shows.
        t.home();
        let pos = t.render(area, &mut buf, Style::default());
        assert_eq!(pos, Position::new(2, 1));
        assert_eq!(buf[(2, 1)].symbol(), "0");
        assert!(t.click(4, 1));
        assert_eq!(t.cursor_chars(), 2);
        // Past the text: the end.
        let mut short = TextInput::from("ab");
        short.render(area, &mut buf, Style::default());
        assert!(short.click(6, 1));
        assert_eq!(short.cursor_chars(), 2);
        assert!(!short.click(6, 2), "off the row");
    }

    #[test]
    fn wide_chars_take_two_cells() {
        let mut t = TextInput::from("日本x");
        let area = Rect::new(0, 0, 10, 1);
        let mut buf = Buffer::empty(area);
        assert_eq!(
            t.render(area, &mut buf, Style::default()),
            Position::new(5, 0)
        );
        assert!(t.click(3, 0));
        assert_eq!(t.cursor_chars(), 1, "the second cell of 本 is still 本");
        // Scrolled: three cells hold "本x" plus the cursor, not "日本x".
        let narrow = Rect::new(0, 0, 4, 1);
        t.end();
        assert_eq!(
            t.render(narrow, &mut buf, Style::default()),
            Position::new(3, 0)
        );
    }
}
