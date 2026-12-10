//! A form a session plugin describes (`create_form`, `remove_form`) and wrk
//! renders: an optional description, then text and select fields, some shown
//! only while another field has a given value (`show_if`). Submitting sends
//! the visible fields' values to the plugin's `create` (or `remove`). wrk
//! knows nothing of what the fields mean.
//!
//! ```text
//! ╭ boxes: New session ───────────────────╮
//! │Box                                     │
//! │◂ dev-box ▸                        │
//! │Project                                 │
//! │◂ New project ▸                         │
//! │Name *                                  │
//! │web                               │
//! │                                        │
//! │Tab/↑↓ field  ←/→ choose  Enter create  │
//! ╰────────────────────────────────────────╯
//! ```

use std::collections::BTreeMap;

use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Paragraph, Widget, Wrap};
use wrk_plugin::proto::{FieldKind, FormField, FormResponse};

pub use crate::plugin::FormFor;

use super::input::{Edit, TextInput};
use super::modal::{centered_rect, field_style};
use super::{bordered, cell_width, truncate_to_width};
use crate::settings::Theme;

#[derive(Debug, Clone)]
pub struct PluginFormModal {
    /// The plugin that described the form, which `create` goes to.
    pub plugin: String,
    /// The plugin's sidebar heading, for the title.
    pub heading: String,
    /// The listed project the form was opened from (its key), if any. A
    /// removal form is always opened from one.
    pub context: Option<String>,
    /// Whether submitting creates or removes.
    pub purpose: FormFor,
    /// For a removal: the session (tab) being removed, if it's one. For an
    /// action: the session it's for, if it's one.
    pub session_id: Option<String>,
    /// For an action: the plugin's id for it, and its label.
    pub action: Option<(String, String)>,
    /// `None` until the plugin's description arrives.
    pub form: Option<FormResponse>,
    /// One value per field of `form`, by index: a text field's text, or the
    /// chosen option's `value`.
    pub values: Vec<TextInput>,
    /// Index into the fields of the focused one (always a visible one).
    pub focus: usize,
    pub error: Option<String>,
    /// A `create` is in flight; the form is read-only meanwhile.
    pub submitting: bool,
}

impl PluginFormModal {
    /// A form that is still being fetched.
    pub fn loading(plugin: String, heading: String, context: Option<String>) -> Self {
        Self {
            plugin,
            heading,
            context,
            purpose: FormFor::Create,
            session_id: None,
            action: None,
            form: None,
            values: Vec::new(),
            focus: 0,
            error: None,
            submitting: false,
        }
    }

    /// The plugin's description arrived: start every field at its default.
    pub fn set_form(&mut self, form: FormResponse) {
        self.values = form
            .fields
            .iter()
            .map(|f| match f.kind {
                FieldKind::Select => f
                    .default
                    .clone()
                    .filter(|d| f.options.iter().any(|o| &o.value == d))
                    .or_else(|| f.options.first().map(|o| o.value.clone()))
                    .unwrap_or_default(),
                FieldKind::Text => f.default.clone().unwrap_or_default(),
            })
            .map(TextInput::new)
            .collect();
        self.form = Some(form);
        self.focus = 0;
        self.settle_focus();
    }

    fn fields(&self) -> &[FormField] {
        self.form.as_ref().map_or(&[], |f| f.fields.as_slice())
    }

    /// Every field's value by id (hidden ones too: they decide visibility).
    fn all_values(&self) -> BTreeMap<String, String> {
        self.fields()
            .iter()
            .zip(&self.values)
            .map(|(f, v)| (f.id.clone(), v.to_string()))
            .collect()
    }

    /// Indices of the fields shown now.
    pub fn visible(&self) -> Vec<usize> {
        let values = self.all_values();
        self.fields()
            .iter()
            .enumerate()
            .filter(|(_, f)| f.visible(&values))
            .map(|(i, _)| i)
            .collect()
    }

    /// Keep focus on a visible field: the next one when it was hidden.
    fn settle_focus(&mut self) {
        let visible = self.visible();
        if !visible.contains(&self.focus) {
            self.focus = visible
                .iter()
                .copied()
                .find(|i| *i > self.focus)
                .or_else(|| visible.first().copied())
                .unwrap_or(0);
        }
    }

