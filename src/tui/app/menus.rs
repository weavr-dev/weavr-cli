//! The menus of a pane, a tab and a workspace.

use std::path::Path;

use weavr_client::Held;
use weavr_types::Scope;
use weavr_types::{PaneId, SessionId, workspace_key};

use super::{App, folder_name};
use crate::ipc::ShareWhat;
use crate::tui::closing::Closing;
use crate::tui::keys::TuiCommand;
use crate::tui::overlay::{Action, Item, Overlay, Panel};

impl App {
    pub(in crate::tui) fn item(&self, key: &str, action: Action) -> Item {
        Item::new(self.texts.get(key), action)
    }

    pub(in crate::tui) fn menu(at: (u16, u16), title: String, items: Vec<Item>) -> Overlay {
        Overlay::Panel(Panel {
            at: Some(at),
            title,
            items,
            ..Panel::default()
        })
    }

    pub(in crate::tui) fn pane_menu(&self, pane: PaneId, at: (u16, u16)) -> Overlay {
        let session = self
            .session_in(pane)
            .filter(|id| self.running(id).is_some())
            .cloned();
        let mut items = self.restart_items(pane);
        if let Some(id) = &session {
            items.push(self.item("tui.menu.paste", Action::Paste(id.clone())));
        }
        items.push(self.item("tui.menu.split_side", Action::SplitSide(pane)));
        items.push(self.item("tui.menu.split_stacked", Action::SplitStacked(pane)));
        items.push(self.item("tui.menu.new_terminal", Action::NewTerminal(pane)));
        if let Some(id) = &session {
            items.push(self.item("tui.menu.rename_session", Action::RenameSession(id.clone())));
            items.push(self.item("tui.menu.describe", Action::DescribeSession(id.clone())));
        }
        if let Some(id) = &session {
            items.push(self.share_item(Some(id), &self.folder_of(id)));
            items.extend(self.stop_sharing(self.shares.of_session(id.as_str())));
        }
        if self.session_in(pane).is_some() {
            items.push(self.item("tui.cmd.find", Action::Do(TuiCommand::Find)));
        }
        items.push(self.item("tui.menu.new_tab", Action::NewTab));
        let close = Action::ClosePane(pane);
        let close_text = match session {
            Some(_) => "tui.menu.close_pane",
            None => "tui.menu.close_ended",
        };
        items.push(self.item(close_text, close).apart());
        if session.is_some() {
            let away = Action::ToBackground(Closing::Pane(pane));
            items.push(self.item("tui.menu.background", away));
        }
        if self.ended_in(pane).is_some() {
            items.extend(self.close_ended_item());
        }
        if let Some(id) = &session {
            items.push(self.item("tui.menu.terminate", Action::AskTerminate(id.clone())));
        }
        let named = |id| Some(self.full_name(id, self.alias_of(id)?));
        let title = self.session_in(pane).and_then(named);
        App::menu(at, title.unwrap_or_default(), items)
    }

    /// "Share…" for a session or a workspace; the window can also widen it from there.
    pub(super) fn share_item(&self, session: Option<&SessionId>, folder: &Path) -> Item {
        let key = workspace_key(folder);
        let known = self.workspaces.iter();
        let mut known = known.enumerate().map(|(i, w)| (i, workspace_key(&w.path)));
        let name = known
            .find(|(_, k)| *k == key)
            .map_or_else(|| folder_name(folder), |(i, _)| self.workspace_name(i));
        let workspace = self.texts.fmt("grant.workspace", &[("name", &name)]);
        let mut places = Vec::new();
        if let Some(id) = session {
            let alias = self.alias_of(id).unwrap_or_default().to_owned();
            places.push((ShareWhat::Session(id.to_string()), alias));
        }
        places.push((ShareWhat::Workspace(folder.to_path_buf()), workspace));
        places.push((ShareWhat::Device, self.texts.get("grant.device")));
        self.item("tui.menu.share", Action::OpenShare(places))
    }

    /// The menu's ways to end sharing (C-6): each grant that reaches the place, with whom it
    /// is and how far it goes, since ending a wide one ends it everywhere.
    pub(in crate::tui) fn stop_sharing(&self, grants: Vec<&Held>) -> Vec<Item> {
        let item = |g: &Held| {
            let (who, place) = self.grant_words(g);
            let key = match g.scope() {
                Some(Scope::Workspace(_)) => "tui.menu.stop_workspace",
                Some(Scope::Device) => "tui.menu.stop_device",
                _ => "tui.menu.stop_sharing",
            };
            let action = Action::StopSharing {
                grant: g.id.clone(),
                about: format!("{place} ({who})"),
            };
            Item::new(self.texts.fmt(key, &[("who", &who)]), action)
        };
        grants.into_iter().map(item).collect()
    }

