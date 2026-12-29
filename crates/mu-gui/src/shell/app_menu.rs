use super::*;
use crate::menus::{MENUS, System, Target};

pub(super) struct AppMenu {
    pub scroll: gpui::ScrollHandle,
    previous: Option<FocusHandle>,
    _keys: Subscription,
    pub group: Option<usize>,
    pub selected: usize,
}

pub(super) struct MenuEntry {
    pub label: &'static str,
    pub hint: String,
    pub separator: bool,
    pub checked: bool,
    pub group: Option<usize>,
    target: Option<Target>,
}

impl Shell {
    pub(super) fn compact_menu(window: &Window) -> bool {
        f32::from(window.viewport_size().width) / crate::zoom::factor(window) <= 520.0
    }

    pub(super) fn menu_entries(&self, cx: &App) -> Vec<MenuEntry> {
        let Some(group) = self.app_menu.as_ref().and_then(|m| m.group) else {
            return MENUS
                .iter()
                .enumerate()
                .map(|(i, m)| MenuEntry {
                    label: m.title,
                    hint: String::new(),
                    separator: false,
                    checked: false,
                    group: Some(i),
                    target: None,
                })
                .collect();
        };
        let marks = self.menu_marks(cx);
        MENUS[group]
            .items
            .iter()
            .filter_map(|item| {
                let mut checked = item.is_checked(&marks);
                let hint = match item.target {
                    Target::System(System::Hide | System::HideOthers | System::ShowAll) => return None,
                    Target::Key(ctx, name) => {
                        if ctx == "pr"
                            && let Some(methods) = marks.methods
                            && let Some((i, (_, method))) =
                                menus::METHODS.iter().enumerate().find(|(_, (n, _))| *n == name)
                        {
                            if !methods.allowed[i] {
                                return None;
                            }
                            checked = methods.selected == Some(*method);
                        }
                        mu_front::keymap::all()
                            .find(|b| (b.ctx, b.name) == (ctx, name))
                            .map_or_else(String::new, |b| keys::primary(&self.km, b))
                    }
                    _ => String::new(),
                };
                Some(MenuEntry {
                    label: item.label,
                    hint,
                    separator: item.separator,
                    checked,
                    group: None,
                    target: Some(item.target),
                })
            })
            .collect()
    }

    pub(crate) fn open_menu(&mut self, group: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(menu) = &mut self.app_menu {
            if menu.group == group {
                self.close_menu(window, cx);
                return;
            }
            menu.group = group;
            menu.selected = 0;
            menu.scroll = gpui::ScrollHandle::new();
        } else {
            // Keep navigation out of the composer, then dispatch Edit to the original field.
            let previous = window.focused(cx);
            window.focus(&self.focus, cx);
            let weak = cx.weak_entity();
            let id = window.window_handle().window_id();
            let keys = cx.intercept_keystrokes(move |ev, window, cx| {
                if window.window_handle().window_id() == id {
                    ux::gone::update(&weak, cx, |this, cx| this.menu_key(&ev.keystroke, window, cx));
                }
            });
            self.app_menu =
                Some(AppMenu { group, selected: 0, scroll: gpui::ScrollHandle::new(), previous, _keys: keys });
            self.refresh(window, cx);
        }
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous = self.app_menu.take().and_then(|m| m.previous);
        self.refresh(window, cx);
        if let Some(previous) = previous {
            previous.focus(window, cx);
        }
        cx.notify();
    }

    pub(super) fn choose_menu(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let entries = self.menu_entries(cx);
        let Some(entry) = entries.get(index) else { return };
        if let Some(target) = entry.target {
            self.close_menu(window, cx);
            match target {
                Target::System(System::Minimize) => window.minimize_window(),
                Target::System(System::FullScreen) => window.toggle_fullscreen(),
                _ => window.dispatch_action(menus::action_of(target).0, cx),
            }
        } else {
            self.open_menu(entry.group, window, cx);
        }
    }

    fn menu_key(&mut self, stroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) {
        use keys::Move::*;
        let Some(key) = keys::key_of(stroke) else { return };
        let Some(menu) = &self.app_menu else { return };
        let (index, group) = (menu.selected, menu.group);
        let motion = keys::motion(&key, false);
        match motion {
            _ if keys::is(&key, Prim::Cancel) || keys::is(&key, Prim::Menu) => self.close_menu(window, cx),
            _ if keys::is(&key, Prim::Submit) || keys::is(&key, Prim::Space) => self.choose_menu(index, window, cx),
            Some(Right) if group.is_none() => self.choose_menu(index, window, cx),
            Some(Left) if Self::compact_menu(window) => self.open_menu(None, window, cx),
            Some(Left | Right) => {
                let delta = if motion == Some(Left) { MENUS.len() - 1 } else { 1 };
                self.open_menu(Some((group.unwrap_or(0) + delta) % MENUS.len()), window, cx);
            }
            Some(Up | Down | Top | Bottom) => {
                let n = self.menu_entries(cx).len();
                let selected = match motion {
                    Some(Top) => 0,
                    Some(Bottom) => n - 1,
                    Some(Up) => (index + n - 1) % n,
                    _ => (index + 1) % n,
                };
                if let Some(menu) = &mut self.app_menu {
                    menu.selected = selected;
                    menu.scroll.scroll_to_item(selected);
                }
                cx.notify();
            }
            _ => {
                self.close_menu(window, cx);
                return;
            }
        }
        cx.stop_propagation();
    }
}
