//! Colours of the interface's own parts (session-4 W-12), by role. Session screens keep theirs.
//!
//! A theme with colours of its own paints its background wherever the interface writes words, so
//! that its contrast is known. The `terminal` theme does not know what it is drawn on: words keep
//! the terminal's own colour and only signs and lines are coloured.

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// Stable name in the settings file; its label is `tui.theme.<id>` in the catalog.
    pub id: &'static str,
    /// Behind the top line, the left column and the borders of the panes.
    pub base: Color,
    /// Behind the status bar, windows and cards.
    pub raised: Color,
    /// Behind the selected row.
    pub select: Color,
    pub text: Color,
    /// Secondary words.
    pub muted: Color,
    /// Lines, never words.
    pub border: Color,
    /// The focused pane, buttons, the open tab and `✓`.
    pub accent: Color,
    /// `…` and `&`.
    pub working: Color,
    /// `!`, the question card, consequences.
    pub warning: Color,
    /// `●` shared, ending a program.
    pub danger: Color,
    /// Words on `accent`, `warning` or `danger`.
    pub on_fill: Color,
}

const fn rgb(hex: u32) -> Color {
    let [_, r, g, b] = hex.to_be_bytes();
    Color::Rgb(r, g, b)
}

/// Behind the sign that a browser is connected, the same in every theme: as `danger` has to be
/// read on a dark ground, it is pale there, and this is to be seen as red.
const RECORDING: Color = rgb(0xC8_1E1E);

/// Drawn with the terminal's own colours; also what is drawn while the background is unknown.
const TERMINAL: Theme = Theme {
    id: "terminal",
    base: Color::Reset,
    raised: Color::Reset,
    select: Color::Reset,
    text: Color::Reset,
    muted: Color::Reset,
    border: Color::DarkGray,
    accent: Color::Green,
    working: Color::Cyan,
    warning: Color::Yellow,
    danger: Color::Red,
    on_fill: Color::Reset,
};

pub const THEMES: [Theme; 5] = [
    TERMINAL,
    Theme {
        id: "weavr",
        base: rgb(0x0B_1A1D),
        raised: rgb(0x12_292D),
        select: rgb(0x16_4043),
        text: rgb(0xE6_F4F1),
        muted: rgb(0x8F_B0AE),
        border: rgb(0x46_7075),
        accent: rgb(0x5C_F2C2),
        working: rgb(0x00_D8DA),
        warning: rgb(0xFF_C46B),
        danger: rgb(0xFF_8A80),
        on_fill: rgb(0x06_201B),
    },
    Theme {
        id: "night",
        base: rgb(0x1A_1B26),
        raised: rgb(0x29_2E42),
        select: rgb(0x2E_3450),
        text: rgb(0xC0_CAF5),
        muted: rgb(0x9A_A3C7),
        border: rgb(0x62_6C96),
        accent: rgb(0x8F_B4FF),
        working: rgb(0x8F_B4FF),
        warning: rgb(0xE0_AF68),
        danger: rgb(0xFF_9EAE),
        on_fill: rgb(0x1A_1B26),
    },
    Theme {
        id: "light",
        base: rgb(0xF4_FAF8),
        raised: rgb(0xE3_F0EC),
        select: rgb(0xBF_E3DA),
        text: rgb(0x10_302C),
        muted: rgb(0x48_635F),
        border: rgb(0x6F_938B),
        accent: rgb(0x00_6B5E),
        working: rgb(0x00_666E),
        warning: rgb(0x8A_4B00),
        danger: rgb(0xB4_2318),
        on_fill: rgb(0xFF_FFFF),
    },
    Theme {
        id: "contrast",
        base: rgb(0x00_0000),
        raised: rgb(0x1C_1C1C),
        select: rgb(0x00_4A6E),
        text: rgb(0xFF_FFFF),
        muted: rgb(0xD0_D0D0),
        border: rgb(0x9A_9A9A),
        accent: rgb(0x80_D8FF),
        working: rgb(0x80_D8FF),
        warning: rgb(0xFF_E066),
        danger: rgb(0xFF_B0A8),
        on_fill: rgb(0x00_0000),
    },
];

/// What the terminal can show, or was asked to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colours {
    Full,
    /// Fewer than 16 million: the values of the other themes would come out as something else.
    Few,
    /// `NO_COLOR`.
    None,
}

impl Colours {
    /// By the environment of the terminal.
    pub fn of(windows: bool, var: impl Fn(&str) -> Option<String>) -> Colours {
        let is = |name: &str, wanted: &[&str]| {
            var(name).is_some_and(|value| wanted.contains(&value.as_str()))
        };
        if var("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            return Colours::None;
        }
        let full = windows || is("COLORTERM", &["truecolor", "24bit"]);
        let full = full || var("WT_SESSION").is_some();
        match full && !is("TERM_PROGRAM", &["Apple_Terminal"]) {
            true => Colours::Full,
            false => Colours::Few,
        }
    }
}

