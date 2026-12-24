//! The settings: one window in which each value is changed where it stands.

use super::app::App;
use super::form::{Does, Form, Row};
use super::keys::TuiCommand;
use super::overlay::{Action, Item, Overlay, Page};
use super::theme::{self, AUTO};
use crate::messages::LANGUAGES;
use crate::team::Overview;

/// The value `at` of a list that goes around, and what leads to its neighbours.
fn around(at: usize, count: usize, action: impl Fn(usize) -> Action) -> Does {
    let count = count.max(1);
    Does::Turn(
        Some(action((at + count - 1) % count)),
        Some(action((at + 1) % count)),
    )
}

impl App {
    /// A row by the key of its name; `about` is the key of what it says while it is chosen.
    fn setting(&self, name: &str, about: &str, value: String, does: Does) -> Row {
        let about = self.texts.get(&format!("tui.settings.about_{about}"));
        Row::new(self.texts.get(name), value, does).about(about)
    }

    fn on_or_off(&self, name: &str, about: &str, on: bool, action: Action) -> Row {
        let value = self
            .texts
            .get(if on { "tui.sound.on" } else { "tui.sound.off" });
        self.setting(
            name,
            about,
            value,
            Does::Turn(Some(action.clone()), Some(action)),
        )
    }

    /// The colours by name. Moving over them shows each one (`show_colours`).
    pub(super) fn colour_items(&self) -> Vec<Item> {
        let now = self.chosen_theme();
        let item = |id: &'static str| {
            let name = self.texts.get(&format!("tui.theme.{id}"));
            Item::new(name, Action::SetTheme(id)).marked(id == now)
        };
        theme::choices().map(item).collect()
    }

    /// Draws with the colours under the choice while their list is open, and with those of the
    /// settings again when it is not.
    pub(super) fn show_colours(&mut self) {
        let shown = match &self.overlay {
            Some(Overlay::Panel(list)) if list.page == Some(Page::Colours) => {
                match list.items.get(list.selected).map(|i| &i.action) {
                    Some(Action::SetTheme(id)) => Some(*id),
                    _ => None,
                }
            }
            _ => None,
        };
        if self.shown_theme != shown {
            self.shown_theme = shown;
            self.colour();
        }
    }

    pub(super) fn settings_form(&self) -> Form {
        let texts = &self.texts;
        let heading = |name: &str| {
            let name = texts.get(&format!("tui.settings.{name}"));
            Row::new(name, String::new(), Does::Heading)
        };
        let opens = |name: &str, value, page| {
            let key = format!("tui.settings.{name}");
            self.setting(&key, name, value, Does::Open(Action::OpenPage(page)))
        };

        let themes: Vec<&'static str> = theme::choices().collect();
        let theme = self.chosen_theme();
        let at = themes.iter().position(|id| *id == theme).unwrap_or(0);
        let colours = around(at, themes.len(), |i| Action::SetTheme(themes[i]));
        let mut colours = self.setting(
            "tui.page.theme",
            "colours",
            texts.get(&format!("tui.theme.{theme}")),
            colours,
        );
        colours.list = Some(Action::OpenPage(Page::Colours));
        if theme == AUTO {
            colours.about = texts.get("tui.settings.about_automatic");
        }

        let at = LANGUAGES.iter().position(|(id, _)| *id == texts.language());
        let at = at.unwrap_or(0);
        let language = around(at, LANGUAGES.len(), |i| Action::SetLanguage(LANGUAGES[i].0));
        let language = self.setting(
            "tui.page.language",
            "language",
            LANGUAGES[at].1.to_owned(),
            language,
        );

        let column = texts.get(match self.settings.no_column {
            true => "tui.settings.hidden",
            false => "tui.settings.shown",
        });
        let toggle = Some(Action::Do(TuiCommand::Column));
        let column = self.setting(
            "tui.settings.column",
            "column",
            column,
            Does::Turn(toggle.clone(), toggle),
        );

        let found = self.installed.as_ref().map_or_else(String::new, |found| {
            texts.fmt("tui.settings.found", &[("count", &found.len().to_string())])
        });
        let team = match (&self.team.account, &self.team.overview) {
            (Some((login, _)), Some(Overview::Team { name, .. })) if !self.team.lost() => {
                format!("{name} · @{login}")
            }
            (Some((login, _)), _) if !self.team.lost() => format!("@{login}"),
            _ => texts.get("tui.settings.no_account"),
        };
        let remote = texts.get(match self.browsers_on() {
            true => "tui.browsers.on",
            false => "tui.browsers.off",
        });

        let mut rows = vec![
            heading("look"),
            colours,
            language,
            column,
            self.on_or_off(
                "tui.f1",
                "f1",
                !self.settings.f1_to_programs,
                Action::ToggleF1,
            ),
            heading("alerts"),
            self.on_or_off(
                "tui.sound",
                "sound",
                !self.settings.quiet,
                Action::ToggleSound,
            ),
            self.on_or_off(
                "tui.messages",
                "messages",
                !self.settings.no_messages,
                Action::ToggleMessages,
            ),
            heading("terminals"),
            self.on_or_off(
                "tui.going_on",
                "going_on",
                !self.settings.stay_stopped,
                Action::ToggleGoingOn,
            ),
            self.on_or_off(
                "tui.ask_closing",
                "ask_closing",
                self.settings.ask_before_closing,
                Action::ToggleAskClosing,
            ),
            heading("agents"),
            self.on_or_off(
                "tui.skill_offer",
                "skill_offer",
                !self.settings.no_skill_offer,
                Action::ToggleSkillOffer,
            ),
            opens("tools", found, Page::Integrations),
            heading("away"),
            opens("team", team, Page::Team),
            opens("remote", remote, Page::Browsers),
        ];
        rows.extend(self.update_rows());
        rows.push(Row::new(
            texts.get("tui.question.close"),
            String::new(),
            Does::Button(Action::Dismiss),
        ));
        Form {
            page: Page::Settings,
            title: texts.get("tui.page.settings"),
            rows,
            selected: 0,
            said: Vec::new(),
            careful: false,
            error: None,
            scroll: 0,
        }
    }
}
