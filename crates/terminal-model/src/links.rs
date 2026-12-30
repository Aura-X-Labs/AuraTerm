//! Resolve terminal links without interpreting display styles as hyperlinks.
use super::{Column, Dimensions, Flags, Line, Point, TerminalModel};
use regex::Regex;
use std::{ops::Range, sync::LazyLock};

/// The normalized browser target and its visible (row, column range) fragments.
#[derive(Debug, PartialEq, Eq)]
pub struct WebLink {
    pub url: String,
    pub spans: Vec<(usize, Range<usize>)>,
}

const MAX_CELLS: usize = 8192;
const TABLE_ROWS: i32 = 8;

fn web_url(raw: &str) -> Option<String> {
    if raw.chars().any(char::is_control) {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    (matches!(url.scheme(), "http" | "https") && url.has_host()).then(|| url.into())
}

// Keep the original coordinates through UTF-8 conversion, wide glyphs, and
// discontinuous row fragments. Don't infer grid width from the URL string.
#[derive(Default)]
struct Text {
    text: String,
    cells: Vec<(usize, Point)>,
}

impl Text {
    fn append(&mut self, model: &TerminalModel, row: Line, cols: Range<usize>) {
        let grid = model.term.grid();
        for col in cols {
            let p = Point::new(row, Column(col));
            let cell = &grid[p];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            self.cells.push((self.text.len(), p));
            if cell.flags.contains(Flags::HIDDEN) || cell.hyperlink().is_some() {
                self.text.push(' ');
            } else {
                self.text.push(cell.c);
                if let Some(extra) = cell.zerowidth() {
                    self.text.extend(extra);
                }
            }
        }
    }

    fn offset(&self, p: Point) -> Option<usize> {
        let i = self.cells.binary_search_by_key(&p, |&(_, p)| p).ok()?;
        Some(self.cells[i].0)
    }

    fn positions(&self, range: Range<usize>) -> &[(usize, Point)] {
        let start = self.cells.partition_point(|(i, _)| *i < range.start);
        let end = self.cells.partition_point(|(i, _)| *i < range.end);
        &self.cells[start..end]
    }
}

impl TerminalModel {
    fn target(&self, uri: &str, cells: &[(usize, Point)]) -> Option<WebLink> {
        let url = web_url(uri)?;
        let mut spans: Vec<(usize, Range<usize>)> = Vec::new();
        let grid = self.term.grid();
        for &(_, p) in cells {
            let row = p.line.0 + grid.display_offset() as i32;
            if !(0..self.term.screen_lines() as i32).contains(&row) {
                continue;
            }
            let end = p.column.0 + 1 + usize::from(grid[p].flags.contains(Flags::WIDE_CHAR));
            match spans.last_mut() {
                Some((r, cols)) if *r == row as usize => cols.end = end,
                _ => spans.push((row as usize, p.column.0..end)),
            }
        }
        Some(WebLink { url, spans })
    }

    fn logical_line(&self, at: Point) -> Text {
        let grid = self.term.grid();
        let last = self.term.last_column();
        let limit = MAX_CELLS / self.term.columns() + 1;
        let mut first = at.line;
        for _ in 0..limit {
            if first <= self.term.topmost_line()
                || !grid[first - 1usize][last].flags.contains(Flags::WRAPLINE)
            {
                break;
            }
            first -= 1;
        }
        let mut text = Text::default();
        for row in first.0..=self.term.bottommost_line().0.min(at.line.0 + limit as i32) {
            text.append(self, Line(row), 0..self.term.columns());
            if !grid[Line(row)][last].flags.contains(Flags::WRAPLINE) {
                break;
            }
        }
        text
    }

    /// Raw OSC 8 target, or the wrapped logical line with the clicked byte offset.
    pub fn link_text(&self, at: (usize, usize)) -> (String, Option<usize>) {
        let p = self.viewport_point(at);
        if let Some(link) = self.term.grid()[p].hyperlink() {
            return (link.uri().to_string(), None);
        }
        let line = self.logical_line(p);
        let offset = line.offset(p).unwrap_or(line.text.len());
        (line.text, Some(offset))
    }

    /// Resolve one cell. Explicit targets win even when their labels look like URLs.
    pub fn web_link(&self, at: (usize, usize)) -> Option<WebLink> {
        if at.0 >= self.term.columns() || at.1 >= self.term.screen_lines() {
            return None;
        }
        let p = self.viewport_point(at);
        let grid = self.term.grid();
        if grid[p].flags.contains(Flags::HIDDEN) {
            return None;
        }
        if let Some(link) = grid[p].hyperlink() {
            let line = self.logical_line(p);
            let i = line.cells.binary_search_by_key(&p, |&(_, p)| p).ok()?;
            let same = |i: usize| {
                let cell = &grid[line.cells[i].1];
                !cell.flags.contains(Flags::HIDDEN) && cell.hyperlink().as_ref() == Some(&link)
            };
            let mut cells = i..i + 1;
            while cells.start > 0 && same(cells.start - 1) {
                cells.start -= 1;
            }
            while cells.end < line.cells.len() && same(cells.end) {
                cells.end += 1;
            }
            return self.target(link.uri(), &line.cells[cells]);
        }
        if grid[p].c.is_whitespace() {
            return None;
        }
        if let Some(link) = self.table_link(p) {
            return Some(link);
        }
        static URL: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r#"(?i)https?://[^\s<>"'│|]+"#).expect("constant URL expression")
        });
        let line = self.logical_line(p);
        let offset = line.offset(p)?;
        let m = URL
            .find_iter(&line.text)
            .find(|m| m.range().contains(&offset))?;
        let mut raw = m
            .as_str()
            .trim_end_matches(['.', ',', ';', ':', '!', '?', '，', '。']);
        if raw.ends_with(')') && raw.matches(')').count() > raw.matches('(').count() {
            raw = &raw[..raw.len() - 1];
        }
        let end = m.start() + raw.len();
        if offset >= end {
            return None;
        }
        self.target(raw, line.positions(m.start()..end))
    }

    // TUI tables use hard line breaks. Join only parenthesized URLs in the
    // same field, bounded by column gutters or table rules on each row.
    fn table_link(&self, p: Point) -> Option<WebLink> {
        static TABLE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"(?i)\((https?://[^\s<>"'()│|]+)\)"#).unwrap());
        let grid = self.term.grid();
        let width = self.term.columns();
        let gutter = |line: Line, x: usize| {
            let row = &grid[line];
            let blank = |col| {
                row[Column(col)].c == ' '
                    && !row[Column(col)].flags.contains(Flags::WIDE_CHAR_SPACER)
            };
            let rule = |col| matches!(row[Column(col)].c, '│' | '|');
            rule(x)
                || blank(x)
                    && (x == 0
                        || x + 1 == width
                        || blank(x - 1)
                        || blank(x + 1)
                        || rule(x - 1)
                        || rule(x + 1))
        };
        let mut left = p.column.0;
        while left > 0 && !gutter(p.line, left - 1) {
            left -= 1;
        }
        let mut field = Text::default();
        let first = self.term.topmost_line().0.max(p.line.0 - TABLE_ROWS + 1);
        let last = self.term.bottommost_line().0.min(p.line.0 + TABLE_ROWS - 1);
        for row in first..=last {
            let line = Line(row);
            if (left > 0 && !gutter(line, left - 1))
                || gutter(line, left)
                || grid[line][self.term.last_column()]
                    .flags
                    .contains(Flags::WRAPLINE)
            {
                if line >= p.line {
                    break;
                }
                field = Text::default();
                continue;
            }
            let right = (left..width).find(|&x| gutter(line, x)).unwrap_or(width);
            field.append(self, line, left..right);
            if field.text.len() > MAX_CELLS {
                return None;
            }
        }
        let offset = field.offset(p)?;
        let m = TABLE
            .captures_iter(&field.text)
            .map(|c| c.get(1).unwrap())
            .find(|m| m.range().contains(&offset))?;
        let cells = field.positions(m.range());
        let first = cells.first()?.1.line;
        let last = cells.last()?.1.line;
        if last == first || last.0 - first.0 >= TABLE_ROWS {
            return None;
        }

        // A line may end immediately after "https://". Once the host begins,
        // it must finish on the same row, never in an adjacent line of text.
        let scheme_end = m.start() + m.as_str().find("://")? + 3;
        let host_line = cells.iter().find(|(i, _)| *i == scheme_end)?.1.line;
        if host_line.0 > first.0 + 1 || field.text[scheme_end..m.end()].contains("://") {
            return None;
        }
        let split = cells
            .iter()
            .find(|(_, p)| p.line > host_line)
            .map_or(m.end(), |c| c.0);
        let authority = &field.text[scheme_end..split];
        if authority.starts_with('/')
            || (split < m.end() && !authority.contains(['/', '?', '#']))
            || m.as_str().contains(['@', '\\'])
            || field.text[split..m.end()].contains(':')
        {
            return None;
        }
        self.target(m.as_str(), cells)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_non_web_schemes_and_control_characters() {
        for raw in [
            "file:///etc/passwd",
            "javascript:alert(1)",
            "https://a.io/\n",
            "https://",
        ] {
            assert!(web_url(raw).is_none());
        }
    }
}