/// The choice that looks at the terminal: no theme of its own. Used until another is chosen.
pub const AUTO: &str = "auto";

/// All that can be chosen, by id.
pub fn choices() -> impl Iterator<Item = &'static str> {
    std::iter::once(AUTO).chain(THEMES.iter().map(|t| t.id))
}

/// The theme that goes with a terminal drawn on `background`; the terminal's own colours
/// while that is not known.
pub fn automatic(background: Option<[u8; 3]>) -> Theme {
    match background {
        None => Theme::default(),
        Some(colour) if luminance(colour) > 0.4 => Theme::named("light"),
        Some(_) => Theme::named("weavr"),
    }
}

/// WCAG relative luminance.
fn luminance([r, g, b]: [u8; 3]) -> f64 {
    let part = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.03928 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * part(r) + 0.7152 * part(g) + 0.0722 * part(b)
}

impl Default for Theme {
    fn default() -> Theme {
        TERMINAL
    }
}

impl Theme {
    /// The theme called `id`; the default for a name this version does not know.
    pub fn named(id: &str) -> Theme {
        THEMES.into_iter().find(|t| t.id == id).unwrap_or_default()
    }

    /// Whether it leaves the background, and with it the colour of words, to the terminal.
    pub(super) fn plain(&self) -> bool {
        self.base == Color::Reset
    }

    /// Words in `colour`; in the terminal's own colour where the background is unknown.
    fn words(&self, colour: Color) -> Style {
        Style::default().fg(if self.plain() { Color::Reset } else { colour })
    }

    /// `colour` as a background, or reversed where the terminal's own are used.
    fn fill(&self, colour: Color) -> Style {
        let style = Style::default().add_modifier(Modifier::BOLD);
        if self.plain() {
            return style.add_modifier(Modifier::REVERSED);
        }
        style.bg(colour).fg(self.on_fill)
    }

    /// Under the top line, the left column and the panes' borders.
    pub fn base(&self) -> Style {
        Style::default().bg(self.base).fg(self.text)
    }

    /// Under windows and cards.
    pub fn raised(&self) -> Style {
        Style::default().bg(self.raised).fg(self.text)
    }

    /// The row chosen in a window.
    pub fn selected(&self) -> Style {
        let style = Style::default().add_modifier(Modifier::BOLD);
        if self.plain() {
            return style.add_modifier(Modifier::REVERSED);
        }
        style.bg(self.select).fg(self.text)
    }

    /// The row of the terminal that has the keyboard. It is there all the time, so it is only
    /// bold where the background is unknown; its sign says the rest.
    pub fn here(&self) -> Style {
        let style = Style::default().add_modifier(Modifier::BOLD);
        if self.plain() {
            return style;
        }
        style.bg(self.select).fg(self.text)
    }

    /// Buttons and other words that lead somewhere.
    pub fn accent(&self) -> Style {
        self.words(self.accent)
    }

    pub fn muted(&self) -> Style {
        if self.plain() {
            return Style::default().add_modifier(Modifier::DIM);
        }
        self.words(self.muted)
    }

    pub fn warning(&self) -> Style {
        self.words(self.warning).add_modifier(Modifier::BOLD)
    }

    pub fn danger(&self) -> Style {
        self.words(self.danger).add_modifier(Modifier::BOLD)
    }

    pub fn border(&self) -> Style {
        Style::default().fg(self.border)
    }

    /// The border of the focused pane and of windows.
    pub fn focus(&self) -> Style {
        Style::default().fg(if self.plain() {
            self.working
        } else {
            self.accent
        })
    }

    /// The border of a card that wants its owner.
    pub fn warning_line(&self) -> Style {
        Style::default().fg(self.warning)
    }

    /// `✓`.
    pub fn done_sign(&self) -> Style {
        let style = Style::default().fg(self.accent);
        style.add_modifier(Modifier::BOLD)
    }

    /// `…` and `&`.
    pub fn working_sign(&self) -> Style {
        Style::default().fg(self.working)
    }

    /// `!`.
    pub fn warning_sign(&self) -> Style {
        let style = Style::default().fg(self.warning);
        style.add_modifier(Modifier::BOLD)
    }

    /// `●`: shared with teammates, like a recording light.
    pub fn shared(&self) -> Style {
        let style = Style::default().fg(self.danger);
        style.add_modifier(Modifier::BOLD)
    }

