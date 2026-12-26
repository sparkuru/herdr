use super::{document::LIMIT, TextEditor};
use regex::RegexBuilder;
use std::ops::Range;

const MATCH_LIMIT: usize = 4096;

#[derive(Default)]
pub(super) struct Find {
    pub query: TextEditor,
    pub replacement: TextEditor,
    pub case: bool,
    pub whole: bool,
    pub regex: bool,
    pub hits: Vec<Range<usize>>,
    pub active: usize,
    pub error: Option<&'static str>,
}

impl Find {
    pub fn scan(&mut self, text: &str, cursor: usize) {
        self.hits.clear();
        self.active = 0;
        self.error = None;
        if self.query.is_empty() {
            return;
        }
        let mut pattern = if self.regex {
            self.query.to_string()
        } else {
            regex::escape(&self.query)
        };
        if self.whole {
            pattern = format!(r"\b(?:{pattern})\b");
        }
        let Ok(re) = RegexBuilder::new(&pattern)
            .case_insensitive(!self.case)
            .multi_line(true)
            .crlf(true)
            .size_limit(1024 * 1024)
            .dfa_size_limit(1024 * 1024)
            .build()
        else {
            self.error = Some("Invalid regex");
            return;
        };
        for hit in re.find_iter(text) {
            if hit.is_empty() {
                self.hits.clear();
                self.error = Some("Empty match");
                return;
            }
            if self.hits.len() == MATCH_LIMIT {
                self.error = Some("4096+ matches");
                break;
            }
            self.hits.push(hit.range());
        }
        self.active = self.hits.partition_point(|r| r.start < cursor) % self.hits.len().max(1);
    }

    pub fn step(&mut self, forward: bool) {
        let count = self.hits.len().max(1);
        self.active = (self.active + if forward { 1 } else { count - 1 }) % count;
    }

    // Replacement is literal, including '$'. Never apply a truncated result set.
    pub fn all(&self, text: &str) -> Option<String> {
        if self.error.is_some() || self.hits.is_empty() {
            return None;
        }
        let removed = self.hits.iter().map(|r| r.len()).sum::<usize>();
        let size = text.len() - removed + self.hits.len() * self.replacement.len();
        if size > LIMIT {
            return None;
        }
        let mut result = String::with_capacity(size);
        let mut from = 0;
        for hit in &self.hits {
            result.push_str(&text[from..hit.start]);
            result.push_str(&self.replacement);
            from = hit.end;
        }
        result.push_str(&text[from..]);
        Some(result)
    }
}
