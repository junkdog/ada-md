//! The interactive loop (ADR-04, ADR-05): an input thread and the workers feed one channel;
//! the main thread blocks in `recv()`, so idle costs nothing, then drains, updates and draws once.

use std::collections::{HashSet, VecDeque};
use std::ffi::{OsStr, OsString};
use std::fmt::Display;
use std::io::{self, Write};
use std::mem;
#[cfg(unix)]
use std::os::fd::AsFd;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, OnceLock};
use std::time::Instant;
use std::{env, thread};

use crate::geom::{Rect, Size as Cells};
use crate::style::Kind;
use crossterm::cursor::Show;
use crossterm::event::{self, Event, KeyEventKind};
use crossterm::execute;
use crossterm::terminal::{
    self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode,
    enable_raw_mode,
};

use super::{
    AT_ONCE, Bindings, Cmd, Effects, Keymap, Msg, Picking, ScrollBy, Size, State, editor_command,
    osc52, update,
};
use crate::config::{self, Underline};
use crate::grid::{Grid, Screen};
use crate::guard;
use crate::images;
use crate::layout::PIECE_WEIGHT;
use crate::probe::{self, Found};
use crate::record::Recorder;
use crate::theme::StyleKey;
use crate::ui;

/// The terminal: each frame diffed against the last and written to stdout in one write.
type Term = Screen<Frames>;

/// Stdout for whole frames, past std's line buffer, which writes up to a frame's last newline and
/// the rest at the flush: two writes, and the terminal woken for each (TRM-011). What else goes
/// through `io::stdout()` is flushed there before the next frame, so the two stay in order.
pub(crate) struct Frames;

impl Write for Frames {
    #[cfg(unix)]
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        Ok(rustix::io::write(io::stdout(), buf)?)
    }

    /// Windows' console takes UTF-16, which std's handle writes.
    #[cfg(not(unix))]
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        io::stdout().write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

/// The terminal's size in cells, asked of stdout, which is the terminal while ada has the screen:
/// crossterm's `size` opens and closes `/dev/tty` at every call, three syscalls a frame where
/// this is one (TRM-011).
#[cfg(unix)]
fn screen_size() -> io::Result<(u16, u16)> {
    match rustix::termios::tcgetwinsize(io::stdout()) {
        Ok(size) => Ok((size.ws_col, size.ws_row)),
        Err(_) => terminal::size(),
    }
}

#[cfg(not(unix))]
fn screen_size() -> io::Result<(u16, u16)> {
    terminal::size()
}

/// Whether ada has the terminal, from [`take`] to [`restore_terminal`].
static TAKEN: AtomicBool = AtomicBool::new(false);

/// Take the terminal for the first time: a panic hook that gives it back, then [`take`].
pub(crate) fn init_terminal(mouse: bool) -> io::Result<Term> {
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // a panic `guard::catch` handles leaves the terminal as it is
        if guard::catching() {
            return;
        }
        restore_terminal();
        hook(info);
    }));
    take(mouse)
}

/// Raw mode, the alternate screen, the keys, and the mouse when `mouse` says so. An error on the
/// way gives back what was taken (FEAT-042).
fn take(mouse: bool) -> io::Result<Term> {
    enable_raw_mode()?;
    TAKEN.store(true, Ordering::Relaxed);
    let taken = execute!(io::stdout(), EnterAlternateScreen)
        .and_then(|()| key_protocol(true))
        .and_then(|()| if mouse { capture_mouse(true) } else { Ok(()) })
        .and_then(|()| new_screen());
    if taken.is_err() {
        restore_terminal();
    }
    taken
}

/// Give the terminal back as it was: raw mode off first (it does more than the screen), the keys
/// as the alternate screen had them before ada, the main screen, the mouse, and the cursor every
/// frame hid. Each is tried even when one before it failed. Nothing when ada hasn't the terminal:
/// a second pop of the keys would take the main screen's.
pub(crate) fn restore_terminal() {
    if !TAKEN.swap(false, Ordering::Relaxed) {
        return;
    }
    let steps = [
        disable_raw_mode(),
        key_protocol(false),
        execute!(io::stdout(), LeaveAlternateScreen),
        capture_mouse(false),
        execute!(io::stdout(), Show),
    ];
    if let Some(e) = steps.into_iter().find_map(Result::err) {
        // not `eprintln!`, which panics when stderr is a terminal that's gone (FEAT-043)
        let _ = writeln!(io::stderr(), "Failed to restore terminal: {e}");
    }
}

