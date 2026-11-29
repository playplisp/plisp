//! Two-line text of a whole shell screen, for transcripts (`calc-host --keys`, H3b key cases).
//! The Calculator is `screen_text`; the menu is `> <focused name>` over `<n>/<total>`; About is its
//! two text lines; Preferences is the focused setting (settings list), the focused text
//! option (Auto Off) or `Menu Line Style` (its options are lines, not names), over `<n>/<total>`.
//! A transition shows where it is going. Off is blank (the Calculator's off view).
use crate::screen_text;
use alloc::format;
use alloc::string::{String, ToString};
use calc_core::view::{AppView, PrefsLevel, ShellView};

pub fn shell_screen_text(view: &ShellView<'_>) -> (String, String) {
    match view {
        ShellView::App { view, .. } => match view {
            AppView::Calculator(v) => screen_text(v),
            AppView::About(a) => (a.lines[0].clone(), a.lines[1].clone()),
            AppView::Prefs(p) => match p.level {
                PrefsLevel::Settings => (
                    p.labels.get(p.focus).copied().unwrap_or("").to_string(),
                    format!("{}/{}", p.focus + 1, p.count),
                ),
                PrefsLevel::Options => (
                    p.option_labels
                        .get(p.focus)
                        .copied()
                        .unwrap_or("Menu Line Style")
                        .to_string(),
                    format!("{}/{}", p.focus + 1, p.count),
                ),
            },
            // A draw-list app has no text: the pixels are the truth (CADR-0066 Decision 4,
            // ASK-0069). The host never makes text up from draw items.
            AppView::Draw(_) => (String::new(), String::new()),
        },
        ShellView::Menu(m) => (
            format!("> {}", m.items.get(m.focus).copied().unwrap_or("")),
            format!("{}/{}", m.focus + 1, m.items.len()),
        ),
        ShellView::Transition { to, .. } | ShellView::Boot { to, .. } => shell_screen_text(to),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_shell_needle_peak_is_the_renderers() {
        assert_eq!(
            calc_core::shell::NEEDLE_REACH_FX,
            crate::screen::NEEDLE_REACH_PX * calc_core::view::FX_ONE
        );
    }
}
