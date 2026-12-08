//! The words being written: a cursor, a selection, and undo. Every position is a byte
//! offset between two graphemes, so an emoji or an accented letter is never split.

use std::ops::{Deref, Range};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};
use unicode_width::UnicodeWidthStr;

const MOST_UNDO: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Left,
    Right,
    WordLeft,
    WordRight,
    /// The ends of a line as it is shown at this width.
    LineStart(usize),
    LineEnd(usize),
    Up(usize),
    Down(usize),
    Start,
    End,
}

/// Changes of one kind in a row are undone together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Run {
    #[default]
    Over,
    Typing,
    Erasing,
}

#[derive(Clone, Debug, Default)]
pub struct Editor {
    text: String,
    at: usize,
    /// The other end of the selection.
    mark: Option<usize>,
    /// The column that up and down aim for.
    goal: Option<usize>,
    undo: Vec<(String, usize)>,
    redo: Vec<(String, usize)>,
    run: Run,
}

impl Deref for Editor {
    type Target = str;

    fn deref(&self) -> &str {
        &self.text
    }
}

impl PartialEq<&str> for Editor {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl From<String> for Editor {
    fn from(text: String) -> Self {
        Self { at: text.len(), text, ..Self::default() }
    }
}

impl From<Editor> for String {
    fn from(editor: Editor) -> Self {
        editor.text
    }
}

impl Editor {
    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn at(&self) -> usize {
        self.at
    }

    pub fn selection(&self) -> Option<Range<usize>> {
        self.mark.filter(|mark| *mark != self.at).map(|mark| mark.min(self.at)..mark.max(self.at))
    }

    pub fn selected(&self) -> Option<&str> {
        self.selection().map(|range| &self.text[range])
    }

    /// Puts text in place of the selection, or at the cursor.
    pub fn insert(&mut self, text: &str) {
        self.replace(text, Run::Over);
    }

    /// One typed letter. A word is undone at once.
    pub fn type_in(&mut self, text: &str) {
        let run = if text.trim().is_empty() { Run::Over } else { Run::Typing };
        self.replace(text, run);
    }

    fn replace(&mut self, text: &str, run: Run) {
        let range = self.selection().unwrap_or(self.at..self.at);
        if !text.is_empty() || !range.is_empty() {
            self.change(range, text, run);
        }
    }

    /// Deletes the selection, or from the cursor to where `step` would go.
    pub fn erase(&mut self, step: Step) {
        let (range, run) = match self.selection() {
            Some(range) => (range, Run::Over),
            None => {
                let to = match step {
                    // The cursor stops before the last letter of a wrapped line. Deleting does not.
                    Step::LineEnd(width) => {
                        let rows = rows(&self.text, width);
                        rows[row_of(&rows, self.at)].end
                    }
                    _ => self.target(step),
                };
                (to.min(self.at)..to.max(self.at), Run::Erasing)
            }
        };
        if !range.is_empty() {
            self.change(range, "", run);
        }
    }

    fn change(&mut self, range: Range<usize>, text: &str, run: Run) {
        if run == Run::Over || run != self.run || self.selection().is_some() {
            self.undo.push((self.text.clone(), self.at));
            if self.undo.len() > MOST_UNDO {
                self.undo.remove(0);
            }
        }
        self.redo.clear();
        self.at = range.start + text.len();
        self.text.replace_range(range, text);
        // What is now side by side can be one letter, such as an e and its accent.
        self.at = self.snap(self.at);
        (self.mark, self.goal, self.run) = (None, None, run);
    }

    pub fn undo(&mut self) {
        if let Some((text, at)) = self.undo.pop() {
            self.redo.push((std::mem::replace(&mut self.text, text), self.at));
            self.settle(at);
        }
    }

    pub fn redo(&mut self) {
        if let Some((text, at)) = self.redo.pop() {
            self.undo.push((std::mem::replace(&mut self.text, text), self.at));
            self.settle(at);
        }
    }

    fn settle(&mut self, at: usize) {
        (self.at, self.mark, self.goal, self.run) = (at, None, None, Run::Over);
    }

    /// Moves the cursor. `select` keeps the other end of the selection where it is.
    pub fn go(&mut self, step: Step, select: bool) {
        // An arrow without shift leaves a selection at its near end.
        if let (false, Some(range), Step::Left | Step::Right) = (select, self.selection(), step) {
            return self.settle(if step == Step::Left { range.start } else { range.end });
        }
        let goal = match step {
            Step::Up(width) | Step::Down(width) => Some(self.goal.unwrap_or_else(|| self.column(width))),
            _ => None,
        };
        self.goal = goal;
        let to = self.target(step);
        self.put(to, select);
        self.goal = goal;
    }