/// Call `gone` once `tty` is hung up: its window closed, its connection or its tmux server ended
/// (FEAT-043). SIGHUP ends ada then as a rule, but not where it's ignored, nor where the session's
/// leader takes it and passes it to no one; and crossterm takes the end of the input for nothing
/// read yet, and polls again for good. A thread asleep in `poll(2)`, asked for no event, which
/// tells of a hangup alone; it ends where the terminal can't be polled.
#[cfg(unix)]
fn on_hangup(tty: impl AsFd + Send + 'static, gone: impl FnOnce() + Send + 'static) {
    use rustix::event::{PollFd, PollFlags, poll};
    use rustix::io::Errno;

    // without the thread ada works as well, but for this
    let _ = thread::Builder::new().spawn(move || {
        loop {
            let mut fds = [PollFd::new(&tty, PollFlags::empty())];
            match poll(&mut fds, None) {
                Err(Errno::INTR) => {}
                Ok(_) if fds[0].revents().contains(PollFlags::HUP) => return gone(),
                _ => return,
            }
        }
    });
}

/// Windows ends a console's programs with it.
#[cfg(not(unix))]
fn on_hangup<T>(_: T, _: impl FnOnce() + Send + 'static) {}

/// Wait until a key is pressed, or no more can be: the terminal is gone, or can't be read.
pub(crate) fn wait_for_key() {
    let (tx, rx) = mpsc::channel();
    let gone = tx.clone();
    on_hangup(io::stdout(), move || {
        let _ = gone.send(());
    });
    thread::spawn(move || {
        loop {
            match event::read() {
                Ok(Event::Key(key)) if key.kind == KeyEventKind::Press => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }
        let _ = tx.send(());
    });
    let _ = rx.recv();
}

/// Capture the mouse, or give it back to the terminal: presses, releases and drags, in SGR's
/// encoding. crossterm's own capture also reports every motion with no button held, which
/// ada has no use for.
#[cfg(unix)]
fn capture_mouse(on: bool) -> io::Result<()> {
    let seq = if on {
        "\x1b[?1000h\x1b[?1002h\x1b[?1006h"
    } else {
        "\x1b[?1006l\x1b[?1002l\x1b[?1000l"
    };
    let mut out = io::stdout();
    out.write_all(seq.as_bytes()).and_then(|()| out.flush())
}

/// Ask for kitty's keyboard protocol, or give it up: its first level, which tells keys apart
/// that the legacy encoding sends alike, `Shift-Backspace` from `Backspace` among them. Kitty,
/// WezTerm, foot, Ghostty and others keep a stack of these per screen, so it's pushed on the
/// alternate screen and popped before leaving it; a terminal without the protocol ignores both.
#[cfg(unix)]
fn key_protocol(on: bool) -> io::Result<()> {
    let seq = if on { "\x1b[>1u" } else { "\x1b[<u" };
    let mut out = io::stdout();
    out.write_all(seq.as_bytes()).and_then(|()| out.flush())
}

/// Windows' console reads keys by its own input records, which tell Shift apart already.
#[cfg(not(unix))]
fn key_protocol(_: bool) -> io::Result<()> {
    Ok(())
}

/// Windows' console takes the mouse by its input mode, which crossterm sets.
#[cfg(not(unix))]
fn capture_mouse(on: bool) -> io::Result<()> {
    use crossterm::event::{DisableMouseCapture, EnableMouseCapture};
    if on {
        execute!(io::stdout(), EnableMouseCapture)
    } else {
        execute!(io::stdout(), DisableMouseCapture)
    }
}

/// A screen over the alternate screen just entered, which is blank.
fn new_screen() -> io::Result<Term> {
    let (w, h) = screen_size()?;
    Ok(Screen::new(Frames, Cells::new(w, h)))
}

fn terminal_size() -> Result<Size, String> {
    let (w, h) = screen_size().map_err(|e| e.to_string())?;
    Ok(Size { w, h })
}

/// Draw a frame at the terminal's size, clearing it first if that changed, as ratatui's
/// `Terminal::draw` did. The size is asked at every frame, not taken from the last `Msg::Resize`:
/// one may be waiting still (for the rest of a large document, say), and a frame at the old size
/// would wrap or scroll in a smaller terminal.
pub(crate) fn draw_frame(terminal: &mut Term, state: &State) -> io::Result<()> {
    let (w, h) = screen_size()?;
    if Cells::new(w, h) != terminal.size() {
        terminal.resize(Cells::new(w, h));
    }
    // here, not when the answer comes: the editor's return makes a new screen
    terminal.set_carry(state.graphics.map(|g| g.carry).unwrap_or_default());
    terminal.draw(|grid| ui::view(state, grid))
}

/// Run ada in the terminal until the user quits, for a process that exits next: the documents,
/// their layouts and the caches are left for the OS to reclaim instead of freed (O-31: 45 ms on
/// quit for a 20 MB document).
pub fn run_tui(
    mut state: State,
    path: PathBuf,
    mut effects: Effects,
    mut recorder: Option<Recorder>,
) -> Result<(), String> {
    let mut terminal = init_terminal(state.mouse).map_err(|e| format!("terminal: {e}"))?;
    let result = event_loop(
        &mut terminal,
        &mut state,
        path,
        &mut effects,
        recorder.as_mut(),
    );
    restore_terminal();
    if result.is_ok() && state.config.keep_screen {
        keep_screen(&mut terminal, &state);
    }
    // The recording is a `BufWriter`: its drop writes the tail.
    drop(recorder);
    effects.close();
    std::mem::forget((terminal, state, effects));
    result
}

/// Leave the last frame on the screen ada just gave back, below the command that ran it: the
/// document's rows, without the status bar or the blank rows under a short document. Not when
/// the terminal changed size since the frame, which would wrap or cut its rows. Kitty images go to
/// the main screen's image store first: the alternate screen's held them.
fn keep_screen(terminal: &mut Term, state: &State) {
    let size = terminal.size();
    if screen_size().ok() != Some((size.width, size.height)) {
        return;
    }
    let mut blank = Grid::empty(Rect::new(0, 0, 1, 1));
    blank.fill(state.theme.style(StyleKey::Text));
    let shown = terminal.shown();
    let mut rows = size.height.saturating_sub(1);
    while rows > 0 && (0..size.width).all(|x| shown[(x, rows - 1)] == blank[(0, 0)]) {
        rows -= 1;
    }
    // the kitty images in the kept rows, sent to the main screen's image store first, all of them:
    // the kept frame leaves out the transmission the first frame to paint an image carried, which
    // named a shared memory object the terminal has unlinked since (IMG-002)
    let mut colors = HashSet::new();
    for y in 0..rows {
        for x in 0..size.width {
            if let (true, Kind::Rgb(r, g, b)) =
                (shown[(x, y)].is_image(), shown[(x, y)].fg().kind())
            {
                colors.insert(u32::from_be_bytes([0, r, g, b]));
            }
        }
    }
    // through the handle the kept frame goes through, so they reach the terminal before it
    let mut out = Frames;
    for t in state
        .images
        .transmits()
        .filter(|t| colors.contains(&t.color))
    {
        let _ = out.write_all(t.seq().as_bytes());
    }
    let _ = terminal.keep(rows);
}

/// One malloc arena for every thread (glibc), set before any thread starts. A document the loader
/// builds lands in its thread's arena, layouts built on the UI thread in the main one, and pages
/// freed in one arena don't serve the other: a session on a 2 MB document that reloaded and
/// resized peaked 6–27 MiB higher, and its first paint 4 MiB (O-32, ADR-27). Print mode too,
/// since highlighting runs on a watched thread (F-06): its arena put 2 MB's print 3.7 MiB higher,
/// and one arena is no slower with O-04's parallel blocks (experiment 20). Nothing under Miri,
/// which can't call `mallopt`, so the tests through here run there too.
#[cfg(all(target_os = "linux", target_env = "gnu", not(miri)))]
pub fn one_arena() {
    // SAFETY: `mallopt` only changes a setting of glibc's malloc; `M_ARENA_MAX` caps the arenas
    // created from now on, and no other thread runs yet.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 1);
    }
}

#[cfg(any(not(all(target_os = "linux", target_env = "gnu")), miri))]
pub fn one_arena() {}

/// Up to `n` malloc arenas (glibc), set before the threads that use them start. A print streamed
/// a piece at a time (O-52) gives its workers an arena each: on one, they waited on its lock and
/// on the kernel's for the blocks it maps, ~1.7× the CPU of a whole print on a JSON file, for
/// 1–2 MiB of peak. Nothing under Miri, as `one_arena`.
#[cfg(all(target_os = "linux", target_env = "gnu", not(miri)))]
pub fn arenas(n: usize) {
    // SAFETY: as in `one_arena`; only threads started after this get the new arenas.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, n.try_into().unwrap_or(i32::MAX));
    }
}

