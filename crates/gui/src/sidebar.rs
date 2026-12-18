//! The sidebar: the TUI's tree of groups, projects and their sessions, built by
//! the core (`app.sidebar.rows`) and drawn here. A click selects a row (and
//! gives the sidebar the keyboard, so `+`, `d`, `u`, `/` and Enter work as in
//! the TUI); a double click opens it. The filter is the TUI's `/` filter;
//! clicking off the field parks it (the query stays applied, keys go back to
//! the list) and clicking it again resumes editing.

use crate::scroll::EvenScroll;
use gpui::{
    ClickEvent, Context, FontWeight, MouseButton, MouseDownEvent, div, prelude::*, px, svg,
};
use wrk::pane::Focus;
use wrk::ui::projects::{ProjectStatus, SessionKind, SidebarGroup, SidebarRow};

use crate::chrome::{close_tab_button, icon_button, status_dot, tooltip, urgency_ink};
use crate::menu::row_target;
use crate::text_field::{cursor_at, text_row};
use crate::theme::{Panel, Theme};
use crate::workspace::{Drag, SIDEBAR_COLUMN, Workspace};

/// The filter field's key for `text_field`, and its text size.
const FILTER_FIELD: &str = "sidebar-filter";
const FILTER_TEXT: f32 = 13.0;