    /// Puts the cursor at `at`, or at the next place it can be.
    pub fn put(&mut self, at: usize, select: bool) {
        let mark = if select { Some(self.mark.unwrap_or(self.at)) } else { None };
        self.settle(self.snap(at));
        self.mark = mark;
    }

    pub fn select(&mut self, range: Range<usize>) {
        self.put(range.start, false);
        self.put(range.end, true);
    }

    pub fn select_all(&mut self) {
        self.select(0..self.text.len());
    }

    /// The word, space, or sign that `at` is in.
    pub fn word(&self, at: usize) -> Range<usize> {
        let mut words = self.text.split_word_bound_indices().map(|(from, word)| from..from + word.len());
        words.find(|word| word.contains(&at)).or_else(|| self.text.split_word_bound_indices().next_back().map(|(from, word)| from..from + word.len())).unwrap_or(0..0)
    }

    /// The text between two line breaks.
    pub fn paragraph(&self, at: usize) -> Range<usize> {
        let from = self.text[..at].rfind('\n').map_or(0, |before| before + 1);
        from..self.text[at..].find('\n').map_or(self.text.len(), |after| at + after)
    }

    fn snap(&self, at: usize) -> usize {
        let at = (at.min(self.text.len())..=self.text.len()).find(|at| self.text.is_char_boundary(*at)).unwrap_or(0);
        let mut cursor = GraphemeCursor::new(at, self.text.len(), true);
        if cursor.is_boundary(&self.text, 0).unwrap_or(true) { at } else { self.after(at) }
    }

    fn before(&self, at: usize) -> usize {
        GraphemeCursor::new(at, self.text.len(), true).prev_boundary(&self.text, 0).ok().flatten().unwrap_or(0)
    }

    fn after(&self, at: usize) -> usize {
        GraphemeCursor::new(at, self.text.len(), true).next_boundary(&self.text, 0).ok().flatten().unwrap_or(self.text.len())
    }

    fn column(&self, width: usize) -> usize {
        let rows = rows(&self.text, width);
        self.text[rows[row_of(&rows, self.at)].start..self.at].width()
    }

    fn target(&self, step: Step) -> usize {
        match step {
            Step::Left => self.before(self.at),
            Step::Right => self.after(self.at),
            Step::WordLeft => self.text[..self.at].unicode_word_indices().next_back().map_or(0, |(at, _)| at),
            Step::WordRight => self.text[self.at..].unicode_word_indices().next().map_or(self.text.len(), |(at, word)| self.at + at + word.len()),
            Step::Start => 0,
            Step::End => self.text.len(),
            Step::LineStart(width) => {
                let rows = rows(&self.text, width);
                rows[row_of(&rows, self.at)].start
            }
            Step::LineEnd(width) => {
                let rows = rows(&self.text, width);
                self.row_end(&rows, row_of(&rows, self.at))
            }
            Step::Up(width) | Step::Down(width) => {
                let rows = rows(&self.text, width);
                let now = row_of(&rows, self.at);
                let goal = self.goal.unwrap_or_else(|| self.column(width));
                match step {
                    Step::Up(_) if now == 0 => 0,
                    Step::Up(_) => self.in_row(&rows, now - 1, goal),
                    _ if now + 1 == rows.len() => self.text.len(),
                    _ => self.in_row(&rows, now + 1, goal),
                }
            }
        }
    }

    /// The last place in a row. The end of a wrapped row is already the start of the next one.
    fn row_end(&self, rows: &[Range<usize>], row: usize) -> usize {
        let end = rows[row].end;
        if rows.get(row + 1).is_some_and(|next| next.start == end) { self.before(end) } else { end }
    }