#[cfg(any(not(all(target_os = "linux", target_env = "gnu")), miri))]
pub fn arenas(_: usize) {}

/// The size below which a document's viewer gets `padded_top`'s room (MEM-035).
pub const PAD_BELOW: u64 = 1 << 20;

/// 1 MiB of room kept past the heap's top (glibc's `M_TOP_PAD`), for a viewer that starts on a
/// document under `PAD_BELOW`. glibc trims the top to 128 KiB as blocks are freed, so the next
/// layout faulted those pages in again: with the room, M's paint takes 7% less CPU and M's and
/// L's reloads 8–10% less time, at level peaks (MEM-035, experiment 181). Not from 1 MiB:
/// setting the pad freezes glibc's mmap threshold at 128 KiB, so a larger document's big blocks
/// are mapped and faulted in fresh each time (XL's reload +8%), where the threshold would have
/// risen. It stays set for the session, a larger document opened later included. Nothing under
/// Miri, as `one_arena`.
#[cfg(all(target_os = "linux", target_env = "gnu", not(miri)))]
pub fn padded_top() {
    // SAFETY: as in `one_arena`; `mallopt` takes the arena's lock, so a thread already
    // allocating sees the setting before or after, never half of it.
    unsafe {
        libc::mallopt(libc::M_TOP_PAD, 1 << 20);
    }
}