    fn focused_field(&self) -> Option<&FormField> {
        self.fields().get(self.focus)
    }

    /// Move focus `delta` visible fields, wrapping.
    pub fn focus_step(&mut self, delta: isize) {
        let visible = self.visible();
        if visible.is_empty() {
            return;
        }
        let at = visible.iter().position(|i| *i == self.focus).unwrap_or(0) as isize;
        let n = visible.len() as isize;
        self.focus = visible[(at + delta).rem_euclid(n) as usize];
    }

    /// Choose the next (or previous) option of a focused select field.
    pub fn cycle(&mut self, delta: isize) {
        if self.submitting {
            return;
        }
        let Some(field) = self.focused_field().filter(|f| f.kind == FieldKind::Select) else {
            return;
        };
        if field.options.is_empty() {
            return;
        }
        let current = self.values[self.focus].as_str();
        let at = field
            .options
            .iter()
            .position(|o| o.value == current)
            .unwrap_or(0) as isize;
        let n = field.options.len() as isize;
        let next = field.options[(at + delta).rem_euclid(n) as usize]
            .value
            .clone();
        self.values[self.focus].set(next);
        self.error = None;
        self.settle_focus();
    }

    /// Whether a text field has the keyboard (not a select, and no submit
    /// in flight).
    pub fn text_focused(&self) -> bool {
        !self.submitting
            && self
                .focused_field()
                .is_some_and(|f| f.kind == FieldKind::Text)
    }

    /// The focused text field's value, for typing into.
    pub fn input_mut(&mut self) -> Option<&mut TextInput> {
        if self.submitting || self.focused_field()?.kind != FieldKind::Text {
            return None;
        }
        self.error = None;
        self.values.get_mut(self.focus)
    }

    /// A line-editing key for the focused text field; false when no text
    /// field is focused or it isn't one, for the form's own keys.
    pub fn edit(&mut self, key: crossterm::event::KeyEvent) -> bool {
        if self.submitting
            || self
                .focused_field()
                .is_none_or(|f| f.kind != FieldKind::Text)
        {
            return false;
        }
        let Some(input) = self.values.get_mut(self.focus) else {
            return false;
        };
        match input.handle_key(key) {
            Edit::Ignored => false,
            Edit::Moved => true,
            Edit::Changed => {
                self.error = None;
                true
            }
        }
    }

    /// A click at (`col`, `row`): when it's on a text field (as last drawn),
    /// focus it and put its cursor under the pointer.
    pub fn click_field(&mut self, col: u16, row: u16) -> bool {
        if self.submitting {
            return false;
        }
        let fields = self.form.as_ref().map_or(&[][..], |f| f.fields.as_slice());
        for (i, (field, value)) in fields.iter().zip(self.values.iter_mut()).enumerate() {
            if field.kind == FieldKind::Text && value.click(col, row) {
                self.focus = i;
                return true;
            }
        }
        false
    }

    /// The visible fields' values for `create`, or why the form can't be sent.
    pub fn submission(&self) -> Result<BTreeMap<String, String>, String> {
        if self.form.is_none() {
            return Err("the form is still loading".into());
        }
        let mut out = BTreeMap::new();
        for i in self.visible() {
            let field = &self.fields()[i];
            let value = self.values[i].trim().to_string();
            if field.required && value.is_empty() {
                return Err(format!("{} is required", field.label));
            }
            out.insert(field.id.clone(), value);
        }
        Ok(out)
    }

    fn option_label<'a>(field: &'a FormField, value: &'a str) -> &'a str {
        field
            .options
            .iter()
            .find(|o| o.value == value)
            .map(|o| {
                if o.label.is_empty() {
                    o.value.as_str()
                } else {
                    o.label.as_str()
                }
            })
            .unwrap_or(value)
    }

    /// A removal form, for listed project `context` (or its session).
    pub fn removing(
        plugin: String,
        heading: String,
        context: String,
        session_id: Option<String>,
    ) -> Self {
        Self {
            purpose: FormFor::Remove,
            session_id,
            ..Self::loading(plugin, heading, Some(context))
        }
    }

