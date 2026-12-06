//! Program text: blocks, comments and block numbers.

pub(crate) struct Writer {
    lines: Vec<String>,
    step: Option<u32>,
    next: u32,
    /// Between words: a space, or nothing.
    sep: &'static str,
}

impl Writer {
    /// `step` numbers the blocks from `start` (or from the step itself); `spaces` puts a space
    /// between words.
    pub(crate) fn new(step: Option<u32>, start: Option<u32>, spaces: bool) -> Self {
        let step = step.filter(|s| *s > 0);
        let next = step.map_or(0, |s| start.filter(|n| (1..=99_999).contains(n)).unwrap_or(s));
        Self { lines: Vec::new(), step, next, sep: if spaces { " " } else { "" } }
    }

    /// A line written as is (`%`, the program number line).
    pub(crate) fn raw(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    /// A comment on its own line.
    pub(crate) fn comment(&mut self, text: &str) {
        let t = crate::format::comment_text(text);
        if !t.is_empty() {
            self.lines.push(format!("({t})"));
        }
    }

    /// One block of words; empty words are left out, and an empty block writes nothing.
    pub(crate) fn block<S: AsRef<str>>(&mut self, words: &[S]) {
        let body = words.iter().map(AsRef::as_ref).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(self.sep);
        if body.is_empty() {
            return;
        }
        match self.step {
            Some(step) => {
                let n = self.next;
                // Haas block numbers stop at N99999; start again rather than write a bad word.
                self.next = if n >= 99_999u32.saturating_sub(step) { step } else { n + step };
                self.lines.push(format!("N{n}{}{body}", self.sep));
            }
            None => self.lines.push(body),
        }
    }

    pub(crate) fn finish(self) -> String {
        let mut s = self.lines.join("\n");
        s.push('\n');
        s
    }
}