#[cfg(any(not(all(target_os = "linux", target_env = "gnu")), miri))]
pub fn padded_top() {}

fn event_loop(
    terminal: &mut Term,
    state: &mut State,
    path: PathBuf,
    effects: &mut Effects,
    mut recorder: Option<&mut Recorder>,
) -> Result<(), String> {
    let size = terminal_size()?;
    // The terminal is asked for its image support before the first frame, and its answer read on
    // the input thread, so the text paints without waiting for it (O-06).
    let plan = images::plan(state.config.images, |name| env::var(name).ok());
    if plan.is_some_and(|p| p.ask) {
        let mut out = io::stdout();
        out.write_all(&images::query())
            .and_then(|()| out.flush())
            .map_err(|e| format!("terminal: {e}"))?;
    }
    let deadline = Instant::now() + probe::WAIT;
    let (tx, rx) = mpsc::channel();
    effects.spawn_workers(&tx);
    let (resume, resumed) = mpsc::channel();
    // the input thread starts once the first frame is out, which nothing typed before could change
    // (INIT-006)
    let mut input = Some((tx, resumed));
    let lost = Lost::default();

    // a document is read and laid out to its first frame, which is drawn before the rest (LAY-014,
    // PAR-027)
    state.head_first = true;
    let mut queue = VecDeque::from([Msg::Init { size }, Msg::Open { path }]);
    // What waits for a navigation's document, which loads off this thread (O-32): keys and
    // resizes answer from the document on screen meanwhile, but `Back Back` still goes back
    // twice, and a save during a reload is read once it is in.
    let mut held: VecDeque<Msg> = VecDeque::new();
    // the commands of the messages applied that no frame waits for, run once it's drawn
    let mut waiting: Vec<Cmd> = Vec::new();
    // `S` was pressed, and the input thread waits to hear whether the save box opened
    let mut saving = false;
    loop {
        // whether a message may have changed what the screen shows, which takes a frame
        let mut shown = false;
        while let Some(msg) = queue.pop_front() {
            // a document laid out head first is whole, its parse too (PAR-027), before any message
            // reads it: its frame waits for the next one (LAY-014)
            if state.layout_partial() {
                let mut results = Vec::new();
                for cmd in state.lay_out_rest() {
                    results.extend(run_cmd(terminal, effects, cmd, state.mouse)?);
                }
                queue.push_front(msg);
                for msg in results.into_iter().rev() {
                    queue.push_front(msg);
                }
                continue;
            }
            if state.loading() && msg.waits_for_load() {
                held.push_back(msg);
                continue;
            }
            if let Some(rec) = recorder.as_deref_mut() {
                rec.log(&msg).map_err(|e| format!("recording: {e}"))?;
            }
            shown |= state.may_show(&msg);
            if let Msg::Graphics {
                proto, cell, wire, ..
            } = msg
            {
                let cell = Cells::new(cell.w, cell.h);
                effects.set_encoder(images::Encoder::new(proto, cell).wire(wire));
            }
            let handed = msg.hands_over_terminal();
            let listing = msg.may_list_themes();
            let picks = msg.picks();
            saving |= msg == Msg::SaveConfig;
            // An effect's results apply before any input queued behind the message, so a quick
            // `Back Back` can't overtake the load the first one started.
            let mut results = Vec::new();
            // a search key with a message behind it, a pasted pattern's `Enter`, draws no frame
            // before that message: found whole, not on its screen first (SRCH-012)
            let alone = !matches!(msg, Msg::SearchInput { .. }) || queue.is_empty();
            state.head_first &= alone;
            for cmd in update(state, msg) {
                if cmd.waits_for_frame() {
                    waiting.push(cmd);
                } else {
                    results.extend(run_cmd(terminal, effects, cmd, state.mouse)?);
                }
            }
            state.head_first = true;
            if handed {
                // the editor, or the shell ada was suspended to, may have left the terminal
                // another size
                let now = terminal_size()?;
                if now != state.size {
                    results.push(Msg::Resize { size: now });
                }
                // the input thread waits after sending `Edit` or `Suspend`, so it can't steal the
                // editor's keys, nor read the tty before raw mode is back
                let _ = resume.send(Reply::Back);
            }
            if listing {
                // and after a change in the settings, to hear whether the theme list opened, or a
                // click closed them
                let _ = resume.send(Reply::Settings {
                    list: state.outline.is_some(),
                    open: state.settings.is_some(),
                });
            }
            if picks {
                // and after the picker's, to hear what it has open
                let _ = resume.send(Reply::Picking(state.picking()));
            }
            if !state.loading() {
                results.extend(held.drain(..));
            }
            for msg in results.into_iter().rev() {
                queue.push_front(msg);
            }
        }
        // The file was read inline, and its text applied before the queue ran dry.
        if mem::take(&mut saving) {
            let _ = resume.send(Reply::Opened(state.save.is_some()));
        }
        if let Some(why) = lost.get() {
            return Err(why.clone());
        }
        if state.quit {
            return Ok(());
        }
        if state.take_redraw() || shown {
            draw_frame(terminal, state).map_err(|e| e.to_string())?;
        }
        if let Some((tx, resumed)) = input.take() {
            let keys = state.config.keys.clone();
            let (gone, why) = (tx.clone(), Arc::clone(&lost));
            on_hangup(io::stdout(), move || lose(&why, "hung up", &gone));
            let images = plan.map(|p| (p, deadline));
            spawn_input(tx, keys, resumed, size, images, Arc::clone(&lost));
        }
        for cmd in waiting.drain(..) {
            queue.extend(run_cmd(terminal, effects, cmd, state.mouse)?);
        }
        // The rest of a document laid out head first, now that its first frame is out (LAY-014):
        // of a note's parse at once (PAR-027; XL's takes ~1.8 ms), then of the layout a slice at a
        // time, each on the cores (LAY-015). After each, the highlighting that frame waits
        // for paints as it comes, and every other message waits for the rest. The first slice is
        // one core's: four cores' worth, the crew started for it, held what came after XL's frame
        // 0.7 ms longer (B2's first paint +4 to +6%). The others are heavy enough for two threads:
        // lighter, up to five cores laid out all of it on this one (LAY-023). With one helper on
        // four cores XL is ready after 11.6 ms, 14.4 before; with three 10.1, for another 5% of the
        // start's CPU and 1 MiB of its peak.
        let mut later = Vec::new();
        let mut slice = REST_SLICE;
        // read for a large note alone (INIT-012)
        let on_cores = || match crate::cores() {
            1 => REST_SLICE,
            cores => (REST_SLICE * cores as u64).max(2 * PIECE_WEIGHT),
        };
        while state.layout_partial() {
            let cmds = match state.unread() {
                true => state.read_rest().into_iter().collect(),
                false => {
                    let weight = mem::replace(&mut slice, on_cores());
                    state.lay_out_more(Some(weight))
                }
            };
            for cmd in cmds {
                queue.extend(run_cmd(terminal, effects, cmd, state.mouse)?);
            }
            let mut painted = state.take_redraw();
            for msg in rx.try_iter() {
                if !matches!(msg, Msg::Highlighted { .. }) {
                    later.push(msg);
                    continue;
                }
                painted |= state.may_show(&msg);
                if let Some(rec) = recorder.as_deref_mut() {
                    rec.log(&msg).map_err(|e| format!("recording: {e}"))?;
                }
                for cmd in update(state, msg) {
                    queue.extend(run_cmd(terminal, effects, cmd, state.mouse)?);
                }
            }
            if painted {
                draw_frame(terminal, state).map_err(|e| e.to_string())?;
            }
        }
        // The rest of a search whose frame showed only the matches on its screen (SRCH-012), a
        // slice at a time until a message comes: a newer pattern drops it, anything else has
        // `update` find the rest first. Once it's all found, its counter is drawn.
        if queue.is_empty() && later.is_empty() && state.search_partial() {
            loop {
                if let Ok(msg) = rx.try_recv() {
                    later.push(msg);
                    break;
                }
                if state.search_more(Some(SEARCH_SLICE)) {
                    draw_frame(terminal, state).map_err(|e| e.to_string())?;
                    break;
                }
            }
        }
        // What can be decoded in the lines that came into view (ACT-042), looked for with their frame
        // out: another only when they have some.
        if state.config.underline != Underline::Off && queue.is_empty() && later.is_empty() {
            if let Some(cmd) = state.find_decodable(AT_ONCE) {
                queue.extend(run_cmd(terminal, effects, cmd, state.mouse)?);
            }
            if state.take_redraw() {
                draw_frame(terminal, state).map_err(|e| e.to_string())?;
            }
        }
        if !queue.is_empty() || !later.is_empty() {
            for msg in later {
                enqueue(&mut queue, msg);
            }
            continue;
        }

        let waiting = rx.try_recv().or_else(|_| {
            // nothing to do until a key comes: the prompt's first needs the searchable text
            state.ready_search();
            rx.recv()
        });
        let Ok(msg) = waiting else {
            return Ok(());
        };
        for msg in std::iter::once(msg).chain(rx.try_iter()) {
            enqueue(&mut queue, msg);
        }
    }
}

