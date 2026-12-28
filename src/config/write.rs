#[derive(Clone, Copy)]
pub(crate) enum ConfigEdit<'a> {
    Theme {
        name: &'a str,
        mode: super::ThemeMode,
        transparent: bool,
        light_name: &'a str,
        dark_name: &'a str,
    },
    StatusIndicators(super::StatusIndicatorStyle),
    Sound(bool),
    ToastDelivery(super::ToastDelivery),
    ToastDuration(u64),
    Batch(&'a [ConfigEdit<'a>]),
}

impl ConfigEdit<'_> {
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Theme { .. } => "theme",
            Self::StatusIndicators(_) => "status indicators",
            Self::Sound(_) => "sound setting",
            Self::ToastDelivery(_) | Self::ToastDuration(_) => "toast setting",
            Self::Batch(_) => "settings",
        }
    }

    pub(crate) fn apply(self, content: &str) -> String {
        match self {
            Self::Theme {
                name,
                mode,
                transparent,
                light_name,
                dark_name,
            } => {
                // Preserve legacy enum for reads; writes normalize to auto/fixed + transparent.
                let mode = match mode {
                    super::ThemeMode::Transparent => super::ThemeMode::Fixed,
                    other => other,
                };
                let toml_string = |value: &str| toml::Value::String(value.to_string()).to_string();
                let content =
                    super::upsert_section_value(content, "theme", "name", &toml_string(name));
                let content = super::upsert_section_value(
                    &content,
                    "theme",
                    "mode",
                    &toml_string(mode.as_str()),
                );
                let content =
                    super::upsert_section_bool(&content, "theme", "transparent", transparent);
                let content = super::upsert_section_value(
                    &content,
                    "theme",
                    "dark_name",
                    &toml_string(dark_name),
                );
                let content = super::upsert_section_value(
                    &content,
                    "theme",
                    "light_name",
                    &toml_string(light_name),
                );
                super::upsert_section_bool(
                    &content,
                    "theme",
                    "auto_switch",
                    mode == super::ThemeMode::Auto,
                )
            }
            Self::StatusIndicators(style) => super::upsert_section_value(
                content,
                "ui",
                "status_indicators",
                &format!("\"{}\"", style.as_str()),
            ),
            Self::Sound(enabled) => {
                super::upsert_section_bool(content, "ui.sound", "enabled", enabled)
            }
            Self::ToastDelivery(delivery) => {
                let value = match delivery {
                    super::ToastDelivery::Off => "\"off\"",
                    super::ToastDelivery::Herdr => "\"herdr\"",
                    super::ToastDelivery::Terminal => "\"terminal\"",
                    super::ToastDelivery::System => "\"system\"",
                };
                let content = super::upsert_section_value(content, "ui.toast", "delivery", value);
                super::remove_section_key(&content, "ui.toast", "enabled")
            }
            Self::ToastDuration(duration_seconds) => {
                let duration_seconds =
                    super::normalize_herdr_toast_duration_seconds(duration_seconds);
                super::upsert_section_value(
                    content,
                    "ui.toast.herdr",
                    "duration_seconds",
                    &duration_seconds.to_string(),
                )
            }
            Self::Batch(edits) => {
                let mut content = content.to_owned();
                for edit in edits.iter().copied() {
                    content = edit.apply(&content);
                }
                content
            }
        }
    }
}

pub(crate) fn update_file_at(
    path: &std::path::Path,
    description: &str,
    update: impl FnOnce(&str) -> Result<String, String>,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("failed to create config directory: {error}"))?;
    }
    let content = match super::io::read_optional_config(path) {
        Ok(Some(content)) => content,
        Ok(None) => String::new(),
        Err(error) => {
            return Err(format!(
                "failed to read config before saving {description}: {error}"
            ));
        }
    };
    let updated = update(&content)?;
    std::fs::write(path, updated).map_err(|error| format!("failed to save {description}: {error}"))
}

