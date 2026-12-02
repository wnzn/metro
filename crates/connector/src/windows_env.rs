//! Windows system variables that may cross a cleared environment boundary.
//! Do not inherit the rest of the parent environment, in particular Metro
//! credentials or arbitrary tool settings.

const ALLOWLIST: &[&str] = &[
    "SystemDrive",
    "SystemRoot",
    "windir",
    "ComSpec",
    "PATHEXT",
    "PATH",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "USERNAME",
    "USERDOMAIN",
    "HOMEDRIVE",
    "HOMEPATH",
    "APPDATA",
    "LOCALAPPDATA",
    "ProgramData",
    "ALLUSERSPROFILE",
    "PUBLIC",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "CommonProgramFiles(x86)",
    "CommonProgramW6432",
    "COMPUTERNAME",
    "OS",
    "PROCESSOR_ARCHITECTURE",
    "PROCESSOR_IDENTIFIER",
    "NUMBER_OF_PROCESSORS",
    "LANG",
];

/// Pass to `Command::envs` after clearing the child's environment.
#[cfg(windows)]
pub(crate) fn inherited() -> impl Iterator<Item = (&'static str, std::ffi::OsString)> {
    ALLOWLIST.iter().filter_map(|&name| {
        std::env::var_os(name)
            .filter(|value| !value.is_empty())
            .map(|value| (name, value))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn windows_env_list_has_required_names_and_no_metro_variables() {
        let keys: BTreeSet<_> = ALLOWLIST
            .iter()
            .map(|key| key.to_ascii_uppercase())
            .collect();
        assert_eq!(keys.len(), ALLOWLIST.len(), "case-insensitive duplicate");
        assert!(keys.iter().all(|key| !key.starts_with("METRO_")));
        for key in [
            "SYSTEMDRIVE",
            "SYSTEMROOT",
            "APPDATA",
            "LOCALAPPDATA",
            "PROGRAMDATA",
            "PROGRAMFILES(X86)",
            "COMMONPROGRAMFILES(X86)",
            "USERPROFILE",
            "HOMEDRIVE",
            "HOMEPATH",
            "COMSPEC",
            "PATHEXT",
            "PATH",
        ] {
            assert!(keys.contains(key), "missing {key}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_env_inherits_only_present_allowlisted_values() {
        use std::collections::BTreeMap;
        let actual: BTreeMap<_, _> = inherited().collect();
        assert!(actual.keys().all(|key| ALLOWLIST.contains(key)));
        for &name in ALLOWLIST {
            let expected = std::env::var_os(name).filter(|value| !value.is_empty());
            assert!(actual.get(name) == expected.as_ref(), "{name} differs");
        }
    }
}
