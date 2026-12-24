//! The one place an install is refused before it runs (CADR-0153 decision 2): the core names the
//! package says it needs, its peak heap, and its saves (CADR-0118). The first thing missing is the
//! message. **A hint, never a guard:** the packager writes the list; the memory guard (CONTRACTS §18)
//! and the app error screen stay the safety. A package without a list installs as before.
use crate::needs::missing;
use crate::services::{STORE_APP_MAX, STORE_KEY_MAX, STORE_VALUE_MAX};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The heap an app may count on, on every model today (Pocket), in KB: the 216 KB under the soft
/// limit (CONTRACTS §18) less 88 KB kept for the person's session and the shell, which stay while
/// an app runs (the Calculator unloads, CADR-0117). A fixed figure, not the free heap of the moment,
/// so the same app installs on every day (CADR-0153 decision 2). A first figure, not a measurement:
/// revisit when apps' peaks are measured on the device's metered heap.
pub const APP_HEAP_KB: u32 = 128;

/// What a package's manifest says about its needs (`docs/CONTRACTS.md` §20.6). Every part may be
/// missing: a part that is missing is not checked.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Needs {
    /// `:core`, the sorted core names it calls.
    pub core: Option<Vec<String>>,
    /// `:heap-kb`, its measured peak heap.
    pub heap_kb: Option<u32>,
    /// `:store`, each key without its colon and its cap in bytes.
    pub store: Vec<(String, usize)>,
}

/// What the device has: its core names (`needs::registry_names`), the heap it gives apps, and
/// whether its store holds these caps (WS-FW `app_blocks` against `apps_limit`; `None`: it does not
/// say).
pub struct Device<'a> {
    /// Sorted (`needs::missing` searches it).
    pub names: &'a [String],
    pub app_heap_kb: u32,
    pub store_fits: &'a dyn Fn(&[(String, usize)]) -> Option<bool>,
}

/// `None`: install. `Some(message)`: the first thing missing, as the person reads it.
pub fn refusal(needs: &Needs, device: &Device<'_>) -> Option<String> {
    debug_assert!(device.names.is_sorted(), "registry_names() is sorted");
    if let Some(core) = &needs.core {
        let gone = missing(core, device.names);
        if !gone.is_empty() {
            let mut names = gone.join(", ");
            if gone.len() > 3 && names.chars().count() > 60 {
                names = format!("{} and {} more", gone[..3].join(", "), gone.len() - 3);
            }
            // The unbranded build (PLI-75) does not name the brand.
            let who = if cfg!(feature = "unbranded") {
                "firmware"
            } else {
                "p'lisp"
            };
            return Some(format!(
                "This app needs a newer {who}: {names}. Update your calculator."
            ));
        }
    }
    if let Some(kb) = needs.heap_kb
        && kb > device.app_heap_kb
    {
        return Some(format!(
            "This app needs {kb} KB; this calculator gives apps {} KB.",
            device.app_heap_kb
        ));
    }
    let total = needs
        .store
        .iter()
        .fold(0usize, |t, (_, cap)| t.saturating_add(*cap));
    if let Some((key, _)) = needs.store.iter().find(|(k, _)| k.len() > STORE_KEY_MAX) {
        return Some(format!("This app's save name {key} is too long."));
    }
    if let Some((key, cap)) = needs.store.iter().find(|(_, cap)| *cap > STORE_VALUE_MAX) {
        return Some(format!(
            "This app saves {} KB in {key}; a save may be {} KB.",
            cap.div_ceil(1024),
            STORE_VALUE_MAX / 1024
        ));
    }
    if total > STORE_APP_MAX {
        return Some(format!(
            "This app saves {} KB; an app may save {} KB.",
            total.div_ceil(1024),
            STORE_APP_MAX / 1024
        ));
    }
    if !needs.store.is_empty() && (device.store_fits)(&needs.store) == Some(false) {
        return Some(String::from(
            "This calculator has no room left for this app's saves. Remove an app first.",
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;
    use alloc::vec;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| s.to_string()).collect()
    }

    fn device<'a>(
        have: &'a [String],
        fits: &'a dyn Fn(&[(String, usize)]) -> Option<bool>,
    ) -> Device<'a> {
        Device {
            names: have,
            app_heap_kb: APP_HEAP_KB,
            store_fits: fits,
        }
    }

    #[test]
    fn no_list_installs_and_the_first_missing_thing_is_said() {
        let have = names(&["+", "first", "map"]); // sorted, as `registry_names` gives them
        let yes = |_: &[(String, usize)]| Some(true);
        let d = device(&have, &yes);
        assert_eq!(refusal(&Needs::default(), &d), None);
        let ok = Needs {
            core: Some(names(&["+", "map"])),
            heap_kb: Some(40),
            store: vec![("snake/save".into(), 256)],
        };
        assert_eq!(refusal(&ok, &d), None);
        // Names before the heap, the heap before the saves.
        let bad = Needs {
            core: Some(names(&["+", "update-vals", "zipmap"])),
            heap_kb: Some(999),
            store: vec![("a/b".into(), 1 << 20)],
        };
        assert_eq!(
            refusal(&bad, &d).unwrap(),
            format!(
                "This app needs a newer {}: update-vals, zipmap. Update your calculator.",
                if cfg!(feature = "unbranded") { "firmware" } else { "p'lisp" }
            )
        );
        let bad = Needs { core: None, ..bad };
        assert_eq!(
            refusal(&bad, &d).unwrap(),
            "This app needs 999 KB; this calculator gives apps 128 KB."
        );
        let bad = Needs {
            heap_kb: None,
            ..bad
        };
        assert_eq!(
            refusal(&bad, &d).unwrap(),
            "This app saves 1024 KB in a/b; a save may be 32 KB."
        );
        let many: Vec<(String, usize)> = (0..9)
            .map(|i| (alloc::format!("a/k{i}"), 32 * 1024))
            .collect();
        let bad = Needs { store: many, ..bad };
        assert_eq!(
            refusal(&bad, &d).unwrap(),
            "This app saves 288 KB; an app may save 256 KB."
        );
        let full = |_: &[(String, usize)]| Some(false);
        let ok_store = Needs {
            store: vec![("a/b".into(), 64)],
            ..Needs::default()
        };
        assert!(
            refusal(&ok_store, &device(&have, &full))
                .unwrap()
                .contains("no room")
        );
        let unknown = |_: &[(String, usize)]| None;
        assert_eq!(refusal(&ok_store, &device(&have, &unknown)), None);
    }

    #[test]
    fn a_long_list_of_missing_names_is_cut() {
        let want: Vec<String> = (0..20)
            .map(|i| alloc::format!("some-new-function-{i:02}"))
            .collect();
        let yes = |_: &[(String, usize)]| Some(true);
        let msg = refusal(
            &Needs {
                core: Some(want),
                ..Needs::default()
            },
            &device(&[], &yes),
        )
        .unwrap();
        assert!(msg.contains("and 17 more"), "{msg}");
        // Two long names are said whole.
        let two = names(&[
            "a-very-long-function-name-that-is-new-one",
            "a-very-long-function-name-that-is-new-two",
        ]);
        let msg = refusal(
            &Needs {
                core: Some(two),
                ..Needs::default()
            },
            &device(&[], &yes),
        )
        .unwrap();
        assert!(msg.contains("new-two."), "{msg}");
    }
}