/// The [weight](crate::layout::lay_out_more) of a layout laid out head first that the event loop
/// lays out for each core between two looks at the highlighting that came for its first frame
/// (LAY-014): ~0.3 ms of a large note's, about 2,000 of its rows. The first slice is one core's; on
/// more than one, the others are two threads' [`PIECE_WEIGHT`] at least.
const REST_SLICE: u64 = 96 << 10;

/// The searchable text a search whose frame is out goes on through between two looks for a
/// message (SRCH-012): ~0.2–0.5 ms of a frequent pattern's matches. In a long file, each thread that
/// searches it takes as much (SRCH-013).
const SEARCH_SLICE: usize = 1 << 20;

/// Queue `msg` read from the channel. A resize drag produces a burst, and so do typing a search
/// pattern quickly and dragging a selection: only the last one matters. Scrolls the same way
/// merge ([`coalesce`]).
fn enqueue(queue: &mut VecDeque<Msg>, msg: Msg) {
    let superseded = matches!(
        (&msg, queue.back()),
        (Msg::Resize { .. }, Some(Msg::Resize { .. }))
            | (Msg::SearchInput { .. }, Some(Msg::SearchInput { .. }))
            | (Msg::OutlineFilter { .. }, Some(Msg::OutlineFilter { .. }))
            | (Msg::Drag { .. }, Some(Msg::Drag { .. }))
    );
    if superseded {
        queue.pop_back();
    }
    match queue
        .back_mut()
        .and_then(|last| coalesce(last, &msg).map(|m| (last, m)))
    {
        Some((last, merged)) => *last = merged,
        None => queue.push_back(msg),
    }
}

