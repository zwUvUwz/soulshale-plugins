//! Hot-reloadable EN/VI localization loader for `adminsuite` backed by `abi_support::i18n::I18n`.

use std::path::Path;
use std::sync::Arc;

pub use abi_support::i18n::I18n;

/// Embedded English fallback catalog (`lang/en.yml`).
pub const EN_YML: &str = include_str!("../lang/en.yml");
/// Embedded Vietnamese catalog (`lang/vi.yml`).
pub const VI_YML: &str = include_str!("../lang/vi.yml");

/// Loads `<data_dir>/lang/<code>.yml` with embedded `en.yml` and `vi.yml` defaults.
#[must_use]
pub fn load(data_dir: &Path, locale: &str) -> Arc<I18n> {
    let active = if locale.trim().is_empty() {
        "en"
    } else {
        locale.trim()
    };
    Arc::new(I18n::load(data_dir, active, &[("en", EN_YML), ("vi", VI_YML)]))
}

/// Formats `key` with `{var}` substitutions using the active locale (fallback: `en`).
#[must_use]
pub fn msg(i18n: &I18n, key: &str, vars: &[(&str, &str)]) -> String {
    i18n.get(key, vars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_en_and_vi_with_placeholder_substitution_and_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "adminsuite_i18n_test_{}_{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let en = load(&dir, "en");
        assert_eq!(en.locale(), "en");
        assert_eq!(
            msg(&en, "cmd.heal.ok", &[("player", "Steve")]),
            "&aHealed &6Steve&a."
        );
        assert_eq!(msg(&en, "missing.key", &[]), "missing.key");

        let vi = load(&dir, "VI");
        assert_eq!(vi.locale(), "vi");
        assert_eq!(
            msg(&vi, "cmd.heal.ok", &[("player", "Steve")]),
            "&aĐã hồi đầy máu cho &6Steve&a."
        );
        assert_eq!(msg(&vi, "common.no_permission", &[]), "&cBạn không có quyền thực hiện lệnh này.");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
