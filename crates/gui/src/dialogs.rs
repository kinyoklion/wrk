//! The core's modals, drawn as crabcalc popovers over a scrim, plus the
//! window's own settings popover and the launch-time hook offer.
//!
//! A modal's state and keys belong to the core (`app.modal`); typing goes
//! through the TUI's modal handler unchanged. Clicks here either set the same
//! state a key would (the selected row, the focused field) or press the key
//! the TUI's legend names (`y`, `n`, Enter, Esc).

use crate::scroll::EvenScroll;
use std::cell::Cell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use crossterm::event::{KeyCode, KeyModifiers};
use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, FontWeight, Hsla, MouseButton, MouseDownEvent,
    PathPromptOptions, Pixels, SharedString, Stateful, div, prelude::*, px, relative, svg,
};
use wrk::prs::PrUrgency;
use wrk::ui::ModalState;
use wrk::ui::input::TextInput;
use wrk::ui::modal::AddField;
use wrk_plugin::proto::{FieldKind, PrState};

use crate::chrome::{
    keycap, popover_shadow, primary_button, segmented, slider, text_button, urgency_ink,
};
use crate::config::{OptionAsAlt, Shortcuts};
use crate::scroll::Source;
use crate::text_field::{cursor_at, text_row};
use crate::theme::{Appearance, Glass, Panel, Preset, Theme};
use crate::workspace::{HEADER_HEIGHT, Workspace};

type Probe = Rc<Cell<Option<Bounds<Pixels>>>>;

thread_local! {
    /// Where each settings slider was laid out, for mapping the pointer.
    static SLIDERS: std::cell::RefCell<HashMap<String, Probe>> =
        Default::default();
}

fn slider_probe(key: &str) -> Probe {
    SLIDERS.with(|s| s.borrow_mut().entry(key.to_string()).or_default().clone())
}

/// The popover frame: a centred card over a scrim. Clicking the scrim
/// presses Esc, which every core modal treats as cancel.
fn dialog(
    theme: &Theme,
    width: f32,
    title: impl Into<SharedString>,
    body: Vec<AnyElement>,
    footer: Option<AnyElement>,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .pt(px(HEADER_HEIGHT + 40.0))
        .child(
            div()
                .id("modal-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .bg(theme.scrim)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    this.send_key(KeyCode::Esc, KeyModifiers::NONE, cx);
                })),
        )
        .child(
            div()
                .id("modal")
                .occlude()
                .w(px(width))
                .max_w(relative(0.92))
                .max_h(relative(0.8))
                .flex()
                .flex_col()
                .rounded(px(14.0))
                .bg(theme.panel(Panel::Dialogs))
                .border_1()
                .border_color(theme.popover_edge)
                .shadow(popover_shadow(theme))
                .text_size(px(14.0))
                .child(
                    div()
                        .px(px(18.0))
                        .pt(px(16.0))
                        .pb(px(8.0))
                        .text_size(px(16.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.into()),
                )
                .child(
                    div()
                        .id("modal-body")
                        .flex()
                        .flex_col()
                        .gap(px(10.0))
                        .px(px(18.0))
                        .pb(px(14.0))
                        .min_h_0()
                        .even_scroll_y("modal-body")
                        .children(body),
                )
                .when_some(footer, |card, footer| {
                    card.child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(6.0))
                            .px(px(14.0))
                            .py(px(10.0))
                            .border_t_1()
                            .border_color(theme.edge)
                            .child(footer),
                    )
                }),
        )
        .into_any_element()
}

/// Buttons that press keys: (label, key, primary).
fn key_buttons(
    buttons: &[(&str, KeyCode, bool)],
    theme: &Theme,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    div()
        .flex()
        .flex_row()
        .gap(px(6.0))
        .children(
            buttons
                .iter()
                .enumerate()
                .map(|(i, &(label, code, primary))| {
                    let button = if primary {
                        primary_button(("modal-button", i), label.to_string(), theme)
                    } else {
                        text_button(("modal-button", i), label.to_string(), theme)
                    };
                    button.on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.send_key(code, KeyModifiers::NONE, cx);
                    }))
                }),
        )
        .into_any_element()
}

