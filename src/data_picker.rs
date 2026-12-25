//! Native desktop source selection; headless jobs retain CLI defaults.
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

pub(crate) fn desktop_available() -> bool {
    if std::env::var_os("AGENT_LENS_NONINTERACTIVE").is_some() {
        return false;
    }
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some()
    }
    #[cfg(target_os = "windows")]
    {
        std::env::var("SESSIONNAME").is_ok_and(|name| !name.eq_ignore_ascii_case("Services"))
    }
    #[cfg(target_os = "macos")]
    {
        true
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        false
    }
}

pub(crate) fn pick() -> Result<PathBuf> {
    let result = rfd::MessageDialog::new()
        .set_title("AgentLens data source")
        .set_description("Choose a data directory or a ChatGPT account export.")
        .set_buttons(rfd::MessageButtons::YesNoCancelCustom(
            "Directory".into(),
            "Export file".into(),
            "Cancel".into(),
        ))
        .show();
    select_path(
        result,
        || {
            rfd::FileDialog::new()
                .set_title("Choose data directory")
                .pick_folder()
        },
        || {
            rfd::FileDialog::new()
                .set_title("Choose ChatGPT export")
                .add_filter("ChatGPT export", &["zip", "json"])
                .pick_file()
        },
    )
}

fn select_path(
    result: rfd::MessageDialogResult,
    folder: impl FnOnce() -> Option<PathBuf>,
    file: impl FnOnce() -> Option<PathBuf>,
) -> Result<PathBuf> {
    let path = match result {
        rfd::MessageDialogResult::Custom(label) if label == "Directory" => folder(),
        rfd::MessageDialogResult::Custom(label) if label == "Export file" => file(),
        _ => bail!("data source selection cancelled"),
    };
    path.context("data source selection cancelled")
}

pub(crate) fn open_browser(url: &str) -> Result<()> {
    #[cfg(target_os = "windows")]
    let result = std::process::Command::new("rundll32.exe")
        .args(["url.dll,FileProtocolHandler", url])
        .spawn();
    #[cfg(target_os = "macos")]
    let result = std::process::Command::new("open").arg(url).spawn();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let result = std::process::Command::new("xdg-open").arg(url).spawn();
    result.context("open local dashboard in browser")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn desktop_choice_opens_selected_picker_and_cancel_returns_no_path() {
        for (label, path) in [
            ("Directory", "/synthetic/data"),
            ("Export file", "/synthetic/export.zip"),
        ] {
            let selected = select_path(
                rfd::MessageDialogResult::Custom(label.into()),
                || Some(PathBuf::from("/synthetic/data")),
                || Some(PathBuf::from("/synthetic/export.zip")),
            )
            .unwrap();
            assert_eq!(selected, PathBuf::from(path));
        }
        assert!(
            select_path(
                rfd::MessageDialogResult::Cancel,
                || panic!("cancel opened folder picker"),
                || panic!("cancel opened file picker")
            )
            .is_err()
        );
        assert!(
            select_path(
                rfd::MessageDialogResult::Custom("Export file".into()),
                || panic!("wrong picker"),
                || None
            )
            .is_err()
        );
    }
}