    fn in_row(&self, rows: &[Range<usize>], row: usize, column: usize) -> usize {
        let mut used = 0;
        for (at, piece) in self.text[rows[row].clone()].grapheme_indices(true) {
            used += piece.width();
            if used > column {
                return rows[row].start + at;
            }
        }
        self.row_end(rows, row)
    }
}

/// Where the text breaks into lines of at most `width` cells. Together they hold everything
/// but the line breaks. Spaces at the end of a line may hang over.
pub fn rows(text: &str, width: usize) -> Vec<Range<usize>> {
    let width = width.max(1);
    let mut rows = Vec::new();
    let mut at = 0;
    for line in text.split('\n') {
        let (mut start, mut used) = (at, 0);
        for word in line.split_inclusive(' ') {
            if used > 0 && used + word.trim_end().width() > width {
                rows.push(start..at);
                (start, used) = (at, 0);
            }
            for piece in word.graphemes(true) {
                let wide = piece.width();
                if used > 0 && used + wide > width && piece != " " {
                    rows.push(start..at);
                    (start, used) = (at, 0);
                }
                at += piece.len();
                used += wide;
            }
        }
        rows.push(start..at);
        // The line break.
        at += 1;
    }
    rows
}

pub fn row_of(rows: &[Range<usize>], at: usize) -> usize {
    rows.iter().rposition(|row| row.start <= at).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAMILY: &str = "👨‍👩‍👧";

    fn editor(text: &str) -> Editor {
        text.to_string().into()
    }

    #[test]
    fn typing_replaces_the_selection_and_undo_brings_it_back() {
        let mut words = editor("see you on friday");
        words.select_all();
        assert_eq!(words.selected(), Some("see you on friday"));
        for letter in ["n", "o"] {
            words.type_in(letter);
        }
        assert_eq!((words.as_str(), words.at()), ("no", 2));
        words.undo();
        assert_eq!(words.as_str(), "see you on friday", "one step");
        words.redo();
        assert_eq!(words.as_str(), "no");
        words.erase(Step::Start);
        assert!(words.is_empty());
        words.undo();
        words.insert("pe");
        words.redo();
        assert_eq!(words.as_str(), "nope", "a change ends redo");
        for _ in 0..500 {
            words.insert("x");
        }
        assert_eq!(words.undo.len(), MOST_UNDO);
    }

    #[test]
    fn the_cursor_moves_by_letter_word_and_end() {
        let mut words = editor("one, two three");
        words.go(Step::WordLeft, false);
        assert_eq!(words.at(), 9);
        words.go(Step::WordLeft, true);
        assert_eq!(words.selected(), Some("two "));
        words.go(Step::Right, false);
        assert_eq!((words.at(), words.selection()), (9, None), "an arrow leaves at the near end");
        words.erase(Step::WordLeft);
        assert_eq!(words.as_str(), "one, three");
        words.go(Step::Start, false);
        words.go(Step::WordRight, false);
        assert_eq!(words.at(), 3);
        words.erase(Step::Right);
        assert_eq!(words.as_str(), "one three");
        assert_eq!((words.word(5), words.word(99)), (4..9, 4..9));
        assert_eq!(editor("a\nbc\nd").paragraph(3), 2..4);
    }

    #[test]
    fn a_letter_is_never_split() {
        let text = format!("a{FAMILY}e\u{301}🇩🇰明שלום\n\n");
        let mut words = editor(&text);
        let mut stops = vec![words.at()];
        while words.at() > 0 {
            words.go(Step::Left, true);
            stops.push(words.at());
        }
        assert_eq!(stops.len(), 1 + text.graphemes(true).count());
        for at in 0..text.len() + 3 {
            words.put(at, false);
            assert!(stops.contains(&words.at()));
            for step in [Step::Up(3), Step::Down(3), Step::LineStart(3), Step::LineEnd(3), Step::WordLeft, Step::WordRight, Step::Right] {
                let mut moved = words.clone();
                moved.go(step, true);
                assert!(stops.contains(&moved.at()), "{step:?} from {at}");
                moved.erase(Step::Left);
                moved.undo();
                assert_eq!(moved.as_str(), text);
            }
        }
        let mut joined = editor("\u{301}x");
        joined.put(0, false);
        joined.type_in("e");
        assert_eq!(joined.at(), 3, "after the accent");
    }

    #[test]
    fn lines_wrap_and_up_and_down_keep_the_column() {
        let text = "alpha beta\nabcdefghij\n";
        let lines: Vec<&str> = rows(text, 6).into_iter().map(|row| &text[row]).collect();
        assert_eq!(lines, ["alpha ", "beta", "abcdef", "ghij", ""]);
        assert_eq!(rows("", 6), vec![0..0]);
        for width in 0..9 {
            assert!(!rows("明日 は   x\n\n👍", width).is_empty());
        }
        let mut words = editor("long line\nab\nlong line");
        words.put(7, false);
        words.go(Step::Down(20), false);
        assert_eq!(words.at(), 12);
        words.go(Step::Down(20), false);
        assert_eq!(words.at(), 20, "back at the column it came from");
        words.go(Step::Down(20), false);
        assert_eq!(words.at(), 22);
        let mut wrapped = editor("alpha beta");
        wrapped.put(1, false);
        wrapped.go(Step::LineEnd(6), false);
        assert_eq!(wrapped.at(), 5, "before the space it wrapped at");
        wrapped.go(Step::Down(6), false);
        wrapped.go(Step::LineStart(6), true);
        assert_eq!(wrapped.selected(), Some("beta"));
        let mut long = editor("abcdefghij");
        long.put(0, false);
        long.erase(Step::LineEnd(6));
        assert_eq!(long.as_str(), "ghij", "all of the line goes");
    }
}
