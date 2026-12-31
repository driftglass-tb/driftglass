//! Text that's being typed, with a selection and undo. Places are in bytes, always between
//! two characters.

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Editor {
    pub text: String,
    pub caret: usize,
    /// The other end of the selection.
    pub anchor: usize,
    before: Vec<(String, usize)>,
    after: Vec<(String, usize)>,
    /// Whether the next letter is undone together with the last one.
    is_typing: bool,
}

const MOST_STEPS: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    Left,
    Right,
    WordLeft,
    WordRight,
    Start,
    End,
    LineStart,
    LineEnd,
    /// Where the mouse is, say.
    To(usize),
}

/// Belongs to the character before it.
fn continues(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36F}' | '\u{FE00}'..='\u{FE0F}' | '\u{200D}' | '\u{20E3}' | '\u{1F3FB}'..='\u{1F3FF}')
}

impl Editor {
    pub fn new(text: &str) -> Self {
        Self { text: text.into(), caret: text.len(), anchor: text.len(), ..Self::default() }
    }

    pub fn selection(&self) -> std::ops::Range<usize> {
        self.caret.min(self.anchor)..self.caret.max(self.anchor)
    }

    pub fn selected(&self) -> &str {
        &self.text[self.selection()]
    }

    pub fn select_all(&mut self) {
        (self.anchor, self.caret) = (0, self.text.len());
    }

    /// The end of what looks like one character.
    fn next(&self, from: usize) -> usize {
        let mut end = from;
        let mut is_joined = true;
        for c in self.text[from..].chars() {
            if !is_joined && !continues(c) {
                break;
            }
            is_joined = c == '\u{200D}';
            end += c.len_utf8();
        }
        end
    }

    fn previous(&self, from: usize) -> usize {
        let mut starts = self.text[..from].char_indices().rev().peekable();
        while let Some((at, c)) = starts.next() {
            let is_joined = starts.peek().is_some_and(|(_, before)| *before == '\u{200D}');
            if !continues(c) && !is_joined {
                return at;
            }
        }
        0
    }

    fn word_left(&self, from: usize) -> usize {
        let kept = self.text[..from].trim_end_matches(|c: char| !c.is_alphanumeric());
        let is_inside = |c: char| c.is_alphanumeric();
        kept.char_indices().rev().take_while(|(_, c)| is_inside(*c)).last().map_or(kept.len(), |(at, _)| at)
    }

    fn word_right(&self, from: usize) -> usize {
        let rest = &self.text[from..];
        let word = rest.find(|c: char| !c.is_alphanumeric()).unwrap_or(rest.len());
        let gap = rest[word..].find(char::is_alphanumeric).unwrap_or(rest.len() - word);
        from + word + gap
    }

    pub fn go(&mut self, to: Move, is_selecting: bool) {
        self.is_typing = false;
        let selection = self.selection();
        self.caret = match to {
            // Without Shift, these only end the selection.
            Move::Left if !is_selecting && !selection.is_empty() => selection.start,
            Move::Right if !is_selecting && !selection.is_empty() => selection.end,
            Move::Left => self.previous(self.caret),
            Move::Right => self.next(self.caret),
            Move::WordLeft => self.word_left(self.caret),
            Move::WordRight => self.word_right(self.caret),
            Move::Start => 0,
            Move::End => self.text.len(),
            Move::LineStart => self.text[..self.caret].rfind('\n').map_or(0, |at| at + 1),
            Move::LineEnd => self.text[self.caret..].find('\n').map_or(self.text.len(), |at| self.caret + at),
            Move::To(at) => (0..=at.min(self.text.len())).rev().find(|at| self.text.is_char_boundary(*at)).unwrap_or(0),
        };
        if !is_selecting {
            self.anchor = self.caret;
        }
    }

    pub fn select_word(&mut self) {
        let end = self.text[self.caret..].find(|c: char| !c.is_alphanumeric()).map_or(self.text.len(), |at| self.caret + at);
        let is_inside = self.text[..self.caret].ends_with(char::is_alphanumeric);
        self.anchor = if is_inside { self.word_left(self.caret) } else { self.caret };
        self.caret = end;
    }

    fn remember(&mut self) {
        self.before.push((self.text.clone(), self.caret));
        if self.before.len() > MOST_STEPS {
            self.before.remove(0);
        }
        self.after.clear();
    }

