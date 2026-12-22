//! `ada-hex [FILE]`: the view of a binary file, in a terminal's colors, or for ada (`--view`).

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use ada_hex::ansi::Ansi;
use ada_hex::view::{Writer, shown};
use ada_hex::{As, show};

const USAGE: &str = "\
usage: ada-hex [options] [FILE | -]

Shows what a binary file holds: ASN.1 (DER, PEM) and CBOR (COSE) as a tree of its items, and
every file's bytes as hex, colored by what they are. Reads stdin when FILE is `-` or omitted.

options:
  -f, --format NAME  read FILE as asn1, cbor, cwt (a CWT or its claims) or hex (hex alone), not
                     as what it looks like
      --name NAME    what the view's title calls stdin
      --color WHEN   auto (a terminal), always or never
      --view         write the view as ada reads it
  -h, --help         show this help
  -V, --version      show the version
";

#[derive(Debug, Default, PartialEq, Eq)]
struct Args {
    file: Option<PathBuf>,
    /// Stdin's name.
    name: Option<String>,
    format: Option<As>,
    /// `None` for auto.
    color: Option<bool>,
    view: bool,
    help: bool,
    version: bool,
}

fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Args, String> {
    let mut out = Args::default();
    let mut args = args.into_iter();
    let (mut only_files, mut named) = (false, false);
    while let Some(arg) = args.next() {
        let text = arg.to_string_lossy();
        if only_files || text == "-" || !text.starts_with('-') {
            if named {
                return Err(format!(
                    "unexpected argument `{text}`: ada-hex shows one file"
                ));
            }
            named = true;
            out.file = (only_files || text != "-").then(|| arg.into());
            continue;
        }
        let (flag, inline) = match text.split_once('=') {
            Some((flag, value)) if flag.starts_with("--") => (flag, Some(value.to_owned())),
            _ => (&*text, None),
        };
        let mut value = || {
            let next = || args.next().map(|v| v.to_string_lossy().into_owned());
            (inline.clone().or_else(next)).ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag {
            "--" => only_files = true,
            "-f" | "--format" => {
                let name = value()?;
                let format = As::named(&name);
                let named = format.ok_or(format!("no format `{name}`: asn1, cbor, cwt or hex"))?;
                out.format = Some(named);
            }
            "--name" => out.name = Some(value()?),
            "--color" => {
                out.color = match &*value()? {
                    "auto" => None,
                    "always" => Some(true),
                    "never" => Some(false),
                    other => return Err(format!("no --color `{other}`: auto, always or never")),
                }
            }
            "--view" => out.view = true,
            "-h" | "--help" => out.help = true,
            "-V" | "--version" => out.version = true,
            _ => {
                return Err(format!(
                    "unknown option `{text}` (ada-hex --help lists them)"
                ));
            }
        }
    }
    Ok(out)
}

fn run(args: &Args) -> io::Result<()> {
    let (name, input): (_, Box<dyn BufRead>) = match &args.file {
        Some(path) => {
            let name = path.file_name().unwrap_or(path.as_os_str());
            (
                name.to_string_lossy(),
                Box::new(BufReader::new(File::open(path)?)),
            )
        }
        None => {
            let name = args.name.as_deref().unwrap_or("stdin");
            (name.into(), Box::new(io::stdin().lock()))
        }
    };
    let stdout = io::stdout().lock();
    let color = args.color.unwrap_or_else(|| {
        let asked_not = std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty());
        stdout.is_terminal() && !asked_not
    });
    let mut out = BufWriter::with_capacity(1 << 16, stdout);
    match args.view {
        true => show(&name, input, args.format, &mut Writer::new(&mut out))?,
        false => show(&name, input, args.format, &mut Ansi::new(&mut out, color))?,
    }
    out.flush()
}

/// Say what went wrong, the escapes of a file's name or an argument written out.
fn say(error: &str) {
    eprintln!("ada-hex: {}", shown(error));
}

fn main() -> ExitCode {
    let args = match parse(std::env::args_os().skip(1)) {
        Ok(args) => args,
        Err(e) => {
            say(&e);
            return ExitCode::from(2);
        }
    };
    let said = match () {
        () if args.help => Some(USAGE.to_owned()),
        () if args.version => Some(format!("ada-hex {}\n", env!("CARGO_PKG_VERSION"))),
        () => None,
    };
    let result = match said {
        Some(said) => io::stdout().write_all(said.as_bytes()),
        None => run(&args),
    };
    match result {
        // a reader that has seen enough, as `head`
        Err(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            let name = args.file.as_deref().unwrap_or(Path::new("stdin"));
            say(&format!("{}: {e}", name.display()));
            ExitCode::from(1)
        }
        _ => ExitCode::SUCCESS,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ada_tlv::Format;

    #[test]
    fn arguments() {
        let args = |list: &[&str]| parse(list.iter().map(OsString::from));
        let cbor = Some(As::Format(Format::Cbor));
        let got = args(&["--view", "-f", "cbor", "--", "-x"]).unwrap();
        assert_eq!(
            (got.view, got.format, got.file),
            (true, cbor, Some("-x".into()))
        );
        assert_eq!(args(&["-"]).unwrap(), Args::default());
        let got = args(&["--name", "-x", "-"]).unwrap();
        assert_eq!((got.name.as_deref(), got.file), (Some("-x"), None));
        assert_eq!(args(&["--color=always", "a"]).unwrap().color, Some(true));
        for bad in [
            &["a", "b"][..],
            &["-", "b"],
            &["-f"],
            &["-f", "x"],
            &["--nope"],
            &["--color", "x"],
        ] {
            assert!(args(bad).is_err(), "{bad:?}");
        }
    }
}
