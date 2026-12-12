use std::path::{Path, PathBuf};

use crate::api::schema::InstalledPluginInfo;
use crate::app::App;
use crate::protocol::terminal_host::{Context, Entry};

pub(crate) struct PluginTerminalLaunch {
    pub(crate) cwd: PathBuf,
    pub(crate) argv: Vec<String>,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) title: String,
    pub(crate) context_mode: crate::api::schema::PluginTerminalSurfaceContextMode,
    pub(crate) installation_lease: Option<std::sync::Arc<std::fs::File>>,
}

impl App {
    pub(crate) fn plugin_terminal_host_entries(&mut self) -> Result<Vec<Entry>, String> {
        self.refresh_installed_plugins()
            .map_err(|error| error.to_string())?;
        let mut entries = self
            .state
            .installed_plugins
            .values()
            .filter(|plugin| plugin.enabled && super::plugin_manifest_available(plugin))
            .flat_map(|plugin| {
                plugin
                    .terminal_surfaces
                    .iter()
                    .filter(move |surface| {
                        super::manifest::ensure_platform_supported(
                            super::manifest::effective_platforms(
                                &surface.platforms,
                                &plugin.platforms,
                            ),
                            "plugin terminal surface",
                        )
                        .is_ok()
                    })
                    .map(move |surface| Entry {
                        plugin_id: plugin.plugin_id.clone(),
                        entrypoint: surface.id.clone(),
                        title: surface.title.clone(),
                    })
            })
            .collect::<Vec<_>>();
        entries.sort_by(|left, right| {
            (&left.plugin_id, &left.entrypoint).cmp(&(&right.plugin_id, &right.entrypoint))
        });
        Ok(entries)
    }

    pub(crate) fn plugin_terminal_host_launch(
        &mut self,
        plugin_id: &str,
        entrypoint: &str,
        context: &Context,
        context_path: &Path,
    ) -> Result<PluginTerminalLaunch, String> {
        self.refresh_installed_plugins()
            .map_err(|error| error.to_string())?;
        let plugin = self
            .state
            .installed_plugins
            .get(plugin_id)
            .filter(|plugin| plugin.enabled && super::plugin_manifest_available(plugin))
            .ok_or_else(|| {
                "plugin is missing, disabled, or its manifest is unavailable".to_string()
            })?;
        let surface = plugin
            .terminal_surfaces
            .iter()
            .find(|surface| surface.id == entrypoint)
            .ok_or_else(|| "plugin terminal entrypoint not found".to_string())?;
        super::manifest::ensure_platform_supported(
            super::manifest::effective_platforms(&surface.platforms, &plugin.platforms),
            "plugin terminal surface",
        )
        .map_err(|(_, message)| message)?;
        let cwd = PathBuf::from(&plugin.plugin_root);
        let mut argv = surface.command.clone();
        let program = argv
            .first_mut()
            .ok_or_else(|| "plugin terminal command is empty".to_string())?;
        *program = crate::plugin_command::program_for_cwd(program, &cwd)
            .display()
            .to_string();
        let env = terminal_host_env(plugin, entrypoint, &cwd, context, context_path)?;
        let installation_lease =
            crate::plugin_installations::command_lease(&self.plugin_installation_leases, plugin);
        Ok(PluginTerminalLaunch {
            cwd,
            argv,
            env,
            title: surface.title.clone(),
            context_mode: surface.context_mode,
            installation_lease,
        })
    }
}

fn terminal_host_env(
    plugin: &InstalledPluginInfo,
    entrypoint: &str,
    cwd: &Path,
    context: &Context,
    context_path: &Path,
) -> Result<Vec<(String, String)>, String> {
    super::env::ensure_plugin_user_dirs(plugin).map_err(|error| error.to_string())?;
    let mut env = super::env::plugin_path_env(plugin);
    crate::platform::set_default_plugin_pane_pwd(&mut env, cwd);
    env.push((
        crate::api::SOCKET_PATH_ENV_VAR.to_string(),
        crate::api::socket_path().display().to_string(),
    ));
    env.push(("HERDR_ENV".into(), "1".into()));
    env.push(("HERDR_PLUGIN_ID".into(), plugin.plugin_id.clone()));
    env.push(("HERDR_PLUGIN_ENTRYPOINT_ID".into(), entrypoint.to_string()));
    env.push((
        "HERDR_PLUGIN_CONTEXT_PATH".into(),
        context_path.display().to_string(),
    ));
    env.push((
        "HERDR_PLUGIN_CONTEXT_JSON".into(),
        serde_json::to_string(context).map_err(|error| error.to_string())?,
    ));
    if let Ok(current_exe) = crate::platform::launch_executable() {
        env.push(("HERDR_BIN_PATH".into(), current_exe.display().to_string()));
    }
    Ok(env)
}