    pub(super) fn tab_menu(&self, index: usize, at: (u16, u16)) -> Overlay {
        let mut items = vec![
            self.item("tui.menu.new_tab", Action::NewTab),
            self.item("tui.menu.rename_tab", Action::RenameTab(index)),
        ];
        items.extend(self.move_tab_items(index));
        // The session the tab is worked in is the one meant.
        let focus = self.layout.tabs.get(index).map(|t| t.focus);
        let session = focus.and_then(|pane| self.session_in(pane)).cloned();
        if let Some(id) = session.filter(|id| self.running(id).is_some()) {
            items.push(self.share_item(Some(&id), &self.folder_of(&id)));
            items.extend(self.stop_sharing(self.shares.of_session(id.as_str())));
        }
        items.push(
            self.item("tui.menu.close_tab", Action::CloseTab(index))
                .apart(),
        );
        let tab = self.tab_closing(index);
        if let Some(tab) = tab.filter(|_| !self.running_in_tab(index).is_empty()) {
            items.push(self.item("tui.menu.background", Action::ToBackground(tab)));
        }
        App::menu(at, self.tab_label(index), items)
    }

    pub(in crate::tui) fn running_in_tab(&self, index: usize) -> Vec<SessionId> {
        let mut shown = Vec::new();
        if let Some(tab) = self.layout.tabs.get(index) {
            shown.extend(tab.root.sessions());
        }
        let running = shown.into_iter().filter(|id| self.running(id).is_some());
        running.cloned().collect()
    }

    pub(super) fn workspace_menu(&self, index: usize, at: (u16, u16)) -> Option<Overlay> {
        let path = self.workspaces.get(index)?.path.clone();
        let open = self.is_open(&path);
        let mut items = Vec::new();
        if !open {
            items.push(self.item(
                "tui.menu.open_workspace",
                Action::OpenWorkspace(path.clone()),
            ));
        }
        items.push(self.item("tui.menu.new_workspace", Action::NewWorkspace));
        items.push(self.item(
            "tui.menu.rename_workspace",
            Action::RenameWorkspace(path.clone()),
        ));
        items.extend(self.move_workspace_items(index));
        items.push(self.share_item(None, &path));
        items.extend(self.stop_sharing(self.shares.of_workspace(&workspace_key(&path))));
        // Taking the open one off the list shows another, so there must be another.
        if !open || self.workspaces.len() > 1 {
            let forget = Action::ForgetWorkspace(path);
            items.push(self.item("tui.menu.forget_workspace", forget).apart());
        }
        Some(App::menu(at, self.workspace_name(index), items))
    }

    pub(in crate::tui) fn hidden_menu(&self, id: SessionId, at: (u16, u16)) -> Overlay {
        let title = self.full_name(&id, self.alias_of(&id).unwrap_or_default());
        let mut items = vec![
            self.item("tui.menu.show_session", Action::ShowSession(id.clone())),
            self.item("tui.menu.rename_session", Action::RenameSession(id.clone())),
            self.item("tui.menu.describe", Action::DescribeSession(id.clone())),
        ];
        items.push(self.share_item(Some(&id), &self.folder_of(&id)));
        items.extend(self.stop_sharing(self.shares.of_session(id.as_str())));
        let terminate = Action::AskTerminate(id);
        items.push(self.item("tui.menu.terminate", terminate).apart());
        App::menu(at, title, items)
    }

    /// Every workspace in one window, for the keyboard and for lists too long for the column.
    pub(super) fn workspace_list(&self) -> Overlay {
        let open = self.open_workspace();
        let mut items: Vec<Item> = (0..self.workspaces.len())
            .map(|i| {
                let action = Action::OpenWorkspace(self.workspaces[i].path.clone());
                Item::new(self.workspace_name(i), action).marked(i == open)
            })
            .collect();
        items.push(self.item("tui.menu.new_workspace", Action::NewWorkspace));
        Overlay::Panel(Panel {
            title: self.labels.workspaces.clone(),
            items,
            selected: open,
            ..Panel::default()
        })
    }
}