    /// A confirmation for closing listed tab `session_id` of project `context`.
    pub fn closing(plugin: String, heading: String, context: String, session_id: String) -> Self {
        Self {
            purpose: FormFor::Close,
            session_id: Some(session_id),
            ..Self::loading(plugin, heading, Some(context))
        }
    }

    /// The form for plugin action `id` (labelled `label`), on the plugin's
    /// group (no `context`), listed project `context`, or its session.
    pub fn acting(
        plugin: String,
        heading: String,
        (id, label): (String, String),
        context: Option<String>,
        session_id: Option<String>,
    ) -> Self {
        Self {
            purpose: FormFor::Action,
            session_id,
            action: Some((id, label)),
            ..Self::loading(plugin, heading, context)
        }
    }

    /// The description, wrapped to `width`.
    fn description_lines(&self, width: usize) -> Vec<String> {
        let Some(text) = self.form.as_ref().and_then(|f| f.description.as_deref()) else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for paragraph in text.lines() {
            let mut line = String::new();
            for word in paragraph.split_whitespace() {
                if !line.is_empty() && cell_width(&line) + 1 + cell_width(word) > width {
                    lines.push(std::mem::take(&mut line));
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(word);
            }
            lines.push(line);
        }
        lines
    }

    pub fn render(&self, area: Rect, buf: &mut Buffer, theme: &Theme) -> Position {
        let visible = self.visible();
        let popup = centered_rect(60, 100, area);
        let description = self.description_lines(popup.width.saturating_sub(2).max(1) as usize);
        // The description and a spacer, two rows a field, a spacer, the help
        // and the footer. A confirmation (a description, no fields) needs
        // only its spacer and footer.
        let wanted = if visible.is_empty() && !description.is_empty() {
            description.len() + 2
        } else if description.is_empty() {
            visible.len().max(1) * 2 + 4
        } else {
            description.len() + 1 + visible.len() * 2 + 4
        } as u16;
        let height = (wanted + 2).min(area.height);
        let popup = Rect {
            y: area.y + area.height.saturating_sub(height) / 2,
            height,
            ..popup
        };
        Clear.render(popup, buf);
        let title = match &self.form {
            Some(f) if !f.title.is_empty() => format!(" {}: {} ", self.heading, f.title),
            _ => format!(" {} ", self.heading),
        };
        let block = bordered(theme)
            .title(title)
            .border_style(Style::default().fg(theme.border_focused));
        let inner = block.inner(popup);
        block.render(popup, buf);
        let width = inner.width as usize;
        let row = |i: u16| Rect {
            y: inner.y + i,
            height: 1,
            ..inner
        };
        let mut cursor = Position::new(inner.x, inner.y);

        if self.form.is_none() {
            Paragraph::new(self.error.as_deref().unwrap_or("loading the form…"))
                .style(Style::default().fg(if self.error.is_some() {
                    theme.error
                } else {
                    theme.hint
                }))
                .wrap(Wrap { trim: true })
                .render(inner, buf);
            return cursor;
        }

        // Fields hidden now, or cut off, aren't where they were.
        for value in &self.values {
            value.forget_drawn();
        }
        let mut y = 0u16;
        // Rows kept below it: the spacer and footer, and the help with fields.
        let below = if visible.is_empty() { 2 } else { 3 };
        for line in &description {
            if y + below >= inner.height {
                break;
            }
            Paragraph::new(truncate_to_width(line, width)).render(row(y), buf);
            y += 1;
        }
        if !description.is_empty() {
            y += 1;
        }
        for &i in &visible {
            if y + 1 >= inner.height {
                break;
            }
            let field = &self.fields()[i];
            let focused = i == self.focus && !self.submitting;
            let label = if field.required {
                format!("{} *", field.label)
            } else {
                field.label.clone()
            };
            Paragraph::new(truncate_to_width(&label, width))
                .style(if focused {
                    Style::default()
                        .fg(theme.accent)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default()
                })
                .render(row(y), buf);
            let value = &self.values[i];
            let input = row(y + 1);
            match field.kind {
                FieldKind::Select => {
                    let shown = Self::option_label(field, value);
                    let text = if focused {
                        format!("◂ {shown} ▸")
                    } else {
                        format!("  {shown}")
                    };
                    Paragraph::new(truncate_to_width(&text, width))
                        .style(field_style(focused, theme))
                        .render(input, buf);
                    if focused {
                        cursor = Position::new(input.x, input.y);
                    }
                }
                FieldKind::Text => {
                    let at = value.render(input, buf, field_style(focused, theme));
                    if value.is_empty() {
                        let placeholder = Line::from(Span::styled(
                            truncate_to_width(field.placeholder.as_deref().unwrap_or(""), width),
                            Style::default().fg(theme.hint),
                        ));
                        Paragraph::new(placeholder)
                            .style(field_style(focused, theme))
                            .render(input, buf);
                    }
                    if focused {
                        cursor = at;
                    }
                }
            }
            y += 2;
        }

        let help_row = row(inner.height.saturating_sub(2));
        let footer_row = row(inner.height.saturating_sub(1));
        let help = self
            .focused_field()
            .filter(|_| !self.submitting)
            .and_then(|f| f.help.clone())
            .unwrap_or_default();
        Paragraph::new(truncate_to_width(&help, width))
            .style(Style::default().fg(theme.hint))
            .render(help_row, buf);
        let submit = self
            .form
            .as_ref()
            .and_then(|f| f.submit.clone())
            .unwrap_or_else(|| match self.purpose {
                FormFor::Create => "create".into(),
                FormFor::Remove => "remove".into(),
                FormFor::Close => "close".into(),
                FormFor::Action => self
                    .action
                    .as_ref()
                    .map_or_else(|| "run".into(), |(_, label)| label.clone()),
            })
            .to_lowercase();
        let (footer, style) = match (&self.error, self.submitting) {
            (Some(e), _) => (e.clone(), Style::default().fg(theme.error)),
            (None, true) => ("working…".to_string(), Style::default().fg(theme.hint)),
            (None, false) => (
                if visible.is_empty() {
                    format!("Enter {submit}  Esc cancel")
                } else {
                    format!("Tab/↑↓ field  ←/→ choose  Enter {submit}  Esc cancel")
                },
                Style::default().fg(theme.hint),
            ),
        };
        Paragraph::new(truncate_to_width(&footer, width))
            .style(style)
            .render(footer_row, buf);
        cursor
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wrk_plugin::proto::{FormOption, ShowIf};

    fn option(value: &str, label: &str) -> FormOption {
        FormOption {
            value: value.into(),
            label: label.into(),
        }
    }

    /// The boxes plugin's shape: a box (or a new one), then a project (or a
    /// new one), with names only for the new ones.
    fn form() -> FormResponse {
        FormResponse {
            title: "New session".into(),
            fields: vec![
                FormField {
                    id: "box".into(),
                    label: "Box".into(),
                    kind: FieldKind::Select,
                    options: vec![option("i-1", "dev-box"), option("new", "New box…")],
                    default: Some("i-1".into()),
                    ..Default::default()
                },
                FormField {
                    id: "box_name".into(),
                    label: "Box name".into(),
                    required: true,
                    show_if: Some(ShowIf {
                        field: "box".into(),
                        equals: vec!["new".into()],
                    }),
                    ..Default::default()
                },
                FormField {
                    id: "name".into(),
                    label: "Name".into(),
                    required: true,
                    placeholder: Some("my-project".into()),
                    ..Default::default()
                },
            ],
            submit: None,
            description: None,
        }
    }

    fn modal() -> PluginFormModal {
        let mut m = PluginFormModal::loading("boxes".into(), "boxes".into(), None);
        m.set_form(form());
        m
    }

    #[test]
    fn defaults_fill_the_fields_and_hidden_ones_are_skipped() {
        let mut m = modal();
        assert_eq!(m.values, ["i-1", "", ""]);
        assert_eq!(m.visible(), [0, 2]);
        m.focus_step(1);
        assert_eq!(m.focus, 2, "skips the hidden box name");
        m.focus_step(1);
        assert_eq!(m.focus, 0, "wraps");
        m.focus_step(-1);
        assert_eq!(m.focus, 2);
    }

    #[test]
    fn choosing_an_option_reveals_its_fields() {
        let mut m = modal();
        m.cycle(1);
        assert_eq!(m.values[0], "new");
        assert_eq!(m.visible(), [0, 1, 2]);
        m.focus_step(1);
        assert_eq!(m.focus, 1);
        m.input_mut().unwrap().insert_str("scratch");
        m.focus_step(-1);
        m.cycle(1); // back to dev-box: box name hides again
        assert_eq!(m.visible(), [0, 2]);
    }

    #[test]
    fn submission_sends_visible_fields_and_checks_required_ones() {
        let mut m = modal();
        assert_eq!(m.submission().unwrap_err(), "Name is required");
        m.focus_step(1);
        m.input_mut().unwrap().insert_str("  web ");
        let values = m.submission().unwrap();
        assert_eq!(
            values,
            BTreeMap::from([("box".into(), "i-1".into()), ("name".into(), "web".into())])
        );
        m.focus = 0;
        m.cycle(1);
        assert_eq!(m.submission().unwrap_err(), "Box name is required");
    }

    #[test]
    fn a_submitting_form_is_read_only() {
        let mut m = modal();
        m.submitting = true;
        m.cycle(1);
        assert_eq!(m.values[0], "i-1");
        m.focus = 2;
        assert!(m.input_mut().is_none());
    }

    #[test]
    fn renders_labels_values_and_the_footer() {
        let mut m = modal();
        m.focus = 2;
        let area = Rect::new(0, 0, 100, 14);
        let mut buf = Buffer::empty(area);
        m.render(area, &mut buf, &Theme::default());
        let text: Vec<String> = (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect()
            })
            .collect();
        let all = text.join("\n");
        assert!(all.contains("boxes: New session"), "{all}");
        assert!(all.contains("dev-box"), "{all}");
        assert!(all.contains("Name *"), "{all}");
        assert!(all.contains("my-project"), "placeholder\n{all}");
        assert!(all.contains("Enter create"), "{all}");
        assert!(!all.contains("Box name"), "hidden\n{all}");
    }

    fn screen(m: &PluginFormModal, width: u16, height: u16) -> String {
        let area = Rect::new(0, 0, width, height);
        let mut buf = Buffer::empty(area);
        m.render(area, &mut buf, &Theme::default());
        (0..area.height)
            .map(|y| {
                (0..area.width)
                    .map(|x| buf[(x, y)].symbol().to_string())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn a_removal_form_says_what_it_will_do_and_offers_to_remove() {
        let mut m = PluginFormModal::removing(
            "boxes".into(),
            "boxes".into(),
            "boxes/i-1".into(),
            Some("p/main".into()),
        );
        assert_eq!(m.purpose, FormFor::Remove);
        assert_eq!(m.context.as_deref(), Some("boxes/i-1"));
        m.set_form(FormResponse {
            title: "Archive project svc".into(),
            description: Some(
                "Stops every agent and shell in svc and archives it. Its three sessions leave the sidebar."
                    .into(),
            ),
            ..Default::default()
        });
        // No fields: Enter alone confirms.
        assert_eq!(m.submission().unwrap(), BTreeMap::new());
        let all = screen(&m, 80, 20);
        assert!(all.contains("boxes: Archive project svc"), "{all}");
        assert!(all.contains("Stops every agent and shell"), "{all}");
        assert!(all.contains("sidebar."), "wrapped, not cut\n{all}");
        assert!(all.contains("Enter remove  Esc cancel"), "{all}");

        // With a field, and a submit label of its own.
        m.set_form(FormResponse {
            title: "Terminate box dev".into(),
            description: Some("Terminates dev for good.".into()),
            submit: Some("Terminate".into()),
            fields: vec![FormField {
                id: "confirm".into(),
                label: "Type dev to confirm".into(),
                required: true,
                ..Default::default()
            }],
        });
        let all = screen(&m, 80, 20);
        assert!(all.contains("Type dev to confirm *"), "{all}");
        assert!(all.contains("Enter terminate"), "{all}");
        assert_eq!(
            m.submission().unwrap_err(),
            "Type dev to confirm is required"
        );
    }
}