/// One message for two in a row that move the same way, so a burst of wheel notches scrolls
/// once a frame. Every move clamps at its ends, so two the same way land where their sum does.
fn coalesce(last: &Msg, next: &Msg) -> Option<Msg> {
    let same = |a: i32, b: i32| a.signum() == b.signum();
    Some(match (last, next) {
        (
            Msg::Scroll {
                by: ScrollBy::Rows(a),
            },
            Msg::Scroll {
                by: ScrollBy::Rows(b),
            },
        ) if same(*a, *b) => Msg::Scroll {
            by: ScrollBy::Rows(a.saturating_add(*b)),
        },
        (Msg::ScrollCodeX { by: a }, Msg::ScrollCodeX { by: b })
            if same(i32::from(*a), i32::from(*b)) =>
        {
            Msg::ScrollCodeX {
                by: a.saturating_add(*b),
            }
        }
        (Msg::OutlineMove { by: a }, Msg::OutlineMove { by: b }) if same(*a, *b) => {
            Msg::OutlineMove {
                by: a.saturating_add(*b),
            }
        }
        (Msg::HelpScroll { by: a }, Msg::HelpScroll { by: b }) if same(*a, *b) => Msg::HelpScroll {
            by: a.saturating_add(*b),
        },
        (Msg::SettingsMove { by: a }, Msg::SettingsMove { by: b }) if same(*a, *b) => {
            Msg::SettingsMove {
                by: a.saturating_add(*b),
            }
        }
        _ => return None,
    })
}

/// Run one command: the terminal's own here, the rest through the effect runner. `mouse` says
/// whether the mouse is captured, to take it again after the editor.
fn run_cmd(
    terminal: &mut Term,
    effects: &mut Effects,
    cmd: Cmd,
    mouse: bool,
) -> Result<Option<Msg>, String> {
    match cmd {
        Cmd::SpawnEditor { file, line } => edit(terminal, &file, line, mouse),
        Cmd::Suspend => {
            suspend(terminal, mouse).map_err(|e| format!("terminal: {e}"))?;
            Ok(None)
        }
        Cmd::Mouse(on) => {
            capture_mouse(on).map_err(|e| format!("terminal: {e}"))?;
            Ok(None)
        }
        Cmd::Osc52(text) => {
            let mut out = io::stdout();
            let seq = osc52(&text, env::var_os("TMUX").is_some());
            out.write_all(seq.as_bytes())
                .and_then(|()| out.flush())
                .map_err(|e| format!("clipboard: {e}"))?;
            Ok(None)
        }
        Cmd::WriteConfig { path, text } => Ok(Some(match config::write(&path, &text) {
            Ok(()) => Msg::ConfigWritten { path },
            Err(e) => Msg::ConfigFailed {
                error: format!("can't write {}: {e}", path.display()),
            },
        })),
        cmd => Ok(effects.run(cmd)),
    }
}

