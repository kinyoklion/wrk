//! Context menus: a right-click anywhere opens the core's menu for what's
//! under the pointer (`wrk::menu`), drawn here as a popover at the pointer.
//! The core builds the items and runs the chosen one; keys (↑/↓, Enter, Esc)
//! go through the TUI's modal handler. Terminals add the window's own Copy
//! and Paste first, which the core hands back to run here.

use gpui::{
    AnyElement, Context, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    div, prelude::*, px,
};
use wrk::menu::{ContextMenu, MenuCommand, MenuItem, MenuTarget};
use wrk::pane::Focus;
use wrk::ui::ModalState;
use wrk::ui::projects::RowKey;

use crate::chrome::popover_shadow;
use crate::shortcuts::Command;
use crate::theme::{Panel, Theme};
use crate::workspace::{PaneTarget, Workspace};

const WIDTH: f32 = 248.0;
const ITEM_HEIGHT: f32 = 28.0;
const RULE_HEIGHT: f32 = 9.0;
const PADDING: f32 = 5.0;

const COPY: &str = "copy";
const PASTE: &str = "paste";
const DOC_WIDTH: &str = "document-width";

/// The target a sidebar row stands for.
pub fn row_target(key: RowKey) -> MenuTarget {
    match key {
        RowKey::Group(id) => MenuTarget::Group(id),
        RowKey::Project(key) => MenuTarget::Project(key),
        RowKey::Session(key, tab) => MenuTarget::Session(key, tab),
    }
}

/// The menu's size, for keeping it inside the window.
fn menu_height(menu: &ContextMenu) -> f32 {
    let rules = menu.items.iter().skip(1).filter(|i| i.separated).count();
    menu.items.len() as f32 * ITEM_HEIGHT + rules as f32 * RULE_HEIGHT + PADDING * 2.0 + 2.0
}

impl Workspace {
    /// Open the menu for `target` at `position` (window coordinates).
    pub fn open_menu(
        &mut self,
        target: MenuTarget,
        position: Point<Pixels>,
        first: Vec<MenuItem>,
        cx: &mut Context<Self>,
    ) {
        if self.app.open_context_menu_with(target, None, first) {
            self.menu_at = Some(position);
        }
        cx.notify();
    }

    /// A right-click in a terminal: Copy and Paste, then the pane's items.
    pub fn open_terminal_menu(
        &mut self,
        target: PaneTarget,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(focus) = target.focus() else {
            return;
        };
        let selected = self
            .pane(target)
            .and_then(|p| p.selection_text())
            .is_some_and(|t| !t.is_empty());
        // The hints are the scheme's chords: ⌘C / ⌘V on a Mac.
        let scheme = self.config.shortcuts;
        let hint = |cmd: Command| cmd.label(scheme).unwrap_or_default();
        let mut first = Vec::new();
        if selected {
            first.push(
                MenuItem::new("Copy", MenuCommand::Frontend(COPY)).hint(hint(Command::EditCopy)),
            );
        }
        first.push(
            MenuItem::new("Paste", MenuCommand::Frontend(PASTE)).hint(hint(Command::EditPaste)),
        );
        self.open_menu(MenuTarget::Pane(focus), position, first, cx);
    }

    /// A right-click in a document tab.
    pub fn open_document_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.app.focus = Focus::Claude;
        let label = if self.config.document_full_width {
            "Page width"
        } else {
            "Full width"
        };
        let first = vec![MenuItem::new(label, MenuCommand::Frontend(DOC_WIDTH)).hint("w")];
        self.open_menu(MenuTarget::Pane(Focus::Claude), position, first, cx);
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        self.menu_at = None;
        match self.app.pick_menu_item(index, self.body) {
            Some(MenuCommand::Frontend(COPY)) => self.copy_selection(cx),
            Some(MenuCommand::Frontend(PASTE)) => self.paste_clipboard(cx),
            Some(MenuCommand::Frontend(DOC_WIDTH)) => self.toggle_document_width(cx),
            _ => {}
        }
        self.app.refresh_sidebar();
        cx.notify();
    }

    pub fn render_context_menu(
        &self,
        menu: &ContextMenu,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let at = self.menu_at.unwrap_or_default();
        let viewport = self.viewport;
        let height = menu_height(menu);
        let x = f32::from(at.x)
            .min(f32::from(viewport.width) - WIDTH - 4.0)
            .max(4.0);
        let y = if f32::from(at.y) + height > f32::from(viewport.height) - 4.0 {
            // Open upward when there's no room below.
            (f32::from(at.y) - height).max(4.0)
        } else {
            f32::from(at.y)
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, item) in menu.items.iter().enumerate() {
            if item.separated && i > 0 {
                rows.push(
                    div()
                        .h(px(RULE_HEIGHT))
                        .flex()
                        .items_center()
                        .px(px(6.0))
                        .child(div().h(px(1.0)).w_full().bg(theme.edge))
                        .into_any_element(),
                );
            }
            let selected = i == menu.selected;
            rows.push(
                div()
                    .id(("menu-item", i))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(12.0))
                    .h(px(ITEM_HEIGHT))
                    .px(px(10.0))
                    .rounded(px(6.0))
                    .cursor_pointer()
                    // The popover is as light as `selected`: use the track.
                    .when(selected, |r| r.bg(theme.track))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(item.label.clone()),
                    )
                    .when_some(item.hint.clone(), |r, hint| {
                        r.child(
                            div()
                                .flex_shrink_0()
                                .text_size(px(11.5))
                                .text_color(theme.text_faint)
                                .child(hint),
                        )
                    })
                    .on_mouse_move(cx.listener(move |this, _: &MouseMoveEvent, _, cx| {
                        if let Some(ModalState::ContextMenu(m)) = this.app.modal.as_mut()
                            && m.selected != i
                        {
                            m.selected = i;
                            cx.notify();
                        }
                    }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_up(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.pick(i, cx)),
                    )
                    .into_any_element(),
            );
        }

        let dismiss = |this: &mut Workspace,
                       _: &MouseDownEvent,
                       _: &mut gpui::Window,
                       cx: &mut Context<Workspace>| {
            if matches!(this.app.modal, Some(ModalState::ContextMenu(_))) {
                this.app.modal = None;
            }
            this.menu_at = None;
            cx.notify();
        };

        div()
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .child(
                // Any click outside closes it, as menus do.
                div()
                    .id("menu-backdrop")
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                    .on_mouse_down(MouseButton::Left, cx.listener(dismiss))
                    .on_mouse_down(MouseButton::Right, cx.listener(dismiss))
                    .on_mouse_down(MouseButton::Middle, cx.listener(dismiss)),
            )
            .child(
                div()
                    .id("context-menu")
                    .occlude()
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(WIDTH))
                    .flex()
                    .flex_col()
                    .p(px(PADDING))
                    .rounded(px(10.0))
                    .bg(theme.panel(Panel::Dialogs))
                    .border_1()
                    .border_color(theme.popover_edge)
                    .shadow(popover_shadow(theme))
                    .text_size(px(13.0))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme.text)
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    .children(rows),
            )
            .into_any_element()
    }
}