pub(crate) fn write_edit(edit: ConfigEdit<'_>) -> Result<(), String> {
    update_file_at(&super::config_path(), edit.description(), |content| {
        Ok(edit.apply(content))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_edit_writes_mode_and_auto_switch() {
        let content = "[theme]\nname = \"nord\"\nauto_switch = false\ncustom_note = \"keep\"\n";
        let edited = ConfigEdit::Theme {
            name: "tokyo-night",
            mode: super::super::ThemeMode::Fixed,
            transparent: true,
            light_name: "catppuccin-latte",
            dark_name: "tokyo-night",
        }
        .apply(content);
        let parsed: crate::config::Config = toml::from_str(&edited).unwrap();
        assert_eq!(parsed.theme.name.as_deref(), Some("tokyo-night"));
        assert_eq!(parsed.theme.mode, Some(super::super::ThemeMode::Fixed));
        assert_eq!(parsed.theme.transparent, Some(true));
        assert!(!parsed.theme.auto_switch);
        assert_eq!(
            parsed.theme.effective_mode(),
            super::super::ThemeMode::Fixed
        );
        assert!(parsed.theme.effective_transparent());
        // unknown/custom field preserved
        assert!(edited.contains("custom_note = \"keep\""));

        let auto = ConfigEdit::Theme {
            name: "catppuccin",
            mode: super::super::ThemeMode::Auto,
            transparent: false,
            light_name: "catppuccin-latte",
            dark_name: "catppuccin",
        }
        .apply(&edited);
        let parsed: crate::config::Config = toml::from_str(&auto).unwrap();
        assert_eq!(parsed.theme.mode, Some(super::super::ThemeMode::Auto));
        assert_eq!(parsed.theme.transparent, Some(false));
        assert!(parsed.theme.auto_switch);
        assert!(auto.contains("custom_note = \"keep\""));
    }

    #[test]
    fn theme_edit_preserves_legacy_transparent_read_and_writes_orthogonal_fields() {
        // Legacy config: mode=transparent, no transparent field.
        let legacy = "[theme]\nname = \"nord\"\nmode = \"transparent\"\nauto_switch = false\n";
        let parsed: crate::config::Config = toml::from_str(legacy).unwrap();
        assert_eq!(
            parsed.theme.effective_mode(),
            super::super::ThemeMode::Fixed
        );
        assert!(parsed.theme.effective_transparent());

        // Writing from legacy transparent normalizes to fixed+transparent.
        let edited = ConfigEdit::Theme {
            name: "nord",
            mode: super::super::ThemeMode::Transparent,
            transparent: true,
            light_name: "catppuccin-latte",
            dark_name: "nord",
        }
        .apply(legacy);
        let parsed: crate::config::Config = toml::from_str(&edited).unwrap();
        assert_eq!(parsed.theme.mode, Some(super::super::ThemeMode::Fixed));
        assert_eq!(parsed.theme.transparent, Some(true));
        assert!(!parsed.theme.auto_switch);
        assert!(parsed.theme.effective_transparent());
    }

    #[test]
    fn theme_edit_four_combinations_and_independent_auto_names() {
        let base = "[theme]\nname = \"catppuccin\"\n[ui]\nmouse_capture = true\n";

        let cases = [
            (
                super::super::ThemeMode::Auto,
                false,
                "gruvbox",
                "gruvbox-light",
            ),
            (super::super::ThemeMode::Auto, true, "one-dark", "one-light"),
            (
                super::super::ThemeMode::Fixed,
                false,
                "solarized",
                "solarized-light",
            ),
            (
                super::super::ThemeMode::Fixed,
                true,
                "kanagawa",
                "kanagawa-lotus",
            ),
        ];

        for (mode, transparent, dark_name, light_name) in cases {
            let edited = ConfigEdit::Theme {
                name: "catppuccin",
                mode,
                transparent,
                light_name,
                dark_name,
            }
            .apply(base);
            let parsed: crate::config::Config = toml::from_str(&edited).unwrap();
            assert_eq!(
                parsed.theme.effective_mode(),
                mode,
                "mode for {mode:?}/{transparent}"
            );
            assert_eq!(
                parsed.theme.effective_transparent(),
                transparent,
                "transparent for {mode:?}/{transparent}"
            );
            assert_eq!(
                parsed.theme.auto_switch,
                mode == super::super::ThemeMode::Auto
            );
            assert_eq!(parsed.theme.dark_name.as_deref(), Some(dark_name));
            assert_eq!(parsed.theme.light_name.as_deref(), Some(light_name));
            // unrelated fields preserved
            assert!(edited.contains("[ui]"));
            assert!(edited.contains("mouse_capture = true"));
        }
    }

    #[test]
    fn theme_edit_toml_escapes_name_values() {
        let base = "[theme]\nname = \"catppuccin\"\n";
        let name = "name\"with\\quote";
        let dark = "dark\\path\"name";
        let light = "light\"\\both";
        let edited = ConfigEdit::Theme {
            name,
            mode: super::super::ThemeMode::Auto,
            transparent: false,
            light_name: light,
            dark_name: dark,
        }
        .apply(base);

        // Must be parseable TOML and round-trip exact string values.
        let parsed: crate::config::Config = toml::from_str(&edited).unwrap();
        assert_eq!(parsed.theme.name.as_deref(), Some(name));
        assert_eq!(parsed.theme.dark_name.as_deref(), Some(dark));
        assert_eq!(parsed.theme.light_name.as_deref(), Some(light));

        // Applying again over already-escaped content keeps values stable.
        let edited_again = ConfigEdit::Theme {
            name,
            mode: super::super::ThemeMode::Auto,
            transparent: false,
            light_name: light,
            dark_name: dark,
        }
        .apply(&edited);
        let parsed_again: crate::config::Config = toml::from_str(&edited_again).unwrap();
        assert_eq!(parsed_again.theme.name.as_deref(), Some(name));
        assert_eq!(parsed_again.theme.dark_name.as_deref(), Some(dark));
        assert_eq!(parsed_again.theme.light_name.as_deref(), Some(light));
    }

    #[test]
    fn toast_duration_edit_writes_and_normalizes() {
        let content = "[ui.toast]\ndelivery = \"herdr\"\n";
        let edited = ConfigEdit::ToastDuration(5).apply(content);
        let parsed: crate::config::Config = toml::from_str(&edited).unwrap();
        assert_eq!(parsed.ui.toast.herdr.duration_seconds, 5);

        let invalid = ConfigEdit::ToastDuration(7).apply(content);
        let parsed: crate::config::Config = toml::from_str(&invalid).unwrap();
        assert_eq!(parsed.ui.toast.herdr.duration_seconds, 0);
    }

    #[test]
    fn batch_edit_applies_all_edits_in_order() {
        let content = "[theme]\nname = \"nord\"\n";
        let edits = [ConfigEdit::ToastDuration(3), ConfigEdit::Sound(false)];
        let edited = ConfigEdit::Batch(&edits).apply(content);
        let parsed: crate::config::Config = toml::from_str(&edited).unwrap();
        assert_eq!(parsed.ui.toast.herdr.duration_seconds, 3);
        assert!(!parsed.ui.sound.enabled);
    }

    #[test]
    fn update_file_at_does_not_move_a_leading_bom_into_the_file() {
        let dir = std::env::temp_dir().join(format!("herdr-config-bom-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(
            &path,
            b"\xEF\xBB\xBF[terminal]\ndefault_shell = \"pwsh.exe\"\n",
        )
        .unwrap();

        update_file_at(&path, "onboarding setting", |content| {
            Ok(crate::config::upsert_top_level_bool(
                content,
                "onboarding",
                false,
            ))
        })
        .unwrap();

        let written = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(dir);

        assert!(
            !written.contains('\u{feff}'),
            "unexpected BOM in {written:?}"
        );
        assert!(
            toml::from_str::<toml::Value>(&written).is_ok(),
            "written config is not valid TOML: {written:?}"
        );
    }
}