/// Hand the terminal to the editor (ADR-18): leave the alternate screen, run it in the
/// foreground, then take the screen back, and the mouse when `mouse` says so, and redraw all
/// of it.
fn edit(terminal: &mut Term, file: &Path, line: u32, mouse: bool) -> Result<Option<Msg>, String> {
    let editor = ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(env::var_os)
        .map(|v| v.to_string_lossy().into_owned())
        .find(|v| !v.trim().is_empty())
        .unwrap_or_else(|| if cfg!(windows) { "notepad" } else { "vi" }.to_owned());
    let Some(argv) = editor_command(&editor, file, line) else {
        return Ok(None);
    };
    restore_terminal();
    let status = Command::new(program(&argv[0])).args(&argv[1..]).status();
    *terminal = take_back(mouse).map_err(|e| format!("terminal: {e}"))?;
    Ok(Some(match status {
        Ok(status) => Msg::EditorExited {
            status: status.code().unwrap_or(-1),
        },
        Err(e) => Msg::OpenFailed {
            target: editor,
            error: e.to_string(),
        },
    }))
}

/// Take the terminal again after handing it over: raw mode, a cleared alternate screen, the
/// mouse when `mouse` says so, and a new screen, whose blank last frame makes the next draw paint
/// every cell.
fn take_back(mouse: bool) -> io::Result<Term> {
    let terminal = take(mouse)?;
    execute!(io::stdout(), Clear(ClearType::All))?;
    Ok(terminal)
}

/// `C-z`: give the terminal back and stop with the rest of the process group, as the tty would
/// stop it outside raw mode, so a shell script that ran ada stops with it; on `fg`, take the
/// terminal again. A group that ignores `SIGTSTP` (no job control) doesn't stop: the screen comes
/// straight back.
#[cfg(unix)]
fn suspend(terminal: &mut Term, mouse: bool) -> io::Result<()> {
    restore_terminal();
    let _ = rustix::process::kill_current_process_group(rustix::process::Signal::TSTP);
    *terminal = take_back(mouse)?;
    Ok(())
}

#[cfg(not(unix))]
fn suspend(_: &mut Term, _: bool) -> io::Result<()> {
    Ok(())
}

/// The program a command line names. On Windows, a bare name is looked up on `%PATH%` with each
/// of `%PATHEXT%`'s extensions, as a shell does: `Command` looks only for `.exe`, and VS Code's
/// `code` is `code.cmd`.
#[cfg(windows)]
fn program(name: &OsStr) -> OsString {
    let path = Path::new(name);
    if path.extension().is_some() || path.components().count() != 1 {
        return name.to_owned();
    }
    let exts = env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
    env::var_os("PATH")
        .iter()
        .flat_map(env::split_paths)
        .flat_map(|dir| {
            exts.split(';')
                .filter(|ext| !ext.is_empty())
                .map(move |ext| {
                    let mut file = dir.join(name).into_os_string();
                    file.push(ext);
                    PathBuf::from(file)
                })
        })
        .find(|file| file.is_file())
        .map_or_else(|| name.to_owned(), PathBuf::into_os_string)
}

#[cfg(not(windows))]
fn program(name: &OsStr) -> OsString {
    name.to_owned()
}

/// What the main loop tells the input thread that waits for it ([`send`]).
#[derive(Clone, Copy, Debug)]
enum Reply {
    /// The terminal is ada's again.
    Back,
    /// Whether the save box opened.
    Opened(bool),
    /// Whether the theme list opened over the settings, and whether those are still open.
    Settings { list: bool, open: bool },
    /// What the picker has open.
    Picking(Picking),
}

/// Why no key can come any more, once none can: ada ends with it as its error.
type Lost = Arc<OnceLock<String>>;

/// Set `lost` and wake the main loop, which looks there after every message: `Quit` alone may only
/// close what is open.
fn lose(lost: &Lost, why: impl Display, tx: &Sender<Msg>) {
    let _ = lost.set(format!("terminal: {why}"));
    let _ = tx.send(Msg::Quit);
}