    /// The open tab and the buttons of a card.
    pub fn accent_fill(&self) -> Style {
        self.fill(self.accent)
    }

    /// A tab that is not open. Where the terminal's own colours are used its edges say it.
    pub fn tab(&self) -> Style {
        if self.plain() {
            return Style::default();
        }
        Style::default().bg(self.select).fg(self.text)
    }

    /// The sign that a browser is connected.
    pub fn recording(&self) -> Style {
        if self.plain() {
            return self.fill(self.danger);
        }
        let style = Style::default().bg(RECORDING).fg(rgb(0xFF_FFFF));
        style.add_modifier(Modifier::BOLD)
    }

    pub fn bar(&self) -> Style {
        if self.plain() {
            return Style::default().add_modifier(Modifier::REVERSED);
        }
        self.raised()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]
    use super::*;

    #[test]
    fn an_unknown_theme_name_gives_the_default() {
        assert_eq!(Theme::named("night").id, "night");
        assert_eq!(Theme::named("yok").id, "terminal");
    }

    fn contrast(a: Color, b: Color) -> f64 {
        let of = |colour| match colour {
            Color::Rgb(r, g, b) => luminance([r, g, b]),
            _ => panic!("{colour:?} is not a colour of our own"),
        };
        let (a, b) = (of(a), of(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn every_word_can_be_read_on_every_background_it_is_written_on() {
        assert!((contrast(rgb(0xFF_FFFF), rgb(0)) - 21.0).abs() < 0.01);
        for t in THEMES.iter().filter(|t| !t.plain()) {
            let words = [t.text, t.muted, t.accent, t.working, t.warning, t.danger];
            let on_ours = words
                .iter()
                .flat_map(|w| [t.base, t.raised, t.select].map(|b| (*w, b)));
            let on_fills = [t.accent, t.warning, t.danger].map(|b| (t.on_fill, b));
            for (word, back) in on_ours.chain(on_fills) {
                let found = contrast(word, back);
                assert!(found >= 4.5, "{}: {word:?} on {back:?}: {found:.2}", t.id);
            }
            let sign = t.recording();
            assert!(contrast(sign.fg.unwrap(), sign.bg.unwrap()) >= 4.5);
            let line = contrast(t.border, t.base);
            assert!(line >= 3.0, "{}: lines {line:.2}", t.id);
        }
    }

    #[test]
    fn automatic_colours_go_with_the_background() {
        for (background, id) in [
            (None, "terminal"),
            (Some([0, 0, 0]), "weavr"),
            (Some([0x1e, 0x1e, 0x2e]), "weavr"),
            (Some([255, 255, 255]), "light"),
            (Some([0xfd, 0xf6, 0xe3]), "light"),
        ] {
            assert_eq!(automatic(background).id, id, "{background:?}");
        }
    }

    #[test]
    fn the_terminals_own_theme_colours_no_word() {
        let t = Theme::named("terminal");
        for (name, style) in [
            ("base", t.base()),
            ("raised", t.raised()),
            ("selected", t.selected()),
            ("accent", t.accent()),
            ("muted", t.muted()),
            ("warning", t.warning()),
            ("danger", t.danger()),
            ("bar", t.bar()),
            ("open tab", t.accent_fill()),
            ("browser sign", t.recording()),
        ] {
            let coloured = |c: Option<Color>| c.is_some_and(|c| c != Color::Reset);
            assert!(!coloured(style.fg) && !coloured(style.bg), "{name}");
        }
    }

    #[test]
    fn a_terminal_with_few_colours_or_none_is_told_by_its_environment() {
        let of = |windows, set: &[(&str, &str)]| {
            Colours::of(windows, |name| {
                let found = set.iter().find(|(n, _)| *n == name);
                found.map(|(_, v)| (*v).to_owned())
            })
        };
        assert_eq!(of(true, &[]), Colours::Full);
        assert_eq!(of(false, &[]), Colours::Few);
        for (name, value, found) in [
            ("COLORTERM", "truecolor", Colours::Full),
            ("COLORTERM", "24bit", Colours::Full),
            ("COLORTERM", "yes", Colours::Few),
            ("WT_SESSION", "1", Colours::Full),
        ] {
            assert_eq!(of(false, &[(name, value)]), found, "{name}={value}");
        }
        let apple = ("TERM_PROGRAM", "Apple_Terminal");
        assert_eq!(
            of(false, &[("COLORTERM", "truecolor"), apple]),
            Colours::Few
        );
        assert_eq!(of(true, &[("NO_COLOR", "1")]), Colours::None);
        assert_eq!(of(true, &[("NO_COLOR", "")]), Colours::Full, "not set");
    }
}
