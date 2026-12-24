//! A view as a terminal shows it: its text, in the terminal's own 16 colors or in none.

use std::io::{self, Write};

use crate::view::{Geometry, Line, Sink, Style};

/// Writes a view for a terminal, or in plain text without `color`.
pub struct Ansi<W> {
    out: W,
    color: bool,
    buf: String,
}

impl<W: Write> Ansi<W> {
    pub fn new(out: W, color: bool) -> Self {
        let buf = String::new();
        Self { out, color, buf }
    }
}

/// A style's SGR parameters.
fn sgr(style: Style) -> Option<&'static str> {
    Some(match style {
        Style::Plain => return None,
        Style::Dim => "90",
        Style::Heading => "1",
        Style::Tag => "34",
        Style::Length => "33",
        Style::Number => "35",
        Style::Text => "32",
        Style::Name => "36",
        Style::Constant => "35",
        Style::Space => "33",
        Style::Error => "1;31",
    })
}

impl<W: Write> Sink for Ansi<W> {
    fn begin(&mut self, _: Option<Geometry>) -> io::Result<()> {
        Ok(())
    }

    fn line(&mut self, line: &Line) -> io::Result<()> {
        let buf = &mut self.buf;
        buf.clear();
        let mut from = 0;
        for &(style, end) in &line.runs {
            let text = &line.text[from..end as usize];
            from = end as usize;
            match sgr(style).filter(|_| self.color) {
                Some(sgr) => {
                    for part in ["\x1b[", sgr, "m", text, "\x1b[m"] {
                        buf.push_str(part);
                    }
                }
                None => buf.push_str(text),
            }
        }
        buf.push_str(&line.text[from..]);
        let end = buf.trim_end_matches(' ').len();
        buf.truncate(end);
        buf.push('\n');
        self.out.write_all(buf.as_bytes())
    }
}