/// Read the terminal's events into messages: first, when images are on, its answer to the image
/// probe, by [`ask_terminal`] and until `deadline`; then crossterm's events. crossterm doesn't
/// listen for resizes until it reads, so one since the terminal had `size` is sent before. Where
/// they can't be read, `lost` says why, and ada ends.
fn spawn_input(
    tx: Sender<Msg>,
    keys: Bindings,
    resume: Receiver<Reply>,
    size: Size,
    images: Option<(images::Plan, Instant)>,
    lost: Lost,
) {
    thread::spawn(move || {
        let mut keymap = Keymap::new(keys);
        if let Some((plan, deadline)) = images
            && !ask_terminal(plan, deadline, &tx, &resume, &mut keymap)
        {
            return;
        }
        let now = terminal_size()
            .ok()
            .filter(|&n| n != size && n.w > 0 && n.h > 0);
        if let Some(size) = now
            && tx.send(Msg::Resize { size }).is_err()
        {
            return;
        }
        loop {
            let msg = match event::read() {
                Ok(Event::Key(key)) => keymap.map(key),
                Ok(Event::Mouse(mouse)) => keymap.mouse(mouse, Instant::now()),
                Ok(Event::Resize(w, h)) => Some(Msg::Resize {
                    size: Size { w, h },
                }),
                Ok(_) => None,
                Err(e) => return lose(&lost, e, &tx),
            };
            if let Some(msg) = msg
                && !send(msg, &tx, &resume, &mut keymap)
            {
                return;
            }
        }
    });
}

/// Read the terminal's answer to the probe's query, written before the first frame, and send what
/// it can show as `Graphics` (CS-2). It reads the tty itself, since crossterm would take the
/// replies for keys; plain keys typed meanwhile go on as they're read. False when the main loop is
/// gone.
fn ask_terminal(
    plan: images::Plan,
    deadline: Instant,
    tx: &Sender<Msg>,
    resume: &Receiver<Reply>,
    keymap: &mut Keymap,
) -> bool {
    let mut gone = false;
    let found = if plan.ask {
        let found = probe::read(deadline, |key| {
            gone = keymap
                .map(key)
                .is_some_and(|msg| !send(msg, tx, resume, keymap));
            !gone
        });
        crate::kitty::shm_query_done();
        found
    } else {
        Found::default()
    };
    if gone {
        return false;
    }
    let now = screen_size().unwrap_or((0, 0));
    let cells = Cells::new(now.0, now.1);
    let env = |name: &str| env::var(name).ok();
    let graphics = images::decide(plan, &found, env, cells, images::winsize_cell());
    tx.send(graphics.msg()).is_ok()
}

/// Send `msg` to the main loop. After `Edit`, `Suspend`, `SaveConfig`, a change in the settings and
/// the picker's messages it waits on `resume` for the main loop: until the editor quits or ada is
/// back in the foreground, to hear whether the save box opened, whether the theme list did, and
/// what the picker has open. False when the main loop is gone.
fn send(msg: Msg, tx: &Sender<Msg>, resume: &Receiver<Reply>, keymap: &mut Keymap) -> bool {
    // While the editor runs, the terminal's input is the editor's, and while ada is suspended,
    // the shell's.
    let save = msg == Msg::SaveConfig;
    let waits = save || msg.hands_over_terminal() || msg.may_list_themes() || msg.picks();
    if tx.send(msg).is_err() {
        return false;
    }
    if !waits {
        return true;
    }
    match resume.recv() {
        Ok(Reply::Back) => {}
        Ok(Reply::Opened(true)) => {}
        Ok(Reply::Opened(false)) => keymap.no_confirm(),
        Ok(Reply::Settings { list, open }) => keymap.settings_changed(list, open),
        Ok(Reply::Picking(open)) => keymap.picking(open),
        Err(_) => return false,
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Dir;

    #[test]
    fn moves_the_same_way_coalesce() {
        let rows = |n| Msg::Scroll {
            by: ScrollBy::Rows(n),
        };
        assert_eq!(coalesce(&rows(3), &rows(3)), Some(rows(6)));
        assert_eq!(coalesce(&rows(-3), &rows(-1)), Some(rows(-4)));
        // back and forth at an end isn't their sum: each clamps
        assert_eq!(coalesce(&rows(3), &rows(-3)), None);
        assert_eq!(coalesce(&rows(i32::MAX), &rows(3)), Some(rows(i32::MAX)));
        let page = Msg::Scroll {
            by: ScrollBy::Page(Dir::Next),
        };
        assert_eq!(coalesce(&page, &page), None);
        assert_eq!(coalesce(&rows(3), &page), None);
        assert_eq!(
            coalesce(&Msg::ScrollCodeX { by: 8 }, &Msg::ScrollCodeX { by: 8 }),
            Some(Msg::ScrollCodeX { by: 16 })
        );
        assert_eq!(
            coalesce(&Msg::OutlineMove { by: 1 }, &Msg::OutlineMove { by: 1 }),
            Some(Msg::OutlineMove { by: 2 })
        );
        assert_eq!(
            coalesce(&Msg::HelpScroll { by: -3 }, &Msg::HelpScroll { by: -3 }),
            Some(Msg::HelpScroll { by: -6 })
        );
        assert_eq!(coalesce(&Msg::Click { col: 1, row: 1 }, &rows(3)), None);
    }
}