impl Workspace {
    pub fn render_sidebar(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let width = f32::from(self.app.sidebar_width.max(wrk::SIDEBAR_MIN_WIDTH)) * SIDEBAR_COLUMN;
        let focused = self.app.focus == Focus::Projects;
        let selected = self.app.sidebar.state.selected();
        let filter = self.app.sidebar.filter.clone();
        let editing = self.app.sidebar.filter_editing();

        let mut rows = Vec::with_capacity(self.app.sidebar.rows.len());
        for (i, row) in self.app.sidebar.rows.iter().enumerate() {
            rows.push(self.render_row(i, row, selected == Some(i) && focused, theme, cx));
        }

        div()
            .flex()
            .flex_col()
            .w(px(width))
            .flex_shrink_0()
            .h_full()
            .bg(theme.panel(Panel::Sidebar))
            .child(
                // The filter field, or the button that opens it.
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .px(px(8.0))
                    .pt(px(8.0))
                    .pb(px(4.0))
                    .child(
                        div()
                            .id("sidebar-filter")
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(6.0))
                            .flex_1()
                            .min_w_0()
                            .h(px(28.0))
                            .px(px(8.0))
                            .rounded(px(8.0))
                            .bg(theme.track)
                            .when(editing && focused, |d| {
                                d.border_1().border_color(theme.edge_focus)
                            })
                            .text_size(px(FILTER_TEXT))
                            .cursor_text()
                            .child(
                                svg()
                                    .path("icons/search.svg")
                                    .size(px(14.0))
                                    .flex_shrink_0()
                                    .text_color(theme.text_faint),
                            )
                            .child(match &filter {
                                Some(q) => {
                                    text_row(FILTER_FIELD, q, None, editing && focused, theme)
                                        .into_any_element()
                                }
                                None => div()
                                    .flex_1()
                                    .text_color(theme.text_faint)
                                    .child("Filter")
                                    .into_any_element(),
                            })
                            .when(filter.is_some(), |field| {
                                field.child(
                                    div()
                                        .id("clear-filter")
                                        .size(px(18.0))
                                        .flex_shrink_0()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .rounded(px(5.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(theme.hover))
                                        .tooltip(tooltip("Clear filter", theme))
                                        .child(
                                            svg()
                                                .path("icons/close.svg")
                                                .size(px(12.0))
                                                .text_color(theme.text_muted),
                                        )
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                                cx.stop_propagation();
                                                this.app.sidebar.stop_filter();
                                                this.app.refresh_sidebar();
                                                cx.notify();
                                            }),
                                        ),
                                )
                            })
                            // A click edits the query, the cursor under the
                            // pointer.
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, e: &MouseDownEvent, window, cx| {
                                    let was_editing = this.app.focus == Focus::Projects
                                        && this.app.sidebar.filter_editing();
                                    let at = this.app.sidebar.filter.as_ref().and_then(|q| {
                                        cursor_at(
                                            FILTER_FIELD,
                                            q,
                                            was_editing,
                                            FILTER_TEXT,
                                            e.position.x,
                                            window,
                                        )
                                    });
                                    this.app.focus = Focus::Projects;
                                    this.app.sidebar.start_filter();
                                    if let (Some(at), Some(q)) =
                                        (at, this.app.sidebar.filter.as_mut())
                                    {
                                        q.set_cursor(at);
                                    }
                                    this.app.refresh_sidebar();
                                    cx.notify();
                                }),
                            )
                            // Clicking anywhere else stops typing into it: a
                            // query stays applied, an empty one goes.
                            .on_mouse_down_out(cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                if this.app.sidebar.filter_editing() {
                                    this.app.sidebar.leave_filter();
                                    this.app.refresh_sidebar();
                                    cx.notify();
                                }
                            })),
                    )
                    .child(
                        icon_button("add-project", "icons/plus.svg", false, theme)
                            .tooltip(tooltip("Add project", theme))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                wrk::frontend::add_project(&mut this.app);
                                cx.notify();
                            })),
                    ),
            )
            .child(
                div()
                    .id("sidebar-rows")
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .even_scroll_y("sidebar-rows")
                    .px(px(6.0))
                    .pb(px(10.0))
                    .children(rows)
                    .when(self.app.sidebar.rows.is_empty(), |list| {
                        list.child(
                            div()
                                .px(px(10.0))
                                .py(px(12.0))
                                .text_size(px(13.0))
                                .line_height(gpui::relative(1.45))
                                .text_color(theme.text_muted)
                                .child(if self.app.sidebar.filter.is_some() {
                                    "Nothing matches."
                                } else {
                                    "No projects yet. Add one with +, or `wrk add <path>`."
                                }),
                        )
                    }),
            )
    }

    fn render_row(
        &self,
        index: usize,
        row: &SidebarRow,
        selected: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let dimmed = !row.matched;
        let base = div()
            .id(("sidebar-row", index))
            .group("sidebar-row")
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            // Rows keep the height their content gives them: in the
            // scrolling column a flex item would otherwise shrink to fit, so
            // rows packed tighter the more there were instead of scrolling.
            .flex_shrink_0()
            .rounded(px(7.0))
            .cursor_pointer()
            .when(selected, |r| r.bg(theme.selected))
            .when(!selected, |r| r.hover(|s| s.bg(theme.hover)))
            .when(dimmed, |r| r.opacity(0.5))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let key = row.key();
                    move |this, e: &MouseDownEvent, _, cx| {
                        this.app.focus = Focus::Projects;
                        this.app.sidebar.state.select(Some(index));
                        if crate::platform::is_context_click(e) {
                            // Ctrl+click on a Mac: the row's context menu.
                            this.open_menu(row_target(key.clone()), e.position, Vec::new(), cx);
                            return;
                        }
                        if e.click_count >= 2 {
                            wrk::frontend::open_selected(&mut this.app, this.body);
                            this.app.refresh_sidebar();
                        }
                        cx.notify();
                    }
                }),
            )
            .on_mouse_down(MouseButton::Right, {
                let key = row.key();
                cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                    this.app.focus = Focus::Projects;
                    this.app.sidebar.state.select(Some(index));
                    this.open_menu(row_target(key.clone()), e.position, Vec::new(), cx);
                })
            });

        if row.heading {
            return base
                .mt(px(10.0))
                .px(px(8.0))
                .h(px(26.0))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text_muted)
                        .child(row.label.clone()),
                )
                .when_some(row.note.clone(), |r, note| {
                    r.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(if note.starts_with('⚠') {
                                theme.ink.red
                            } else {
                                theme.text_faint
                            })
                            .child(note),
                    )
                })
                .child(div().flex_1())
                .child(
                    div()
                        .id(("group-add", index))
                        .size(px(20.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.0))
                        .hover(|s| s.bg(theme.hover))
                        .child(
                            svg()
                                .path("icons/plus.svg")
                                .size(px(14.0))
                                .text_color(theme.text_muted),
                        )
                        .tooltip(tooltip(
                            if row.group == SidebarGroup::LOCAL {
                                "Add project"
                            } else {
                                "Create in this group"
                            },
                            theme,
                        ))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.app.focus = Focus::Projects;
                            wrk::frontend::add_in_group(&mut this.app, index);
                            this.app.refresh_sidebar();
                            cx.notify();
                        })),
                )
                .into_any_element();
        }

        match &row.session {
            None => {
                // A project: a dot summarising its sessions, its name, a note.
                let status = self.project_status(row);
                let active =
                    self.app.active_project_name.as_deref() == Some(row.project_name.as_str());
                base.mt(px(2.0))
                    .px(px(8.0))
                    .h(px(30.0))
                    .child(status_dot(status, theme))
                    .child(
                        div()
                            // With a plugin's note the name keeps its width
                            // and the note takes what's left, so it's cut first.
                            .map(|d| {
                                if row.listed_note.is_some() {
                                    d.flex_initial()
                                } else {
                                    d.flex_1()
                                }
                            })
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(14.0))
                            .font_weight(if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if row.loaded {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .child(row.label.clone()),
                    )
                    .when_some(row.note.clone(), |r, note| {
                        r.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .text_color(theme.text_faint)
                                .child(note),
                        )
                    })
                    .when_some(row.listed_note.clone(), |r, note| {
                        // A listing plugin's note for the project, dimmed.
                        r.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.5))
                                .text_color(theme.text_faint)
                                .child(note),
                        )
                    })
                    .into_any_element()
            }
            Some((tab, info)) => {
                let icon = match info.kind {
                    SessionKind::Markdown => svg()
                        .path("icons/doc.svg")
                        .size(px(13.0))
                        .flex_shrink_0()
                        .text_color(theme.text_faint)
                        .into_any_element(),
                    SessionKind::Agent(status) => {
                        status_dot(status, theme).size(px(7.0)).into_any_element()
                    }
                };
                base.pl(px(if info.nested { 42.0 } else { 26.0 }))
                    .pr(px(8.0))
                    .h(px(26.0))
                    .when(info.active && !selected, |r| r.bg(theme.track))
                    .child(icon)
                    .child(
                        div()
                            // With a note the name keeps its width and the
                            // note takes what's left, so the note is cut first.
                            .map(|d| {
                                if info.note.is_some() {
                                    d.flex_initial()
                                } else {
                                    d.flex_1()
                                }
                            })
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(13.0))
                            .text_color(if row.loaded {
                                theme.text
                            } else {
                                theme.text_muted
                            })
                            .when(info.active, |d| d.font_weight(FontWeight::MEDIUM))
                            .child(info.name.clone()),
                    )
                    .when_some(info.note.clone(), |r, note| {
                        // A listing plugin's note for the session, dimmed.
                        r.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.0))
                                .text_color(theme.text_faint)
                                .child(note),
                        )
                    })
                    .when_some(info.inbox.filter(|m| m.count > 0), |r, m| {
                        let glyph = if m.permission { "⚠" } else { "?" };
                        r.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.ink.red)
                                .child(if m.count > 1 {
                                    format!("{glyph}{}", m.count)
                                } else {
                                    glyph.to_string()
                                }),
                        )
                    })
                    .when_some(info.pr, |r, pr| {
                        r.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(urgency_ink(pr.urgency, theme))
                                .child(if pr.count > 1 {
                                    format!("⇡{}", pr.count)
                                } else {
                                    "⇡".to_string()
                                }),
                        )
                    })
                    // A loaded project's tab closes from its row; a persisted
                    // session of an unopened project has no tab to close.
                    .when(row.loaded, |r| {
                        let target = wrk::menu::MenuTarget::Session(row.project_name.clone(), *tab);
                        r.child(
                            close_tab_button(("row-close", index), "sidebar-row", false, theme)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    cx.stop_propagation();
                                    wrk::frontend::close_tab(&mut this.app, &target, this.body);
                                    this.app.refresh_sidebar();
                                    cx.notify();
                                })),
                        )
                    })
                    .into_any_element()
            }
        }
    }

    /// The most pressing status among a project's sessions (needs you, then
    /// working, then ready).
    fn project_status(&self, row: &SidebarRow) -> ProjectStatus {
        let rank = |s: ProjectStatus| match s {
            ProjectStatus::Attention => 3,
            ProjectStatus::Busy => 2,
            ProjectStatus::Waiting => 1,
            ProjectStatus::None => 0,
        };
        self.app
            .sidebar
            .rows
            .iter()
            .filter(|r| r.project_name == row.project_name && r.group == row.group)
            .filter_map(|r| match r.session.as_ref()?.1.kind {
                SessionKind::Agent(s) => Some(s),
                SessionKind::Markdown => None,
            })
            .max_by_key(|s| rank(*s))
            .unwrap_or(ProjectStatus::None)
    }

    /// The sidebar's right edge, to drag: placed over the boundary as the
    /// body row's last child (see [`crate::chrome::resize_handle`]).
    pub fn render_sidebar_edge(&self, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let dragging = matches!(self.drag, Some(Drag::SidebarEdge));
        let width = f32::from(self.app.sidebar_width.max(wrk::SIDEBAR_MIN_WIDTH)) * SIDEBAR_COLUMN;
        crate::chrome::resize_handle("sidebar-edge", dragging, theme)
            .left(px(width))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.drag = Some(Drag::SidebarEdge);
                }),
            )
    }
}

pub fn caret(theme: &Theme) -> impl IntoElement {
    div().w(px(1.5)).h(px(15.0)).ml(px(1.0)).bg(theme.text)
}
