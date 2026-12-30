//! Handing things to the world outside ada (P7): the file to an editor (`e`, ADR-18), text to
//! the clipboard (`y`, OSC 52), and the file to a watcher that notices when it changes on disk
//! (live reload, ADR-26). Each is a command; what comes back is a message.

use std::path::Path;

use super::{Action, Cmd, CopyOn, LinkState, ScrollAnchor, State, nav, picker::size};
use crate::config::LiveReload;
use crate::doc::LinkKind;
use crate::filetype::FileType;
use crate::hexview;
use crate::images::ImageCache;
use crate::select::{copy_of, cut_copy};

impl State {
    /// Watch the current document's file, and the notes it transcludes (OBS-007), when live
    /// reload is on. Stdin has no file.
    pub(super) fn watch_cmd(&self) -> Option<Cmd> {
        let doc = self
            .doc
            .as_ref()
            .filter(|d| self.config.live_reload != LiveReload::Off || self.follows(d))?;
        Some(Cmd::Watch {
            path: doc.source.file()?.to_path_buf(),
            mtime: doc.mtime,
            embeds: doc.embeds.files(),
            followed: self.follows(doc),
        })
    }

    /// A watched file changed on disk: read the document again, or, with `notify` (FEAT-014), mark
    /// it until `r` does. The mark goes once each of its files is back at the time of the text on
    /// screen.
    pub(super) fn file_changed(&mut self, path: &Path, mtime: Option<u64>) -> Vec<Cmd> {
        // a followed file is read on from its end (FEAT-027)
        if let Some(cmds) = self.followed_changed(path) {
            return cmds;
        }
        let Some(doc) = self.doc.as_mut() else {
            return Vec::new();
        };
        // the file, or a note it transcludes (OBS-007): either reads the file again
        let changed = match doc.embeds.0.iter().find(|n| n.path == path) {
            _ if doc.source.file() == Some(path) => doc.mtime != mtime,
            Some(note) => note.mtime != mtime,
            None => return Vec::new(),
        };
        match self.config.live_reload {
            LiveReload::Auto if changed => self.reload(),
            LiveReload::Notify => {
                if changed && doc.changed.is_empty() {
                    let key = self.config.keys.keys(Action::Reload).first();
                    self.status = Some(match key {
                        Some(key) => format!("changed on disk: {key} reloads"),
                        None => "changed on disk".to_owned(),
                    });
                }
                doc.changed.retain(|p| p != path);
                if changed {
                    doc.changed.push(path.to_owned());
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    /// `e`: edit the file at the first source line on screen, or for a document made from another
    /// (ADR-53), the file it's from in the end, at the line it was made from.
    pub(super) fn edit(&mut self) -> Vec<Cmd> {
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        let (origin, made_from) = doc.source.origin();
        let Some(file) = origin.file() else {
            self.status = Some("stdin can't be edited".into());
            return Vec::new();
        };
        if doc.filetype == FileType::Image {
            self.status = Some("an image can't be edited".into());
            return Vec::new();
        }
        let on_screen = || match doc.is_view() {
            // its lines aren't its file's
            true => 1,
            false => ScrollAnchor::capture(&doc.layout, self.scroll).map_or(1, |a| a.line),
        };
        let line = made_from.unwrap_or_else(on_screen);
        vec![Cmd::SpawnEditor {
            file: file.to_path_buf(),
            line,
        }]
    }

    /// Back from the editor: the screen was handed over, so images are sent again, and the
    /// file is read again unless the editor failed.
    pub(super) fn editor_exited(&mut self, status: i32) -> Vec<Cmd> {
        // A terminal forgets the images it showed when the screen is cleared.
        self.images = ImageCache::default();
        if status != 0 {
            self.status = Some(format!("the editor exited with status {status}"));
            return self.visible_jobs();
        }
        self.reload()
    }

    /// `y`: the selection, which goes once copied when `copy_on` is `yank`; or else the focused
    /// link's target, a view's item as its bytes in hex (ACT-027), or else the first code block on
    /// screen; each cut to what terminals take, which the status line says (FEAT-041).
    pub(super) fn yank(&mut self) -> Vec<Cmd> {
        if let Some(cmds) = self.copy_selection() {
            if self.config.copy_on == CopyOn::Yank {
                self.clear_selection();
            }
            return cmds;
        }
        let Some(doc) = &self.doc else {
            return Vec::new();
        };
        if let Some(link) = self.visible_focus() {
            let Some(link_ref) = doc.doc.links.get(link as usize) else {
                return Vec::new();
            };
            if matches!(link_ref.kind, LinkKind::Footnote(_)) {
                self.status = Some("a footnote reference has no target to copy".into());
                return Vec::new();
            }
            if link_ref.kind == LinkKind::View {
                let item = hexview::item_of(&doc.doc, link);
                let hex = item.and_then(|item| Some((hexview::hex_of(&doc.doc, &item)?, item)));
                let Some((hex, item)) = hex else {
                    self.status = Some("nothing to copy: its bytes aren't shown".into());
                    return Vec::new();
                };
                let (mut hex, cut) = cut_copy(hex);
                let mut what = format!("copied {} as hex", nav::place_of(&item));
                if cut {
                    // after a whole byte
                    hex.truncate(hex.rfind(' ').unwrap_or(hex.len()));
                    what += &format!(", cut to {} bytes", hex.len().div_ceil(3));
                }
                self.status = Some(what);
                return vec![Cmd::Osc52(hex)];
            }
            let text = match doc.links.get(link as usize) {
                Some(LinkState::External(url)) => url.clone(),
                _ => link_ref.dest.to_string(),
            };
            let whole = text.len();
            let (text, cut) = cut_copy(text);
            self.status = Some(match cut {
                // one so long hides whatever is said after it
                true => format!(
                    "copied the link's target, {}, cut to {}",
                    size(whole),
                    size(text.len())
                ),
                false => format!("copied {text}"),
            });
            return vec![Cmd::Osc52(text)];
        }
        let blocks = doc.doc.code_blocks();
        let Some(code) = self
            .visible_code()
            .first()
            .and_then(|&b| blocks.get(b as usize))
        else {
            self.status =
                Some("nothing to copy: Tab focuses a link, or bring a code block on screen".into());
            return Vec::new();
        };
        let lines = code.lines().count();
        let what = code
            .lang
            .as_deref()
            .map_or_else(String::new, |l| format!("{l} "));
        let plural = if lines == 1 { "" } else { "s" };
        // a whole file's may be long: only what goes is copied
        let text = copy_of(&code.text);
        let cut = match text.len() < code.text.len() {
            true => format!(", cut to {}", size(text.len())),
            false => String::new(),
        };
        self.status = Some(format!(
            "copied the {what}code block, {lines} line{plural}{cut}"
        ));
        vec![Cmd::Osc52(text.to_owned())]
    }
}

#[cfg(test)]
mod tests {
    use crate::app::{Cmd, Computed, Config, Dir, Msg, ScrollBy, Size, State, only_load, update};
    use crate::config::LiveReload;
    use crate::select::MAX_COPY;
    use crate::theme::Theme;

    fn loaded(path: &str, text: &str) -> State {
        let mut state = State::new(Theme::builtin(), Config::default());
        update(
            &mut state,
            Msg::Init {
                size: Size { w: 80, h: 12 },
            },
        );
        update(
            &mut state,
            Msg::DocLoaded {
                path: path.into(),
                mtime: Some(5),
                text: text.into(),
                vault: crate::doc::Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        state
    }

    fn note() -> String {
        let mut md = String::from("# Note\n\nsee <https://example.com> and [b](b.md)\n\n");
        for i in 0..30 {
            md.push_str(&format!("line {i}\n\n"));
        }
        md.push_str("```rust\nfn main() {}\nfn other() {}\n```\n");
        md
    }

    /// A note transcluded (OBS-007): its links resolve from it, it's watched beside the note,
    /// and its change reads the note again.
    #[test]
    fn a_transcluded_note_is_resolved_from_and_watched() {
        use crate::doc::{Embeds, embed::Note};
        use crate::links::LocalTarget;

        let note = Note {
            from: "a.md".into(),
            target: LocalTarget::Wiki("other".into()),
            path: "notes/other.md".into(),
            mtime: Some(7),
            text: "# Other\n\n![[pic.png]] [b](b.md)\n".into(),
        };
        let embeds = Embeds(vec![note].into());
        let mut state = State::new(Theme::builtin(), Config::default());
        let loaded = |embeds: &Embeds| Msg::DocLoaded {
            path: "a.md".into(),
            mtime: Some(5),
            text: "# A\n\n![[other]]\n\n[b](b.md)\n".into(),
            vault: crate::doc::Vault::None,
            embeds: embeds.clone(),
            doc: Computed(None),
        };
        let cmds = update(&mut state, loaded(&embeds));
        let resolve = cmds.iter().find_map(|c| match c {
            Cmd::ResolveLinks { targets, .. } => Some(targets.clone()),
            _ => None,
        });
        assert_eq!(
            resolve.unwrap(),
            [
                // the embed's own link is the host's
                ("a.md".into(), LocalTarget::Wiki("other".into())),
                ("notes/other.md".into(), LocalTarget::Path("pic.png".into())),
                ("notes/other.md".into(), LocalTarget::Path("b.md".into())),
                ("a.md".into(), LocalTarget::Path("b.md".into())),
            ]
        );
        assert!(cmds.contains(&Cmd::Watch {
            path: "a.md".into(),
            mtime: Some(5),
            embeds: vec![("notes/other.md".into(), Some(7))],
            followed: false,
        }));
        // the note at the time it was read says nothing; a newer one reads the host again
        let changed = |mtime| Msg::FileChanged {
            path: "notes/other.md".into(),
            mtime: Some(mtime),
        };
        assert!(update(&mut state, changed(7)).is_empty());
        let cmds = update(&mut state, changed(8));
        assert_eq!(only_load(&cmds), Some("a.md"));
        // read again with the same text but a changed note, it's parsed again
        let before = state.generation;
        let mut newer = embeds.0.to_vec();
        newer[0].text = "# Other, edited\n".into();
        update(&mut state, loaded(&Embeds(newer.into())));
        assert!(state.generation > before);
        assert!(state.status.as_deref() == Some("reloaded"));
    }

    /// With `notify`, the mark stays while any of the files differs from what was read of it, and goes
    /// when none does.
    #[test]
    fn the_mark_is_for_each_of_a_notes_files() {
        use crate::doc::{Embeds, embed::Note};
        use crate::links::LocalTarget;

        let config = Config {
            live_reload: LiveReload::Notify,
            ..Config::default()
        };
        let mut state = State::new(Theme::builtin(), config);
        let note = |name: &str| Note {
            from: "a.md".into(),
            target: LocalTarget::Wiki(name.into()),
            path: format!("{name}.md").into(),
            mtime: Some(7),
            text: "words\n".into(),
        };
        update(
            &mut state,
            Msg::DocLoaded {
                path: "a.md".into(),
                mtime: Some(5),
                text: "![[b]]\n\n![[c]]\n".into(),
                vault: crate::doc::Vault::None,
                embeds: Embeds(vec![note("b"), note("c")].into()),
                doc: Computed(None),
            },
        );
        let mut marked = |path: &str, mtime| {
            let mtime = Some(mtime);
            let path = path.into();
            assert!(update(&mut state, Msg::FileChanged { path, mtime }).is_empty());
            !state.doc.as_ref().unwrap().changed.is_empty()
        };
        assert!(marked("b.md", 8));
        assert!(!marked("b.md", 7), "back to what was read");
        assert!(marked("b.md", 8) && marked("a.md", 6));
        assert!(marked("a.md", 5), "the other is still changed");
        assert!(marked("c.md", 9) && marked("b.md", 7) && !marked("c.md", 7));
    }

    #[test]
    fn loads_watch_the_file() {
        let mut state = State::new(Theme::builtin(), Config::default());
        let cmds = update(
            &mut state,
            Msg::DocLoaded {
                path: "a.md".into(),
                mtime: Some(5),
                text: "# a\n".into(),
                vault: crate::doc::Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        assert!(cmds.contains(&Cmd::Watch {
            path: "a.md".into(),
            mtime: Some(5),
            embeds: Vec::new(),
            followed: false,
        }));

        for (live_reload, watched) in [(LiveReload::Notify, true), (LiveReload::Off, false)] {
            let config = Config {
                live_reload,
                ..Config::default()
            };
            let mut state = State::new(Theme::builtin(), config);
            let cmds = update(
                &mut state,
                Msg::DocLoaded {
                    path: "a.md".into(),
                    mtime: Some(5),
                    text: "# a\n".into(),
                    vault: crate::doc::Vault::None,
                    embeds: Default::default(),
                    doc: Computed(None),
                },
            );
            let watch = cmds.iter().any(|c| matches!(c, Cmd::Watch { .. }));
            assert_eq!(watch, watched, "{live_reload:?}");
        }
    }

    #[test]
    fn a_changed_file_reloads() {
        let mut state = loaded("a.md", &note());
        let changed = |mtime| Msg::FileChanged {
            path: "a.md".into(),
            mtime,
        };
        assert!(update(&mut state, changed(Some(5))).is_empty(), "the same");
        let other = Msg::FileChanged {
            path: "b.md".into(),
            mtime: Some(9),
        };
        assert!(update(&mut state, other).is_empty(), "not the current file");
        assert_eq!(
            only_load(&update(&mut state, changed(Some(9)))),
            Some("a.md")
        );
    }

    /// FEAT-014: with `notify`, a change marks the file and loads nothing until `r`; a change
    /// back to the time on screen takes the mark away, and so does reading the file again.
    #[test]
    fn a_changed_file_is_marked_until_r_with_notify() {
        let mut state = State::new(
            Theme::builtin(),
            Config {
                live_reload: LiveReload::Notify,
                ..Config::default()
            },
        );
        update(
            &mut state,
            Msg::Init {
                size: Size { w: 80, h: 12 },
            },
        );
        let loaded = |mtime, text: &str| Msg::DocLoaded {
            path: "a.md".into(),
            mtime: Some(mtime),
            text: text.into(),
            vault: crate::doc::Vault::None,
            embeds: Default::default(),
            doc: Computed(None),
        };
        update(&mut state, loaded(5, &note()));
        let changed = |mtime| Msg::FileChanged {
            path: "a.md".into(),
            mtime: Some(mtime),
        };
        let marked = |state: &State| !state.doc.as_ref().unwrap().changed.is_empty();

        assert!(update(&mut state, changed(9)).is_empty(), "no load");
        assert!(marked(&state));
        assert_eq!(state.status.as_deref(), Some("changed on disk: r reloads"));
        // a key clears the message; the mark stays, and a second change says nothing new
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(1),
            },
        );
        assert!(update(&mut state, changed(10)).is_empty());
        assert!(marked(&state) && state.status.is_none());
        let other = Msg::FileChanged {
            path: "b.md".into(),
            mtime: Some(5),
        };
        update(&mut state, other);
        assert!(marked(&state), "not the current file");

        assert!(update(&mut state, changed(5)).is_empty());
        assert!(!marked(&state), "back to the text on screen");

        // `r` reads it again, the same text or a new one
        update(&mut state, changed(11));
        assert_eq!(only_load(&update(&mut state, Msg::Reload)), Some("a.md"));
        update(&mut state, loaded(11, &note()));
        assert!(!marked(&state), "the same text");
        update(&mut state, changed(12));
        assert_eq!(only_load(&update(&mut state, Msg::Reload)), Some("a.md"));
        update(&mut state, loaded(12, "# a new note\n"));
        assert!(!marked(&state), "a new text");
        assert_eq!(state.status.as_deref(), Some("reloaded"));
    }

    #[test]
    fn edit_at_the_top_line_and_reload_after() {
        let mut state = loaded("a.md", &note());
        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Rows(6),
            },
        );
        let cmds = update(&mut state, Msg::Edit);
        let [Cmd::SpawnEditor { file, line }] = cmds.as_slice() else {
            panic!("{cmds:?}");
        };
        assert_eq!(file.to_str(), Some("a.md"));
        assert_eq!(*line, 7, "the first source line on screen");

        assert_eq!(
            only_load(&update(&mut state, Msg::EditorExited { status: 0 })),
            Some("a.md")
        );
        // the reload is still on its way; a failed editor doesn't start another
        update(
            &mut state,
            Msg::DocLoaded {
                path: "a.md".into(),
                mtime: Some(6),
                text: note().into(),
                vault: crate::doc::Vault::None,
                embeds: Default::default(),
                doc: Computed(None),
            },
        );
        let cmds = update(&mut state, Msg::EditorExited { status: 1 });
        assert!(!cmds.iter().any(|c| matches!(c, Cmd::LoadDoc { .. })));
        assert_eq!(
            state.status.as_deref(),
            Some("the editor exited with status 1")
        );

        let mut stdin = loaded("-", "# piped\n");
        assert!(update(&mut stdin, Msg::Edit).is_empty());
        assert_eq!(stdin.status.as_deref(), Some("stdin can't be edited"));
    }

    #[test]
    fn yank_the_link_or_the_code() {
        let mut state = loaded("a.md", &note());
        assert!(update(&mut state, Msg::Yank).is_empty());
        assert!(
            state
                .status
                .as_deref()
                .unwrap()
                .starts_with("nothing to copy")
        );

        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        assert_eq!(
            update(&mut state, Msg::Yank),
            [Cmd::Osc52("https://example.com".into())]
        );
        update(&mut state, Msg::FocusLink { dir: Dir::Next });
        assert_eq!(update(&mut state, Msg::Yank), [Cmd::Osc52("b.md".into())]);

        update(
            &mut state,
            Msg::Scroll {
                by: ScrollBy::Bottom,
            },
        );
        assert_eq!(
            update(&mut state, Msg::Yank),
            [Cmd::Osc52("fn main() {}\nfn other() {}\n".into())]
        );
        assert_eq!(
            state.status.as_deref(),
            Some("copied the rust code block, 2 lines")
        );
    }

    /// FEAT-041: a code block and a link's target are cut as every copy is, and said to be.
    #[test]
    fn a_long_yank_is_cut() {
        let yanked = |text: &str, link: bool| {
            let mut state = loaded("a.md", text);
            if link {
                update(&mut state, Msg::FocusLink { dir: Dir::Next });
            }
            match &update(&mut state, Msg::Yank)[..] {
                [Cmd::Osc52(text)] => (text.clone(), state.status.take().unwrap()),
                cmds => panic!("{cmds:?}"),
            }
        };
        let code = "a line of 25 characters ✓\n".repeat(4000);
        let (text, status) = yanked(&format!("```text\n{code}```\n"), false);
        assert!(code.starts_with(&text) && text.len() > MAX_COPY - 4 && text.len() <= MAX_COPY);
        assert_eq!(
            status,
            "copied the text code block, 4000 lines, cut to 74 KB"
        );

        let url = format!("https://example.com/{}", "a".repeat(100 << 10));
        let (text, status) = yanked(&format!("[a link]({url})\n"), true);
        assert_eq!(text, url[..MAX_COPY]);
        assert_eq!(status, "copied the link's target, 101 KB, cut to 74 KB");
    }
}
