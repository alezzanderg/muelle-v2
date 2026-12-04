//! The apps Windows lists in Start: the contents of the Apps folder
//! (`shell:AppsFolder`), desktop programs and Store apps alike.
//!
//! Each app gets the dock's usual identifier, `shell:AppsFolder\<name>`, so
//! the icon cache and the launcher resolve and open it as they do pins.

use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            BHID_EnumItems, FOLDERID_AppsFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
            SHGetKnownFolderItem, SIGDN, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
        },
    },
    core::Result,
};

use crate::tracker::APPS_FOLDER;

/// One app of the Apps folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledApp {
    /// `shell:AppsFolder\<AppUserModelID or path>`.
    pub id: String,
    pub name: String,
}

/// Every app in the Apps folder, sorted by name. Uninstallers, help files
/// and web links that installers drop in Start are left out, as the Start
/// menu's "All apps" list buries them too.
///
/// Requires COM to be initialized on the calling thread. Takes 50-500 ms:
/// call it away from the UI thread.
pub fn installed_apps() -> Result<Vec<InstalledApp>> {
    // SAFETY: Plain shell enumeration; every returned string is freed below.
    let mut apps = unsafe {
        let folder: IShellItem = SHGetKnownFolderItem(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)?;
        let items: IEnumShellItems = folder.BindToHandler(None, &BHID_EnumItems)?;
        let mut apps = Vec::new();
        loop {
            let mut batch: [Option<IShellItem>; 1] = [None];
            let mut fetched = 0u32;
            if items.Next(&mut batch, Some(&mut fetched)).is_err() || fetched == 0 {
                break;
            }
            let Some(item) = batch[0].take() else {
                break;
            };
            let (Some(name), Some(parsing)) = (
                display_name(&item, SIGDN_NORMALDISPLAY),
                display_name(&item, SIGDN_PARENTRELATIVEPARSING),
            ) else {
                continue;
            };
            if keep(&name, &parsing) {
                apps.push(InstalledApp {
                    id: format!("{APPS_FOLDER}{parsing}"),
                    name,
                });
            }
        }
        apps
    };
    apps.sort_by_cached_key(|app| app.name.to_lowercase());
    apps.dedup_by(|a, b| a.id.eq_ignore_ascii_case(&b.id));
    Ok(apps)
}

unsafe fn display_name(item: &IShellItem, kind: SIGDN) -> Option<String> {
    // SAFETY: The shell allocates the string; it is copied and freed here.
    unsafe {
        let raw = item.GetDisplayName(kind).ok()?;
        let text = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        text.filter(|text| !text.trim().is_empty())
    }
}

fn keep(name: &str, parsing: &str) -> bool {
    let name = name.to_lowercase();
    let parsing = parsing.to_lowercase();
    const NOISE: [&str; 7] = [
        "uninstall",
        "desinstal",
        "désinstall",
        "readme",
        "léame",
        "release notes",
        "documentation",
    ];
    if NOISE.iter().any(|word| name.contains(word)) {
        return false;
    }
    !(parsing.starts_with("http://")
        || parsing.starts_with("https://")
        || [".url", ".txt", ".chm", ".pdf", ".htm", ".html"]
            .iter()
            .any(|extension| parsing.ends_with(extension)))
}

#[cfg(test)]
mod tests {
    use super::keep;

    #[test]
    fn leaves_out_uninstallers_and_links() {
        assert!(keep(
            "Notepad++",
            r"{6D809377-6AF0-444B-8957-A3773F02200E}\Notepad++\notepad++.exe"
        ));
        assert!(keep(
            "Calculator",
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ));
        assert!(!keep("Uninstall Foo", r"C:\Foo\unins000.exe"));
        assert!(!keep("Foo website", "https://example.com"));
        assert!(!keep("Foo manual", r"C:\Foo\manual.pdf"));
    }
}