/// A labelled field box around `content`.
fn field_box(
    id: impl Into<gpui::ElementId>,
    label: &str,
    content: AnyElement,
    focused: bool,
    theme: &Theme,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .gap(px(4.0))
        .cursor_text()
        .child(
            div()
                .text_size(px(12.5))
                .text_color(theme.text_muted)
                .child(label.to_string()),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .min_h(px(32.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(theme.track)
                .border_1()
                .border_color(if focused {
                    theme.edge_focus
                } else {
                    theme.edge
                })
                .overflow_hidden()
                .text_size(px(FIELD_TEXT))
                .child(content),
        )
}

/// A labelled field showing a plain `value` (a selector's choice).
fn value_field(
    id: impl Into<gpui::ElementId>,
    label: &str,
    value: &str,
    focused: bool,
    theme: &Theme,
) -> Stateful<Div> {
    field_box(
        id,
        label,
        div()
            .whitespace_nowrap()
            .child(value.to_string())
            .into_any_element(),
        focused,
        theme,
    )
}

/// The text size of a dialog's field.
const FIELD_TEXT: f32 = 14.0;

/// A dialog's text field, which one it is. A click on it focuses it and puts
/// its cursor under the pointer (`Workspace::text_field`).
#[derive(Clone, Copy)]
enum TextField {
    AddPath,
    AddName,
    MarkdownPath,
    SendPaths,
    TabName,
    PickerQuery,
    PrQuery,
    ReceivedQuery,
    InboxQuery,
    InboxReply,
    Form(usize),
}

impl TextField {
    /// Its key for `text_field`'s layout records.
    fn key(self) -> String {
        match self {
            TextField::AddPath => "add-path".into(),
            TextField::AddName => "add-name".into(),
            TextField::MarkdownPath => "md-path".into(),
            TextField::SendPaths => "send-paths".into(),
            TextField::TabName => "tab-name".into(),
            TextField::PickerQuery => "url-filter".into(),
            TextField::PrQuery => "pr-filter".into(),
            TextField::ReceivedQuery => "received-filter".into(),
            TextField::InboxQuery => "inbox-filter".into(),
            TextField::InboxReply => "inbox-reply".into(),
            TextField::Form(i) => format!("form-field-{i}"),
        }
    }

    /// Its input in the open `modal`, and whether it has the keyboard.
    fn input(self, modal: &mut ModalState) -> Option<(&mut TextInput, bool)> {
        Some(match (self, modal) {
            (TextField::AddPath, ModalState::Add(m)) => {
                (&mut m.path_input, m.focus == AddField::Path)
            }
            (TextField::AddName, ModalState::Add(m)) => {
                (&mut m.name_input, m.focus == AddField::Name)
            }
            (TextField::MarkdownPath, ModalState::OpenMarkdown(m)) => (&mut m.path_input, true),
            (TextField::SendPaths, ModalState::SendFiles(m)) => (&mut m.path_input, true),
            (TextField::TabName, ModalState::ClaudeTabPicker(m)) => {
                (&mut m.tab_name, m.name_focused)
            }
            (TextField::PickerQuery, ModalState::UrlPicker(m) | ModalState::WidgetPicker(m)) => {
                (&mut m.query, true)
            }
            (TextField::PrQuery, ModalState::PullRequests(m)) => (&mut m.query, m.filtering),
            (TextField::ReceivedQuery, ModalState::ReceivedFiles(m)) => (&mut m.query, m.filtering),
            (TextField::InboxQuery, ModalState::Inbox(m)) => (&mut m.query, m.filtering),
            (TextField::InboxReply, ModalState::Inbox(m)) => (m.replying.as_mut()?, true),
            (TextField::Form(i), ModalState::PluginForm(m)) => {
                let focused = m.focus == i && !m.submitting;
                (m.values.get_mut(i)?, focused)
            }
            _ => return None,
        })
    }

    /// Give it the keyboard.
    fn focus(self, modal: &mut ModalState) {
        match (self, modal) {
            (TextField::AddPath, ModalState::Add(m)) => m.focus = AddField::Path,
            (TextField::AddName, ModalState::Add(m)) => m.focus = AddField::Name,
            (TextField::TabName, ModalState::ClaudeTabPicker(m)) => m.name_focused = true,
            (TextField::PrQuery, ModalState::PullRequests(m)) => m.filtering = true,
            (TextField::ReceivedQuery, ModalState::ReceivedFiles(m)) => m.filtering = true,
            (TextField::InboxQuery, ModalState::Inbox(m)) if m.replying.is_none() => {
                m.filtering = true
            }
            (TextField::Form(i), ModalState::PluginForm(m)) if !m.submitting => m.focus = i,
            _ => {}
        }
    }
}

fn note(text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    div()
        .text_size(px(13.0))
        .line_height(relative(1.45))
        .text_color(color)
        .child(text.into())
        .into_any_element()
}

/// A row in a picker list.
fn list_row(id: impl Into<gpui::ElementId>, selected: bool, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .min_h(px(30.0))
        .px(px(10.0))
        .rounded(px(7.0))
        .cursor_pointer()
        .when(selected, |r| r.bg(theme.selected))
        .when(!selected, |r| r.hover(|s| s.bg(theme.hover)))
}

fn ago(secs: u64) -> String {
    match secs {
        s if s < 60 => "just now".into(),
        s if s < 3600 => format!("{}m ago", s / 60),
        s if s < 86_400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86_400),
    }
}

impl Workspace {
    /// A dialog's labelled text field: clicking it gives it the keyboard and
    /// puts its cursor under the pointer.
    #[allow(clippy::too_many_arguments)]
    fn text_field(
        &self,
        which: TextField,
        label: &str,
        input: &TextInput,
        placeholder: Option<&str>,
        focused: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let key = which.key();
        field_box(
            SharedString::from(key.clone()),
            label,
            text_row(&key, input, placeholder, focused, theme).into_any_element(),
            focused,
            theme,
        )
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e: &MouseDownEvent, window, cx| {
                if let Some(modal) = this.app.modal.as_mut() {
                    if let Some((input, focused)) = which.input(modal)
                        && let Some(at) =
                            cursor_at(&key, input, focused, FIELD_TEXT, e.position.x, window)
                    {
                        input.set_cursor(at);
                    }
                    which.focus(modal);
                }
                cx.notify();
            }),
        )
    }

    /// Pick the add-project dialog's directory in the platform's folder
    /// chooser: the native open panel on macOS, the desktop portal's on
    /// Linux. The choice fills the Directory field (Enter still adds), and a
    /// chooser that can't open (no portal) says so in the dialog.
    /// The panel isn't modal to the window, so a second click while one is
    /// up is ignored rather than stacking another.
    pub fn browse_for_project_dir(&mut self, cx: &mut Context<Self>) {
        if self.browsing {
            return;
        }
        self.browsing = true;
        cx.notify();
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose".into()),
        });
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            let _ = this.update(cx, |this, cx| {
                this.browsing = false;
                let Some(ModalState::Add(m)) = this.app.modal.as_mut() else {
                    return; // the dialog closed while the chooser was up
                };
                match picked {
                    Ok(Ok(Some(paths))) => {
                        if let Some(dir) = paths.first() {
                            let home = std::env::var_os("HOME").map(PathBuf::from);
                            m.choose_dir(dir, home.as_deref());
                            m.focus = AddField::Path;
                        }
                    }
                    Ok(Ok(None)) | Err(_) => {} // cancelled
                    Ok(Err(e)) => m.error = Some(format!("Couldn't open a folder chooser: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn render_modal(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let modal = self.app.modal.as_ref()?;
        Some(match modal {
            ModalState::Add(m) => {
                let mut body = vec![
                    div()
                        .flex()
                        .flex_row()
                        .items_end()
                        .gap(px(6.0))
                        .child(
                            self.text_field(
                                TextField::AddPath,
                                "Directory",
                                &m.path_input,
                                Some("~/projects/…"),
                                m.focus == AddField::Path,
                                theme,
                                cx,
                            )
                            .flex_1()
                            .min_w_0(),
                        )
                        .child(
                            text_button("add-browse", "Browse…", theme)
                                .flex()
                                .flex_row()
                                .items_center()
                                .gap(px(6.0))
                                .children(
                                    crate::shortcuts::Command::BrowseFolder
                                        .label(self.config.shortcuts)
                                        .map(|keys| keycap(keys, theme)),
                                )
                                .mb(px(4.0))
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.browse_for_project_dir(cx);
                                })),
                        )
                        .into_any_element(),
                    self.text_field(
                        TextField::AddName,
                        "Name",
                        &m.name_input,
                        Some("the directory's name"),
                        m.focus == AddField::Name,
                        theme,
                        cx,
                    )
                    .into_any_element(),
                ];
                if m.show_provider() {
                    let provider = m.selected_provider().unwrap_or_else(|| "local".into());
                    body.push(
                        value_field(
                            "add-provider",
                            "Sessions run",
                            &format!("‹ {provider} ›"),
                            m.focus == AddField::Provider,
                            theme,
                        )
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if let Some(ModalState::Add(m)) = this.app.modal.as_mut() {
                                if m.focus == AddField::Provider {
                                    m.cycle_provider(1);
                                }
                                m.focus = AddField::Provider;
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                    );
                }
                body.push(note("Tab moves between fields.", theme.text_faint));
                if self.browsing {
                    // The panel floats on its own and can sit behind the
                    // window, where another click on Browse… would seem dead.
                    body.push(note(
                        "A folder chooser is open; it may be behind this window.",
                        theme.text_muted,
                    ));
                }
                if let Some(e) = &m.error {
                    body.push(note(e.clone(), theme.ink.red));
                }
                let creating = m.create_dir.is_some();
                if let Some(dir) = &m.create_dir {
                    body.push(note(
                        format!("{} doesn't exist yet. Create it?", dir.display()),
                        theme.text,
                    ));
                }
                dialog(
                    theme,
                    460.0,
                    "Add a project",
                    body,
                    Some(key_buttons(
                        &[
                            (
                                if creating { "Back" } else { "Cancel" },
                                KeyCode::Esc,
                                false,
                            ),
                            (
                                if creating { "Create folder" } else { "Add" },
                                KeyCode::Enter,
                                true,
                            ),
                        ],
                        theme,
                        cx,
                    )),
                    cx,
                )
            }
            ModalState::OpenMarkdown(m) => {
                let mut body = vec![
                    self.text_field(
                        TextField::MarkdownPath,
                        "File",
                        &m.path_input,
                        Some("README.md, relative to the project"),
                        true,
                        theme,
                        cx,
                    )
                    .into_any_element(),
                    note(
                        "You can also drop a markdown file on the window.",
                        theme.text_faint,
                    ),
                ];
                if let Some(e) = &m.error {
                    body.push(note(e.clone(), theme.ink.red));
                }
                dialog(
                    theme,
                    460.0,
                    "Open a document",
                    body,
                    Some(key_buttons(
                        &[
                            ("Cancel", KeyCode::Esc, false),
                            ("Open", KeyCode::Enter, true),
                        ],
                        theme,
                        cx,
                    )),
                    cx,
                )
            }
            ModalState::SendFiles(m) => {
                let mut body = vec![
                    self.text_field(
                        TextField::SendPaths,
                        "Files",
                        &m.path_input,
                        Some("paths, relative to the project; or drop files here"),
                        true,
                        theme,
                        cx,
                    )
                    .into_any_element(),
                ];
                if let Some(e) = &m.error {
                    body.push(note(e.clone(), theme.ink.red));
                }
                dialog(
                    theme,
                    520.0,
                    "Send files to the session",
                    body,
                    Some(key_buttons(
                        &[
                            ("Cancel", KeyCode::Esc, false),
                            ("Send", KeyCode::Enter, true),
                        ],
                        theme,
                        cx,
                    )),
                    cx,
                )
            }
            ModalState::ConfirmDelete(m) => dialog(
                theme,
                420.0,
                format!("Remove {}?", m.project_name),
                vec![note(
                    "It leaves wrk's list. Its directory and agent sessions stay on disk.",
                    theme.text_muted,
                )],
                Some(key_buttons(
                    &[
                        ("Cancel", KeyCode::Char('n'), false),
                        ("Remove", KeyCode::Char('y'), true),
                    ],
                    theme,
                    cx,
                )),
                cx,
            ),
            ModalState::ConfirmUnload(m) => dialog(
                theme,
                420.0,
                format!("Unload {}?", m.project_name),
                vec![note(
                    "Its agents and shell are stopped. Opening it again resumes the same sessions.",
                    theme.text_muted,
                )],
                Some(key_buttons(
                    &[
                        ("Cancel", KeyCode::Char('n'), false),
                        ("Unload", KeyCode::Char('y'), true),
                    ],
                    theme,
                    cx,
                )),
                cx,
            ),
            ModalState::ConfirmQuit(_) => dialog(
                theme,
                380.0,
                "Quit wrk?",
                vec![note(
                    "Every agent and shell this window runs is stopped. Sessions resume next time.",
                    theme.text_muted,
                )],
                Some(key_buttons(
                    &[
                        ("Cancel", KeyCode::Char('n'), false),
                        ("Quit", KeyCode::Char('y'), true),
                    ],
                    theme,
                    cx,
                )),
                cx,
            ),
            ModalState::ClaudeTabPicker(m) => self.render_tab_picker(m, theme, cx),
            ModalState::UrlPicker(m) | ModalState::WidgetPicker(m) => {
                let title = if matches!(modal, ModalState::WidgetPicker(_)) {
                    "Widgets"
                } else {
                    "Open a link"
                };
                let mut body = vec![
                    self.text_field(
                        TextField::PickerQuery,
                        "Filter",
                        &m.query,
                        Some("type to filter"),
                        true,
                        theme,
                        cx,
                    )
                    .into_any_element(),
                ];
                for (row, &i) in m.filtered.iter().enumerate() {
                    let selected = row == m.selected;
                    body.push(
                        list_row(("url", row), selected, theme)
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(13.5))
                                    .child(m.all[i].clone()),
                            )
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                                    match this.app.modal.as_mut() {
                                        Some(ModalState::UrlPicker(m))
                                        | Some(ModalState::WidgetPicker(m)) => m.selected = row,
                                        _ => {}
                                    }
                                    if e.click_count >= 2 {
                                        this.send_key(KeyCode::Enter, KeyModifiers::NONE, cx);
                                    }
                                    cx.notify();
                                }),
                            )
                            .into_any_element(),
                    );
                }
                if m.filtered.is_empty() {
                    body.push(note("Nothing matches.", theme.text_muted));
                }
                dialog(
                    theme,
                    560.0,
                    title,
                    body,
                    Some(key_buttons(
                        &[
                            ("Cancel", KeyCode::Esc, false),
                            ("Open", KeyCode::Enter, true),
                        ],
                        theme,
                        cx,
                    )),
                    cx,
                )
            }
            ModalState::PluginForm(m) => {
                let title = m
                    .form
                    .as_ref()
                    .map(|f| f.title.clone())
                    .unwrap_or_else(|| m.heading.clone());
                let mut body = Vec::new();
                match &m.form {
                    None => body.push(note(format!("Asking {}…", m.heading), theme.text_muted)),
                    Some(form) => {
                        if let Some(d) = &form.description {
                            body.push(note(d.clone(), theme.text_muted));
                        }
                        for i in m.visible() {
                            let f = &form.fields[i];
                            let focused = i == m.focus;
                            let Some(value) = m.values.get(i) else {
                                continue;
                            };
                            let label = if f.required {
                                format!("{} *", f.label)
                            } else {
                                f.label.clone()
                            };
                            let element = if f.kind == FieldKind::Select {
                                let shown = f
                                    .options
                                    .iter()
                                    .find(|o| o.value == value.as_str())
                                    .map(|o| {
                                        if o.label.is_empty() {
                                            o.value.clone()
                                        } else {
                                            o.label.clone()
                                        }
                                    })
                                    .unwrap_or_else(|| value.to_string());
                                value_field(
                                    ("form-field", i),
                                    &label,
                                    &format!("‹ {shown} ›"),
                                    false,
                                    theme,
                                )
                                .when(focused, |d| {
                                    d.child(note("←/→ or click to change", theme.text_faint))
                                })
                                .on_click(cx.listener(
                                    move |this, _: &ClickEvent, _, cx| {
                                        if let Some(ModalState::PluginForm(m)) =
                                            this.app.modal.as_mut()
                                        {
                                            if m.focus == i {
                                                m.cycle(1);
                                            }
                                            m.focus = i;
                                        }
                                        cx.notify();
                                    },
                                ))
                            } else {
                                self.text_field(
                                    TextField::Form(i),
                                    &label,
                                    value,
                                    f.placeholder.as_deref(),
                                    focused && !m.submitting,
                                    theme,
                                    cx,
                                )
                            };
                            body.push(element.into_any_element());
                            if focused && let Some(help) = &f.help {
                                body.push(note(help.clone(), theme.text_faint));
                            }
                        }
                    }
                }
                if m.submitting {
                    body.push(note("Working…", theme.ink.amber));
                }
                if let Some(e) = &m.error {
                    body.push(note(e.clone(), theme.ink.red));
                }
                let submit: String = match m.form.as_ref().and_then(|f| f.submit.clone()) {
                    Some(s) => s,
                    None => match m.purpose {
                        wrk::plugin::FormFor::Create => "Create".into(),
                        _ => "Remove".into(),
                    },
                };
                dialog(
                    theme,
                    500.0,
                    title,
                    body,
                    Some(key_buttons(
                        &[
                            ("Cancel", KeyCode::Esc, false),
                            (submit.as_str(), KeyCode::Enter, true),
                        ],
                        theme,
                        cx,
                    )),
                    cx,
                )
            }
            ModalState::Prompt(p) => {
                let mut body = Vec::new();
                if let Some(source) = &p.source {
                    body.push(note(format!("from {source}"), theme.text_faint));
                }
                for line in &p.lines {
                    body.push(note(line.clone(), theme.text_muted));
                }
                let accept = capitalize(&p.accept);
                let decline = capitalize(&p.decline);
                dialog(
                    theme,
                    480.0,
                    p.title.clone(),
                    body,
                    Some(key_buttons(
                        &[
                            (decline.as_str(), KeyCode::Char('n'), false),
                            (accept.as_str(), KeyCode::Char('y'), true),
                        ],
                        theme,
                        cx,
                    )),
                    cx,
                )
            }
            ModalState::PullRequests(m) => self.render_pr_list(m, theme, cx),
            ModalState::ReceivedFiles(m) => self.render_received_list(m, theme, cx),
            ModalState::Inbox(m) => self.render_inbox(m, theme, cx),
            ModalState::Plugins(m) => self.render_plugin_list(m, theme, cx),
            ModalState::ContextMenu(m) => self.render_context_menu(m, theme, cx),
        })
    }

    fn render_tab_picker(
        &self,
        m: &wrk::ui::modal::ClaudeTabPickerModal,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = Vec::new();
        if m.show_harness() {
            body.push(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(theme.text_muted)
                            .child("Agent"),
                    )
                    .children(m.harnesses.iter().map(|h| {
                        let on = *h == m.harness;
                        let h = *h;
                        div()
                            .id(SharedString::from(format!("harness-{}", h.id())))
                            .px(px(10.0))
                            .py(px(3.0))
                            .rounded(px(7.0))
                            .text_size(px(13.0))
                            .cursor_pointer()
                            .when(on, |d| d.bg(theme.selected).font_weight(FontWeight::MEDIUM))
                            .when(!on, |d| {
                                d.text_color(theme.text_muted).hover(|s| s.bg(theme.hover))
                            })
                            .child(capitalize(h.id()))
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(ModalState::ClaudeTabPicker(m)) =
                                    this.app.modal.as_mut()
                                {
                                    for _ in 0..m.harnesses.len() {
                                        if m.harness == h {
                                            break;
                                        }
                                        m.cycle_harness(1);
                                    }
                                }
                                cx.notify();
                            }))
                    }))
                    .into_any_element(),
            );
        }
        let now = std::time::SystemTime::now();
        for (i, s) in m.sessions.iter().enumerate() {
            let selected = i == m.selected_idx && !m.name_focused;
            let (label, detail) = match s {
                None => ("New session".to_string(), None),
                Some(d) => (
                    d.name
                        .clone()
                        .unwrap_or_else(|| d.session_id.chars().take(8).collect()),
                    Some(ago(now
                        .duration_since(d.modified)
                        .map(|d| d.as_secs())
                        .unwrap_or(0))),
                ),
            };
            body.push(
                list_row(("session", i), selected, theme)
                    .child(
                        svg()
                            .path(if s.is_none() {
                                "icons/plus.svg"
                            } else {
                                "icons/terminal.svg"
                            })
                            .size(px(15.0))
                            .text_color(theme.text_muted),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(label),
                    )
                    .when_some(detail, |r, d| {
                        r.child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.text_faint)
                                .child(d),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if let Some(ModalState::ClaudeTabPicker(m)) = this.app.modal.as_mut() {
                                m.name_focused = false;
                                while m.selected_idx < i {
                                    m.select_next();
                                }
                                while m.selected_idx > i {
                                    m.select_prev();
                                }
                            }
                            if e.click_count >= 2 {
                                this.send_key(KeyCode::Enter, KeyModifiers::NONE, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        if let Some(n) = m.notice() {
            body.push(note(n.to_string(), theme.text_muted));
        }
        body.push(
            self.text_field(
                TextField::TabName,
                "Tab name",
                &m.tab_name,
                Some(&m.suggested_name()),
                m.name_focused,
                theme,
                cx,
            )
            .into_any_element(),
        );
        let title = match m.plugin_label() {
            Some(p) => format!("New tab · {p}"),
            None => "New tab".to_string(),
        };
        dialog(
            theme,
            480.0,
            title,
            body,
            Some(key_buttons(
                &[
                    ("Cancel", KeyCode::Esc, false),
                    ("Open", KeyCode::Enter, true),
                ],
                theme,
                cx,
            )),
            cx,
        )
    }

    fn render_pr_list(
        &self,
        m: &wrk::ui::prs::PrListModal,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = Vec::new();
        if m.filtering || !m.query.is_empty() {
            body.push(
                self.text_field(
                    TextField::PrQuery,
                    "Filter",
                    &m.query,
                    Some("repo, title, project…"),
                    m.filtering,
                    theme,
                    cx,
                )
                .into_any_element(),
            );
        }
        let visible = m.visible();
        for (row_index, &i) in visible.iter().enumerate() {
            let row = &m.rows[i];
            let pr = &row.row.pr;
            let selected = row_index == m.selected;
            let urgency = wrk::prs::urgency(pr);
            let state = match pr.state {
                PrState::Open => "open",
                PrState::Draft => "draft",
                PrState::Merged => "merged",
                PrState::Closed => "closed",
                _ => "…",
            };
            let checks = pr
                .checks
                .map(|c| format!("checks {}", format!("{c:?}").to_lowercase()));
            let review = pr.review.map(|r| match r {
                wrk_plugin::proto::Review::Approved => "approved".to_string(),
                wrk_plugin::proto::Review::ChangesRequested => "changes requested".to_string(),
                wrk_plugin::proto::Review::ReviewRequired => "review required".to_string(),
                _ => String::new(),
            });
            let detail = [
                Some(format!("{} · {}", row.project, row.session)),
                checks,
                review,
            ]
            .into_iter()
            .flatten()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
            body.push(
                list_row(("pr", row_index), selected, theme)
                    .py(px(5.0))
                    .child(
                        div()
                            .w(px(58.0))
                            .flex_shrink_0()
                            .child(crate::chrome::chip(state, urgency_ink(urgency, theme))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(13.5))
                                    .child(format!(
                                        "{}#{}  {}",
                                        pr.repo,
                                        pr.number,
                                        pr.title.clone().unwrap_or_default()
                                    )),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(detail),
                            ),
                    )
                    .when(urgency == PrUrgency::Failing, |r| {
                        r.child(div().size(px(8.0)).rounded_full().bg(theme.ink.red))
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if let Some(ModalState::PullRequests(m)) = this.app.modal.as_mut() {
                                m.selected = row_index;
                            }
                            if e.click_count >= 2 {
                                this.send_key(KeyCode::Enter, KeyModifiers::NONE, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        if visible.is_empty() {
            body.push(note(
                if m.rows.is_empty() {
                    "No pull requests yet. Ones your sessions open with `gh pr create` show up here."
                } else {
                    "Nothing matches."
                },
                theme.text_muted,
            ));
        }
        if let Some(e) = &m.error {
            body.push(note(e.clone(), theme.ink.red));
        }
        let more = if m.show_all {
            "Recent only"
        } else {
            "Show older"
        };
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(key_buttons(
                &[
                    ("Filter", KeyCode::Char('/'), false),
                    (more, KeyCode::Char('m'), false),
                    ("Refresh", KeyCode::Char('r'), false),
                    ("Copy link", KeyCode::Char('y'), false),
                    ("Show session", KeyCode::Char('s'), false),
                    ("Open", KeyCode::Enter, true),
                ],
                theme,
                cx,
            ))
            .into_any_element();
        dialog(theme, 720.0, "Pull requests", body, Some(footer), cx)
    }

    fn render_inbox(
        &self,
        m: &wrk::ui::inbox::InboxModal,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use wrk::inbox::ItemKind;
        use wrk::ui::inbox::Entry;
        let mut body = Vec::new();
        if m.filtering || !m.query.is_empty() {
            body.push(
                self.text_field(
                    TextField::InboxQuery,
                    "Filter",
                    &m.query,
                    Some("title, text, project, session…"),
                    m.filtering,
                    theme,
                    cx,
                )
                .into_any_element(),
            );
        }
        let entries = m.entries();
        for (index, entry) in entries.iter().enumerate() {
            let selected = index == m.selected;
            let row = match entry {
                Entry::Heading {
                    label,
                    open,
                    newest,
                    ..
                } => list_row(("inbox", index), selected, theme)
                    .mt(px(4.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(label.clone()),
                    )
                    .child(
                        div()
                            .flex_shrink_0()
                            .text_size(px(12.0))
                            .text_color(theme.text_muted)
                            .child(format!(
                                "{open} open · {}",
                                ago(m.now.saturating_sub(*newest))
                            )),
                    ),
                Entry::Item { row, grouped } => {
                    let r = &m.rows[*row];
                    let item = &r.item;
                    let mut tail = Vec::new();
                    if !grouped {
                        tail.push(format!("{} / {}", r.project, r.session));
                        tail.push(ago(m.now.saturating_sub(item.created_at)));
                    }
                    match &item.reply {
                        Some(reply) if reply.error.is_some() => tail.push("reply failed".into()),
                        Some(_) => tail.push("reply pending".into()),
                        None => {}
                    }
                    if let Some(d) = &item.dismissed {
                        tail.push(d.how.label().to_string());
                    }
                    list_row(("inbox", index), selected, theme)
                        .when(*grouped, |r| r.pl(px(26.0)))
                        .when(item.kind == ItemKind::Permission, |r| {
                            r.child(crate::chrome::chip("permission", theme.ink.red))
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(13.5))
                                .when(!item.is_open(), |d| {
                                    d.line_through().text_color(theme.text_muted)
                                })
                                .child(item.title.clone()),
                        )
                        .when(!tail.is_empty(), |r| {
                            r.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(tail.join(" · ")),
                            )
                        })
                }
            };
            // The selection carries the detail below, so it must read in
            // either theme.
            let row = row.when(selected, |r| r.bg(theme.track));
            body.push(
                row.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        if let Some(ModalState::Inbox(m)) = this.app.modal.as_mut() {
                            if m.replying.is_some() {
                                return;
                            }
                            m.selected = index;
                            m.body_scroll = 0;
                        }
                        if e.click_count >= 2 {
                            this.send_key(KeyCode::Enter, KeyModifiers::NONE, cx);
                        }
                        cx.notify();
                    }),
                )
                .into_any_element(),
            );
        }
        if entries.is_empty() {
            body.push(note(
                if m.rows.iter().any(|r| r.item.is_open()) || m.show_dismissed {
                    "Nothing here."
                } else {
                    "Nothing needs you. Sessions post here when they stop with a question."
                },
                theme.text_muted,
            ));
        }
        if let Some(e) = &m.error {
            body.push(note(e.clone(), theme.ink.red));
        }
        // The selected line's detail, and the reply field.
        let detail = m.detail();
        if let Some((title, rest)) = detail.split_first() {
            body.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .mt(px(6.0))
                    .pt(px(10.0))
                    .border_t_1()
                    .border_color(theme.edge)
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(title.clone()))
                    .children(rest.iter().map(|line| {
                        let muted = line.starts_with('(');
                        div()
                            .text_size(px(13.0))
                            .line_height(relative(1.45))
                            .when(muted, |d| d.text_color(theme.text_muted))
                            .child(if line.is_empty() {
                                " ".to_string()
                            } else {
                                line.clone()
                            })
                    }))
                    .into_any_element(),
            );
        }
        if let Some(reply) = &m.replying {
            body.push(
                self.text_field(
                    TextField::InboxReply,
                    "Reply",
                    reply,
                    Some("typed into the session and sent"),
                    true,
                    theme,
                    cx,
                )
                .into_any_element(),
            );
        }
        let row = m.selected_row();
        let open = row.is_some_and(|r| r.item.is_open());
        let footer = if m.replying.is_some() {
            key_buttons(
                &[
                    ("Cancel", KeyCode::Esc, false),
                    ("Send", KeyCode::Enter, true),
                ],
                theme,
                cx,
            )
        } else {
            let mut buttons = vec![
                ("Filter", KeyCode::Char('/'), false),
                (
                    if m.show_dismissed {
                        "Hide dismissed"
                    } else {
                        "Dismissed"
                    },
                    KeyCode::Char('a'),
                    false,
                ),
                (
                    if matches!(m.scope, wrk::ui::inbox::Scope::Project(_)) {
                        "All projects"
                    } else {
                        "This project"
                    },
                    KeyCode::Char('p'),
                    false,
                ),
                (
                    if matches!(m.scope, wrk::ui::inbox::Scope::Session(..)) {
                        "All sessions"
                    } else {
                        "This session"
                    },
                    KeyCode::Char('s'),
                    false,
                ),
            ];
            if row.is_some() {
                buttons.push((
                    if open { "Dismiss" } else { "Restore" },
                    KeyCode::Char('d'),
                    false,
                ));
            }
            if open {
                buttons.push(("Reply", KeyCode::Char('r'), false));
            }
            buttons.push(("Jump", KeyCode::Enter, true));
            key_buttons(&buttons, theme, cx)
        };
        dialog(theme, 760.0, m.title(), body, Some(footer), cx)
    }

    fn render_received_list(
        &self,
        m: &wrk::ui::received::ReceivedListModal,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let mut body = Vec::new();
        if m.filtering || !m.query.is_empty() {
            body.push(
                self.text_field(
                    TextField::ReceivedQuery,
                    "Filter",
                    &m.query,
                    Some("name, project, session…"),
                    m.filtering,
                    theme,
                    cx,
                )
                .into_any_element(),
            );
        }
        let visible = m.visible();
        for (row_index, &i) in visible.iter().enumerate() {
            let row = &m.rows[i];
            let selected = row_index == m.selected;
            let mut detail = vec![
                wrk::transfer::human_size(row.file.size),
                wrk::ui::received::ago(m.now, row.file.received_at),
                row.origin(),
            ];
            if !row.exists {
                detail.insert(0, "gone".to_string());
            }
            body.push(
                list_row(("received", row_index), selected, theme)
                    .py(px(5.0))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(13.5))
                                    .when(!row.exists, |d| {
                                        d.line_through().text_color(theme.text_muted)
                                    })
                                    .child(row.name()),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(detail.join(" · ")),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                            if let Some(ModalState::ReceivedFiles(m)) = this.app.modal.as_mut() {
                                m.selected = row_index;
                            }
                            if e.click_count >= 2 {
                                this.send_key(KeyCode::Enter, KeyModifiers::NONE, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        if visible.is_empty() {
            body.push(note(
                if m.rows.is_empty() {
                    "No files yet. Files a plugin's session sends to this machine show up here."
                } else {
                    "Nothing matches."
                },
                theme.text_muted,
            ));
        }
        let reveal = if cfg!(target_os = "macos") {
            "Show in Finder"
        } else {
            "Show in folder"
        };
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(key_buttons(
                &[
                    ("Filter", KeyCode::Char('/'), false),
                    ("Forget", KeyCode::Char('d'), false),
                    ("Copy path", KeyCode::Char('y'), false),
                    ("View in wrk", KeyCode::Char('v'), false),
                    (reveal, KeyCode::Char('r'), false),
                    ("Open", KeyCode::Enter, true),
                ],
                theme,
                cx,
            ))
            .into_any_element();
        dialog(theme, 720.0, "Received files", body, Some(footer), cx)
    }

    fn render_plugin_list(
        &self,
        m: &wrk::ui::plugins::PluginListModal,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        use wrk::ui::plugins::Tone;
        let mut body = Vec::new();
        for (row_index, row) in m.rows.iter().enumerate() {
            let selected = row_index == m.selected;
            let (state, tone) = row.state();
            let ink = match tone {
                Tone::Running => theme.ink.sage,
                Tone::Busy => theme.ink.amber,
                Tone::Failed => theme.ink.red,
                Tone::Stopped => theme.text_faint,
            };
            body.push(
                list_row(("plugin", row_index), selected, theme)
                    .py(px(5.0))
                    .gap(px(8.0))
                    .child(div().size(px(8.0)).rounded_full().bg(ink).flex_none())
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(row.name.clone()),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(13.0))
                                            .text_color(theme.text_muted)
                                            .child(state),
                                    ),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_muted)
                                    .child(row.detail()),
                            ),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            if let Some(ModalState::Plugins(m)) = this.app.modal.as_mut() {
                                m.selected = row_index;
                            }
                            cx.notify();
                        }),
                    )
                    .into_any_element(),
            );
        }
        if m.rows.is_empty() {
            body.push(note(
                "No plugins configured: add a [plugin.<name>] table to settings.toml.",
                theme.text_muted,
            ));
        }
        let footer = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(key_buttons(
                &[
                    ("Copy log path", KeyCode::Char('y'), false),
                    ("Open log", KeyCode::Char('l'), false),
                    ("Stop", KeyCode::Char('s'), false),
                    ("Restart", KeyCode::Enter, true),
                ],
                theme,
                cx,
            ))
            .into_any_element();
        dialog(theme, 640.0, "Plugins", body, Some(footer), cx)
    }

    pub fn render_hooks_offer(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .flex()
            .justify_center()
            // The card keeps its own height; a stretched flex child would
            // run to the bottom of the window.
            .items_start()
            .pt(px(HEADER_HEIGHT + 40.0))
            .child(div().absolute().top_0().left_0().size_full().bg(theme.scrim))
            .child(
                div()
                    .id("hooks-offer")
                    .occlude()
                    .w(px(460.0))
                    .h_auto()
                    .flex()
                    .flex_col()
                    .gap(px(12.0))
                    .p(px(18.0))
                    .rounded(px(14.0))
                    .bg(theme.panel_solid(Panel::Dialogs))
                    .border_1()
                    .border_color(theme.popover_edge)
                    .shadow(popover_shadow(theme))
                    .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child("Install wrk's agent hooks?"))
                    .child(note(
                        "New or updated hooks are available. They report each session's status to the sidebar and add the wrk skills (opening files, local review). Set offer_hook_install = false in settings.toml to stop asking.",
                        theme.text_muted,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap(px(6.0))
                            .child(text_button("hooks-later", "Not now", theme).on_click(cx.listener(
                                |this, _: &ClickEvent, _, cx| {
                                    this.hooks_offer = false;
                                    cx.notify();
                                },
                            )))
                            .child(primary_button("hooks-install", "Install", theme).on_click(cx.listener(
                                |this, _: &ClickEvent, _, cx| {
                                    this.hooks_offer = false;
                                    match wrk::frontend::install_hooks(&this.app.settings) {
                                        Ok(()) => this.app.info = Some("agent hooks installed".into()),
                                        Err(e) => this.app.error = Some(format!("installing hooks: {e}")),
                                    }
                                    cx.notify();
                                },
                            ))),
                    ),
            )
    }

    pub fn render_settings(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        // The keyboard list, from the same table as the menus: a core action
        // shows the keymap's label (so `[keys.global]` overrides appear in
        // the standard scheme), a window command its scheme's keys.
        let scheme = self.config.shortcuts;
        let shortcuts: Vec<(String, &str)> = crate::shortcuts::KEY_LIST
            .iter()
            .filter_map(|(what, commands)| {
                let labels: Vec<String> = commands
                    .iter()
                    .filter_map(|c| match c.global() {
                        Some(action) => Some(self.app.keymap.display(action)),
                        None => c.label(scheme),
                    })
                    .collect();
                (!labels.is_empty()).then(|| (crate::shortcuts::compact_labels(&labels), *what))
            })
            .collect();
        let preset = self.config.preset();

        let panels = Panel::ALL.map(|panel| {
            let glass = self.config.glass(panel);
            let t_key = format!("{}-t", panel.key());
            let f_key = format!("{}-f", panel.key());
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .justify_between()
                        .text_size(px(13.0))
                        .child(panel.label())
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(theme.text_faint)
                                .child(format!(
                                    "{:.0}% clear · {:.0}% frost",
                                    glass.transparency * 100.0,
                                    glass.frost * 100.0
                                )),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(76.0))
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child("Transparency"),
                        )
                        .child(slider(
                            t_key.clone().into(),
                            glass.transparency,
                            theme,
                            slider_probe(&t_key),
                            cx,
                            move |this, v, cx| {
                                let g = this.config.glass(panel);
                                this.config.set_glass(
                                    panel,
                                    Glass {
                                        transparency: v,
                                        ..g
                                    },
                                );
                                this.save_config();
                                cx.notify();
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(10.0))
                        .child(
                            div()
                                .w(px(76.0))
                                .text_size(px(12.0))
                                .text_color(theme.text_muted)
                                .child("Frost"),
                        )
                        .child(slider(
                            f_key.clone().into(),
                            glass.frost,
                            theme,
                            slider_probe(&f_key),
                            cx,
                            move |this, v, cx| {
                                let g = this.config.glass(panel);
                                this.config.set_glass(panel, Glass { frost: v, ..g });
                                this.save_config();
                                cx.notify();
                            },
                        )),
                )
        });

        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                div()
                    .id("settings-scrim")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .occlude()
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        this.settings_open = false;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .id("settings")
                    .occlude()
                    .absolute()
                    .top(px(HEADER_HEIGHT))
                    .right(px(10.0))
                    .w(px(340.0))
                    .max_h(relative(0.9))
                    .even_scroll_y("settings")
                    .p(px(16.0))
                    .rounded(px(14.0))
                    .bg(theme.panel_solid(Panel::Dialogs))
                    .border_1()
                    .border_color(theme.popover_edge)
                    .shadow(popover_shadow(theme))
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
                    .text_size(px(14.0))
                    .child(section(
                        "Appearance",
                        theme,
                        segmented(
                            "appearance",
                            &Appearance::ALL.map(|m| (m, m.label())),
                            self.config.appearance,
                            theme,
                            cx,
                            |this, mode, cx| {
                                this.config.appearance = mode;
                                this.save_config();
                                this.docs.clear();
                                cx.notify();
                            },
                        )
                        .into_any_element(),
                    ))
                    .child(section(
                        "Glass",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.0))
                            .child(segmented(
                                "preset",
                                &Preset::ALL.map(|p| (Some(p), p.label())),
                                preset,
                                theme,
                                cx,
                                |this, p, cx| {
                                    if let Some(p) = p {
                                        this.config.apply_preset(p);
                                        this.save_config();
                                    }
                                    cx.notify();
                                },
                            ))
                            .children(panels)
                            .when(cfg!(target_os = "macos"), |glass| {
                                glass.child(labelled_slider(
                                    "Blur",
                                    "blur",
                                    self.config.blur,
                                    theme,
                                    cx,
                                    |this, v, cx| {
                                        this.config.blur = v;
                                        this.save_config();
                                        cx.notify();
                                    },
                                ))
                            })
                            .child(note(
                                if cfg!(target_os = "macos") {
                                    "Blur softens the desktop behind every see-through panel. Frost is each panel's own milkiness on top of it, and keeps text legible."
                                } else {
                                    "The blur behind see-through panels comes from your desktop (KDE, or SwayFX and Hyprland's blur settings). Frost is drawn by wrk on top of it, and keeps text legible where there is no blur."
                                },
                                theme.text_muted,
                            ))
                            .into_any_element(),
                    ))
                    .child(section(
                        "Terminal text",
                        theme,
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(text_button("font-smaller", "A−", theme).on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| {
                                    this.set_font_size(this.config.font_size() - 1.0, window);
                                    cx.notify();
                                },
                            )))
                            .child(
                                div()
                                    .min_w(px(48.0))
                                    .flex()
                                    .justify_center()
                                    .child(format!("{:.0} px", self.config.font_size())),
                            )
                            .child(text_button("font-larger", "A+", theme).on_click(cx.listener(
                                |this, _: &ClickEvent, window, cx| {
                                    this.set_font_size(this.config.font_size() + 1.0, window);
                                    cx.notify();
                                },
                            )))
                            .child(
                                div()
                                    .flex_1()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.0))
                                    .text_color(theme.text_faint)
                                    .child(self.config.terminal_font.clone()),
                            )
                            .into_any_element(),
                    ))
                    .child(section(
                        "Scrolling",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.0))
                            .child(self.scroll_speed_row(Source::Wheel, theme, cx))
                            .child(self.scroll_speed_row(Source::Trackpad, theme, cx))
                            .child(note(
                                "Wheel: at 1× a notch scrolls three lines, on any platform and over Screen Sharing. Trackpad: at 1× the content follows your fingers, as in other apps. Saved as wheel_scroll and trackpad_scroll in gui.toml.",
                                theme.text_faint,
                            ))
                            .into_any_element(),
                    ))
                    .child(div().h(px(1.0)).bg(theme.popover_edge))
                    .child(section(
                        "Keyboard",
                        theme,
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(5.0))
                            .child(segmented(
                                "shortcuts",
                                &Shortcuts::ALL.map(|s| (s, s.label())),
                                scheme,
                                theme,
                                cx,
                                |this, scheme, cx| {
                                    this.config.shortcuts = scheme;
                                    this.save_config();
                                    this.apply_shortcuts(cx);
                                    cx.notify();
                                },
                            ))
                            .when(scheme == Shortcuts::Mac && cfg!(target_os = "macos"), |list| {
                                list.child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(px(6.0))
                                        .mt(px(4.0))
                                        .text_size(px(12.5))
                                        .text_color(theme.text_muted)
                                        .child("Option key sends Meta to the terminal")
                                        .child(segmented(
                                            "option-as-alt",
                                            &OptionAsAlt::ALL.map(|o| (o, o.label())),
                                            self.config.option_as_alt,
                                            theme,
                                            cx,
                                            |this, option, cx| {
                                                this.config.option_as_alt = option;
                                                this.save_config();
                                                cx.notify();
                                            },
                                        )),
                                )
                            })
                            .child(div().h(px(4.0)))
                            .children(shortcuts.into_iter().map(|(keys, action)| {
                                div()
                                    .flex()
                                    .flex_row()
                                    .items_center()
                                    .gap(px(12.0))
                                    .text_size(px(12.5))
                                    .child(div().w(px(112.0)).flex_shrink_0().child(keycap(keys, theme)))
                                    .child(div().text_color(theme.text_muted).child(action))
                            }))
                            .child(note(
                                match scheme {
                                    Shortcuts::Mac => "Every command is also in the menu bar. Left Option sends Meta to the terminal (word motion, Option+Enter) unless you choose otherwise; ⌘ never reaches it. Window settings live in gui.toml beside settings.toml.",
                                    Shortcuts::Standard => "Every wrk shortcut works here, including ones you set under [keys.global] in settings.toml. Window settings live in gui.toml beside it.",
                                },
                                theme.text_faint,
                            ))
                            .into_any_element(),
                    )),
            )
    }
}

