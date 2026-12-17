//! `cargo xtask lackey`: valgrind lackey's `--trace-mem=yes` log on stdin to each 16-byte line it
//! touched, once, in the order first touched: `I hexline` for a fetch, `D hexline` for a load,
//! store or modify, the line being the address without its last hex digit. An access that runs past
//! its line touches the next ones too. `bench/order/lackey.zsh` reads the trace through it. Lines
//! were 256 bytes until MEM-030: most constants in `.rodata` are under 64, so each one read brought
//! its neighbors into the order.

use std::collections::HashSet;
use std::io::{self, BufRead, Write};

/// What one log line touched: `I` or `D`, and its first and last 16-byte lines; `None` for the
/// lines that aren't accesses (valgrind's own messages). `I  04016c5,3`, ` L 1ffefffd40,8`: the
/// address in hex, the size in decimal.
fn access(line: &[u8]) -> Option<(char, u64, u64)> {
    let (kind, rest) = match line {
        [b'I', b' ', rest @ ..] => ('I', rest),
        [b' ', b'L' | b'S' | b'M', b' ', rest @ ..] => ('D', rest),
        _ => return None,
    };
    let (addr, size) = str::from_utf8(rest).ok()?.trim().split_once(',')?;
    let addr = u64::from_str_radix(addr, 16).ok()?;
    let size: u64 = size.parse().ok()?;
    Some((kind, addr >> 4, addr.checked_add(size.max(1) - 1)? >> 4))
}

pub fn filter(mut input: impl BufRead, mut out: impl Write) -> io::Result<()> {
    let mut seen: [HashSet<u64>; 2] = Default::default();
    let mut line = Vec::with_capacity(64);
    loop {
        line.clear();
        if input.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let Some((kind, first, last)) = access(&line) else {
            continue;
        };
        for touched in first..=last {
            if seen[usize::from(kind == 'D')].insert(touched) {
                writeln!(out, "{kind} {touched:x}")?;
            }
        }
    }
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(log: &str) -> String {
        let mut out = Vec::new();
        filter(log.as_bytes(), &mut out).unwrap();
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn keeps_each_line_once_in_first_touch_order() {
        let log = "==1== Lackey, an example Valgrind tool\n\
                   I  04016c1,3\n \
                   S 1ffefffd38,8\n\
                   I  04016c8,4\n \
                   L 1ffefffd40,8\n \
                   M 04016c0,4\n\
                   I  04016d0,2\n";
        // 04016c1 and 04016c8 share a line; the M there is a D, apart from the I
        assert_eq!(
            run(log),
            "I 4016c\nD 1ffefffd3\nD 1ffefffd4\nD 4016c\nI 4016d\n"
        );
    }

    #[test]
    fn an_access_past_its_line_touches_the_next() {
        assert_eq!(
            run(" L 100f,2\n L 2000,32\n"),
            "D 100\nD 101\nD 200\nD 201\n"
        );
        // none of these is an access
        assert_eq!(run("I  0401\n X 0401600,4\nI\tx\nI  zz,1\n"), "");
    }
}