    /// In the place of the selection. Whether that fitted.
    pub fn insert(&mut self, text: &str, longest: usize) -> bool {
        let selection = self.selection();
        let length = self.text.chars().count() - self.text[selection.clone()].chars().count() + text.chars().count();
        if text.is_empty() || length > longest {
            return false;
        }
        let is_letter = text.chars().count() == 1 && !text.contains(char::is_whitespace);
        if !(self.is_typing && is_letter && selection.is_empty()) {
            self.remember();
        }
        self.is_typing = is_letter;
        self.text.replace_range(selection.clone(), text);
        self.caret = selection.start + text.len();
        self.anchor = self.caret;
        true
    }

    /// The selection, or else what's between the caret and there. Whether there was anything.
    pub fn delete(&mut self, to: Move) -> bool {
        if self.selection().is_empty() {
            self.go(to, true);
        }
        let selection = self.selection();
        if selection.is_empty() {
            return false;
        }
        let caret = self.caret;
        self.caret = self.anchor;
        self.remember();
        self.caret = caret;
        self.is_typing = false;
        self.text.replace_range(selection.clone(), "");
        (self.caret, self.anchor) = (selection.start, selection.start);
        true
    }

    pub fn undo(&mut self) -> bool {
        Self::swap(&mut self.before, &mut self.after, &mut self.text, &mut self.caret) && self.settle()
    }

    pub fn redo(&mut self) -> bool {
        Self::swap(&mut self.after, &mut self.before, &mut self.text, &mut self.caret) && self.settle()
    }

    fn swap(from: &mut Vec<(String, usize)>, to: &mut Vec<(String, usize)>, text: &mut String, caret: &mut usize) -> bool {
        let Some((new, at)) = from.pop() else { return false };
        to.push((std::mem::replace(text, new), std::mem::replace(caret, at)));
        true
    }

    fn settle(&mut self) -> bool {
        (self.anchor, self.is_typing) = (self.caret, false);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_by_what_looks_like_a_character() {
        let mut editor = Editor::new("a👨‍👩‍👧é👍🏽");
        for left in ["a👨‍👩‍👧é", "a👨‍👩‍👧", "a", ""] {
            assert!(editor.delete(Move::Left));
            assert_eq!(editor.text, left);
        }
        assert!(!editor.delete(Move::Left));
        let mut editor = Editor::new("👨‍👩‍👧b");
        editor.go(Move::Start, false);
        assert!(editor.delete(Move::Right));
        assert_eq!(editor.text, "b");
    }

    #[test]
    fn selects_and_replaces() {
        let mut editor = Editor::new("one two-three");
        editor.go(Move::WordLeft, true);
        assert_eq!(editor.selected(), "three");
        assert!(editor.insert("4", 100));
        editor.go(Move::WordLeft, false);
        editor.go(Move::WordLeft, false);
        assert_eq!((editor.text.as_str(), editor.caret), ("one two-4", 4));
        editor.go(Move::WordRight, true);
        assert_eq!(editor.selected(), "two-");
        editor.go(Move::Left, false);
        assert_eq!(editor.caret, 4);
        assert!(!editor.insert("too much", 12));
        editor.go(Move::To(1), false);
        editor.select_word();
        assert_eq!(editor.selected(), "one");
    }

    #[test]
    fn undoes_a_word_at_a_time() {
        let mut editor = Editor::default();
        for letter in ["h", "i", " ", "y", "o"] {
            editor.insert(letter, 100);
        }
        editor.delete(Move::Left);
        for before in ["hi yo", "hi ", "hi", ""] {
            assert!(editor.undo());
            assert_eq!(editor.text, before);
        }
        assert!(!editor.undo());
        assert!(editor.redo() && editor.redo());
        assert_eq!(editor.text, "hi ");
        editor.insert("a", 100);
        assert!(!editor.redo());
    }

    #[test]
    fn knows_lines() {
        let mut editor = Editor::new("ab\ncd\nef");
        editor.go(Move::To(4), false);
        editor.go(Move::LineStart, false);
        assert_eq!(editor.caret, 3);
        editor.go(Move::LineEnd, true);
        assert_eq!(editor.selected(), "cd");
    }
}