/// A settings row: a label, then a 0–1 slider, then its percentage.
fn labelled_slider(
    label: &'static str,
    key: &'static str,
    value: f32,
    theme: &Theme,
    cx: &mut Context<Workspace>,
    on_change: impl Fn(&mut Workspace, f32, &mut Context<Workspace>) + Clone + 'static,
) -> impl IntoElement {
    div()
        .flex()
        .flex_row()
        .items_center()
        .gap(px(10.0))
        .child(
            div()
                .w(px(76.0))
                .text_size(px(12.0))
                .text_color(theme.text_muted)
                .child(label),
        )
        .child(slider(
            key.into(),
            value,
            theme,
            slider_probe(key),
            cx,
            on_change,
        ))
        .child(
            div()
                .w(px(36.0))
                .text_size(px(12.0))
                .text_color(theme.text_faint)
                .child(format!("{:.0}%", value.clamp(0.0, 1.0) * 100.0)),
        )
}

fn section(title: &'static str, theme: &Theme, body: AnyElement) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .text_color(theme.text_muted)
                .text_size(px(13.0))
                .child(title),
        )
        .child(body)
}

/// `1.25` as "1.25", `2.0` as "2".
impl Workspace {
    /// A Scrolling row: the source's name, then Slower, its speed, Faster.
    fn scroll_speed_row(
        &self,
        source: Source,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let speeds = self.config.scroll_speeds();
        let (label, speed, slower, faster) = match source {
            Source::Wheel => ("Wheel", speeds.wheel, "wheel-slower", "wheel-faster"),
            Source::Trackpad => (
                "Trackpad",
                speeds.trackpad,
                "trackpad-slower",
                "trackpad-faster",
            ),
        };
        div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(div().w(px(72.0)).child(label))
            .child(text_button(slower, "Slower", theme).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.step_scroll_speed(source, false);
                    cx.notify();
                },
            )))
            .child(
                div()
                    .min_w(px(48.0))
                    .flex()
                    .justify_center()
                    .child(format!("{}×", trim_number(speed))),
            )
            .child(text_button(faster, "Faster", theme).on_click(cx.listener(
                move |this, _: &ClickEvent, _, cx| {
                    this.step_scroll_speed(source, true);
                    cx.notify();
                },
            )))
    }
}

fn trim_number(v: f32) -> String {
    let s = format!("{v:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}
