//! A line of text that's being typed.

#[derive(Default)]
pub struct Field {
    pub text: String,
    /// In bytes, always between two characters.
    pub caret: usize,
}

const LONGEST: usize = 300;

impl Field {
    pub fn clear(&mut self) {
        self.text.clear();
        self.caret = 0;
    }
    pub fn insert(&mut self, text: &str) {
        self.insert_within(text, LONGEST);
    }
    pub fn insert_within(&mut self, text: &str, longest: usize) {
        // Pasted text can have more lines.
        let text: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
        if self.text.len() + text.len() <= longest {
            self.text.insert_str(self.caret, &text);
            self.caret += text.len();
        }
    }
    fn before(&self) -> usize {
        self.text[..self.caret].char_indices().next_back().map_or(0, |(at, _)| at)
    }
    fn after(&self) -> usize {
        self.text[self.caret..].chars().next().map_or(self.caret, |c| self.caret + c.len_utf8())
    }
    pub fn left(&mut self) {
        self.caret = self.before();
    }
    pub fn right(&mut self) {
        self.caret = self.after();
    }
    pub fn home(&mut self) {
        self.caret = 0;
    }
    pub fn end(&mut self) {
        self.caret = self.text.len();
    }
    pub fn backspace(&mut self) {
        let start = self.before();
        self.text.drain(start..self.caret);
        self.caret = start;
    }
    pub fn delete(&mut self) {
        let end = self.after();
        self.text.drain(self.caret..end);
    }
    pub fn delete_word(&mut self) {
        let kept = self.text[..self.caret].trim_end();
        let start = kept.rfind(' ').map_or(0, |at| at + 1);
        self.text.drain(start..self.caret);
        self.caret = start;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_text() {
        let mut field = Field::default();
        field.insert("naïve café");
        field.backspace();
        field.insert("é\n2");
        assert_eq!(field.text, "naïve café 2");
        field.delete_word();
        assert_eq!(field.text, "naïve café ");
        field.delete_word();
        assert_eq!(field.text, "naïve ");
        field.home();
        field.left();
        field.right();
        field.right();
        field.delete();
        assert_eq!((field.text.as_str(), field.caret), ("nave ", 2));
        field.end();
        field.delete();
        assert_eq!(field.text, "nave ");
    }
}
